//! 主线程共享一份草稿。每次落盘使用不可变快照，退出时同步提交尚未保存的修改。
use crate::app_hub::{AppHub, HubNotification};
use gpui_kit::gpui::{Context, Task};
use neoserial_core::{
    services::sequence::save_sequence_snapshot, ui_logic::scripts::ScriptBook, AppCore,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Committed {
    revision: u64,
    base: Vec<serde_json::Value>,
}

pub struct ScriptDraft {
    pub book: ScriptBook,
    pub revision: u64,
    saved: u64,
    committed: Arc<Mutex<Committed>>,
    pub error: Option<String>,
    pub read_only: bool,
    timer: Option<Task<()>>,
}

impl ScriptDraft {
    pub fn load(core: &AppCore) -> Self {
        let file = core.paths.sequence_auto_file();
        let mut draft = Self {
            book: ScriptBook::default(),
            revision: 0,
            saved: 0,
            committed: Arc::default(),
            error: None,
            read_only: false,
            timer: None,
        };
        let result = if let Some(db) = &core.shared {
            db.read_sequence()
                .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
        } else {
            match std::fs::read_to_string(&file) {
                Ok(text) => serde_json::from_str::<Vec<serde_json::Value>>(
                    text.trim_start_matches('\u{feff}'),
                )
                .map_err(|e| e.to_string()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
                Err(e) => Err(e.to_string()),
            }
        };
        match result.and_then(|raw| {
            if raw.is_empty() {
                draft.revision = 1;
                Ok(())
            } else {
                draft.book = ScriptBook::import(raw.clone(), &draft.book)?;
                draft.committed.lock().unwrap().base = raw;
                Ok(())
            }
        }) {
            Ok(()) => {}
            Err(err) => {
                draft.read_only = true;
                draft.error = Some(format!(
                    "sequence.json 读取失败，已暂停自动保存以保护原文件：{err}"
                ));
            }
        }
        draft
    }

    pub fn dirty(&self) -> bool {
        self.revision != self.saved
    }

    fn write(
        core: &AppCore,
        committed: &Mutex<Committed>,
        revision: u64,
        book: &ScriptBook,
    ) -> Result<(), String> {
        let mut saved = committed.lock().map_err(|e| e.to_string())?;
        if saved.revision < revision {
            let snapshot = book.modules();
            if let Some(db) = &core.shared {
                db.save_sequence(
                    &serde_json::Value::Array(saved.base.clone()),
                    &serde_json::Value::Array(snapshot.clone()),
                )?;
                // 保存期间的后续编辑仍基于这个本地快照，不能把对端的修改当成本地删除。
                saved.base = snapshot;
            } else {
                save_sequence_snapshot(core, "gpui".into(), snapshot)?;
            }
            saved.revision = revision;
        }
        Ok(())
    }

    pub fn flush(&mut self, core: &AppCore) -> Result<(), String> {
        self.timer = None;
        if self.dirty() && !self.read_only {
            Self::write(core, &self.committed, self.revision, &self.book)?;
            self.saved = self.revision;
        }
        Ok(())
    }
}

impl AppHub {
    pub(crate) fn reload_shared_scripts(&mut self, cx: &mut Context<Self>) {
        if self.scripts.dirty() {
            return;
        }
        let mut latest = ScriptDraft::load(&self.core);
        if latest.read_only {
            self.scripts.error = latest.error;
            cx.emit(HubNotification::ScriptStatus);
            return;
        }
        if latest.book == self.scripts.book && !self.scripts.read_only {
            return;
        }
        latest.revision = self.scripts.revision + 1;
        latest.saved = latest.revision;
        self.scripts = latest;
        cx.emit(HubNotification::ScriptsChanged {
            source: "shared".into(),
            structure: true,
        });
    }

    pub fn change_tool(
        &mut self,
        kind: neoserial_core::dataproc::ui_model::Tool,
        replacement: bool,
        edit: impl FnOnce(&mut serde_json::Value),
        cx: &mut Context<Self>,
    ) {
        edit(self.scripts.book.tool_mut(kind));
        cx.emit(HubNotification::ToolChanged { kind, replacement });
        self.mark_draft_changed(cx);
    }

    pub fn change_scripts(
        &mut self,
        source: &str,
        structure: bool,
        edit: impl FnOnce(&mut ScriptBook),
        cx: &mut Context<Self>,
    ) {
        edit(&mut self.scripts.book);
        cx.emit(HubNotification::ScriptsChanged {
            source: source.into(),
            structure,
        });
        self.mark_draft_changed(cx);
    }

    fn mark_draft_changed(&mut self, cx: &mut Context<Self>) {
        self.scripts.revision += 1;
        if !self.scripts.read_only {
            self.schedule_script_save(cx);
        }
    }

    pub fn schedule_script_save(&mut self, cx: &mut Context<Self>) {
        self.scripts.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(800))
                .await;
            let Ok((revision, job)) = this.update(cx, |hub, _| {
                let revision = hub.scripts.revision;
                let book = hub.scripts.book.clone();
                let committed = hub.scripts.committed.clone();
                let core = hub.core.clone();
                let job = hub
                    .core
                    .runtime
                    .spawn_blocking(move || ScriptDraft::write(&core, &committed, revision, &book));
                (revision, job)
            }) else {
                return;
            };
            let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |hub, cx| {
                if hub.scripts.revision == revision {
                    // 冲突副本已写盘时，本地草稿有备份，可以恢复订阅磁盘版本。
                    if result.is_ok() || result.as_ref().is_err_and(|e| e.contains("本地副本："))
                    {
                        hub.scripts.saved = revision;
                        if hub.core.shared.is_some() {
                            hub.reload_shared_scripts(cx);
                        }
                    }
                    hub.scripts.error = result.err().map(|e| format!("自动保存失败：{e}"));
                    cx.emit(HubNotification::ScriptStatus);
                }
            });
        }));
    }
}
