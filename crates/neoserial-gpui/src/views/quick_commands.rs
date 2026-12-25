//! 每个窗口独立选择页签、编辑焦点和串口。所有窗口共享同一份快捷指令草稿。
use crate::{
    app_hub::{AppHub, GlobalAppHub, HubNotification},
    components::{
        exec_input_edit_action, input_edit_menu_items, render_context_menu, ContextMenuItem,
        ContextMenuState,
    },
    theme::NeoThemeState,
};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    Sizable as _,
};
use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, relative, App, AppContext as _, Context, Entity,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window,
};
use neoserial_core::services::{
    send,
    sequence::{self, SequenceProgress},
};
use neoserial_core::ui_logic::scripts::{Page, Row, ScriptBook};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) struct Fields {
    pub(super) command: Entity<InputState>,
    delay: Entity<InputState>,
    note: Entity<InputState>,
    _listeners: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prompt {
    Rename(usize),
    EditNote(usize),
    Delete(usize),
    Clear,
}

#[derive(Clone)]
enum QcMenuTarget {
    Row(usize),
    Tab(usize),
    Input(Entity<InputState>),
}

#[derive(Clone)]
struct DragRow {
    source: String,
    revision: u64,
    page: usize,
    index: usize,
    preview: String,
}
impl Render for DragRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        div()
            .bg(p.primary)
            .text_color(p.primary_foreground)
            .rounded_md()
            .px_3()
            .py_1()
            .text_size(px(12.))
            .max_w(px(330.))
            .truncate()
            .child(self.preview.clone())
    }
}

struct Running {
    id: u64,
    started: Instant,
    page: usize,
    progress: Option<SequenceProgress>,
}

pub struct QuickCommands {
    label: String,
    hub: Entity<AppHub>,
    legacy_file: Option<PathBuf>,
    page: usize,
    page_epoch: u64,
    pub(super) fields: Vec<Fields>,
    count: Entity<InputState>,
    interval: Entity<InputState>,
    name: Entity<InputState>,
    note_input: Entity<InputState>,
    order_mode: bool,
    prompt: Option<Prompt>,
    context_menu: Option<(ContextMenuState, QcMenuTarget)>,
    pending_focus_row: Option<usize>,
    port: Option<neoserial_core::services::connection::WindowPort>,
    running: Option<Running>,
    status: Option<Result<String, String>>,
    _status_clear_task: Option<Task<()>>,
    scroll: ScrollHandle,
    pub(super) tabs: ScrollHandle,
    _subs: Vec<Subscription>,
}

fn number(value: u32, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .context_menu(false)
            .default_value(value.to_string())
            .validate(|s, _| {
                s.is_empty() || (s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u32>().is_ok())
            })
    })
}

impl QuickCommands {
    pub fn new(label: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<GlobalAppHub>().0.clone();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .context_menu(false)
                .placeholder("页签名称")
        });
        let note_input = cx.new(|cx| {
            InputState::new(window, cx)
                .context_menu(false)
                .placeholder("为该行写点说明...")
        });
        let listen = cx.subscribe_in(
            &hub,
            window,
            |this, _, event: &HubNotification, window, cx| match event {
                HubNotification::ScriptsChanged { source, structure } => {
                    if *structure {
                        this.prompt = None;
                        this.rebuild(window, cx);
                    } else if source != &this.label {
                        this.sync_fields(window, cx);
                    }
                    cx.notify();
                }
                HubNotification::ScriptStatus => cx.notify(),
                _ => {}
            },
        );
        let rename = cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && matches!(this.prompt, Some(Prompt::Rename(_)))
            {
                this.confirm(cx);
            }
        });
        let note_enter = cx.subscribe(&note_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && matches!(this.prompt, Some(Prompt::EditNote(_)))
            {
                this.confirm(cx);
            }
        });
        let count_input = number(1, window, cx);
        let count_sub = cx.subscribe(&count_input, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut panel = Self {
            label,
            hub: hub.clone(),
            legacy_file: (cfg!(feature = "gpui-release") && hub.read(cx).core.shared.is_none())
                .then(|| {
                    neoserial_core::StoragePaths::resolve_formal_from_env().sequence_auto_file()
                })
                .filter(|path| path.is_absolute() && path.is_file()),
            page: 0,
            page_epoch: 0,
            fields: vec![],
            count: count_input,
            interval: number(500, window, cx),
            name,
            note_input,
            order_mode: false,
            prompt: None,
            context_menu: None,
            pending_focus_row: None,
            port: None,
            running: None,
            status: None,
            _status_clear_task: None,
            scroll: ScrollHandle::new(),
            tabs: ScrollHandle::new(),
            _subs: vec![listen, rename, note_enter, count_sub],
        };
        panel.rebuild(window, cx);
        panel
    }

    fn page<'a>(&self, cx: &'a App) -> &'a Page {
        &self.hub.read(cx).scripts.book.pages[self.page]
    }

    fn edit(
        &mut self,
        structure: bool,
        change: impl FnOnce(&mut ScriptBook),
        cx: &mut Context<Self>,
    ) {
        self.status = None;
        self.hub.update(cx, |hub, cx| {
            hub.change_scripts(&self.label, structure, change, cx)
        });
    }

    fn edit_row(&mut self, index: usize, change: impl FnOnce(&mut Row), cx: &mut Context<Self>) {
        let page = self.page;
        self.edit(
            false,
            move |book| {
                if let Some(row) = book
                    .pages
                    .get_mut(page)
                    .and_then(|p| p.commands.get_mut(index))
                {
                    change(row);
                }
            },
            cx,
        );
    }

    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.page = self
            .page
            .min(self.hub.read(cx).scripts.book.pages.len() - 1);
        self.tabs.scroll_to_item(self.page);
        let rows = self.page(cx).commands.clone();
        self.fields = rows
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                let command = cx.new(|cx| {
                    InputState::new(window, cx)
                        .context_menu(false)
                        .default_value(r.command)
                });
                let note = cx.new(|cx| {
                    InputState::new(window, cx)
                        .context_menu(false)
                        .default_value(r.note)
                        .placeholder("备注")
                });
                let delay = number(r.delay_ms, window, cx);
                let mut listeners = Vec::new();
                for (kind, field) in [&command, &delay, &note].into_iter().enumerate() {
                    listeners.push(
                        cx.subscribe(field, move |this, state, ev: &InputEvent, cx| {
                            let input = state.read(cx);
                            if input.is_composing() {
                                return;
                            }
                            if matches!(ev, InputEvent::Change) {
                                let text = input.value().to_string();
                                this.edit_row(
                                    i,
                                    move |row| match kind {
                                        0 => row.command = text,
                                        1 => row.delay_ms = text.parse().unwrap_or(0),
                                        _ => row.note = text,
                                    },
                                    cx,
                                );
                            } else if kind == 0
                                && matches!(ev, InputEvent::PressEnter { shift: false, .. })
                            {
                                this.send_one(i, cx);
                            }
                        }),
                    );
                }
                Fields {
                    command,
                    delay,
                    note,
                    _listeners: listeners,
                }
            })
            .collect();
        if let Some(row_idx) = self.pending_focus_row.take() {
            if let Some(f) = self.fields.get(row_idx) {
                f.command.update(cx, |s, cx| s.focus(window, cx));
                self.scroll.scroll_to_item(row_idx);
            }
        }
    }

    fn sync_fields(&self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.page(cx).commands.clone();
        for (field, row) in self.fields.iter().zip(rows) {
            for (input, value) in [
                (&field.command, row.command),
                (&field.delay, row.delay_ms.to_string()),
                (&field.note, row.note),
            ] {
                let state = input.read(cx);
                if !state.is_composing() && state.value().as_ref() != value {
                    input.update(cx, |s, cx| s.set_value(value, window, cx));
                }
            }
        }
    }

    fn select_page(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i != self.page {
            self.page_epoch = self.page_epoch.wrapping_add(1);
        }
        self.page = i;
        self.prompt = None;
        self.rebuild(window, cx);
        self.scroll.scroll_to_item(0);
        self.tabs.scroll_to_item(i);
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let cur_page = self.page;
        match self.prompt.take() {
            Some(Prompt::Rename(target)) => {
                let title = self.name.read(cx).value().trim().to_owned();
                if !title.is_empty() {
                    self.edit(
                        false,
                        move |b| {
                            if let Some(p) = b.pages.get_mut(target) {
                                p.name = title;
                            }
                        },
                        cx,
                    );
                }
            }
            Some(Prompt::EditNote(row_idx)) => {
                let text = self.note_input.read(cx).value().trim().to_owned();
                self.edit_row(row_idx, move |r| r.note = text, cx);
            }
            Some(Prompt::Delete(target)) if self.hub.read(cx).scripts.book.pages.len() > 1 => {
                if self.page > target {
                    self.page -= 1;
                }
                self.edit(
                    true,
                    move |b| {
                        if target < b.pages.len() && b.pages.len() > 1 {
                            b.pages.remove(target);
                        }
                    },
                    cx,
                );
            }
            Some(Prompt::Clear) => self.edit(
                true,
                move |b| b.pages[cur_page].commands.fill(Row::default()),
                cx,
            ),
            _ => {}
        }
        cx.notify();
    }

    fn start_rename_page(&mut self, target: usize, w: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .hub
            .read(cx)
            .scripts
            .book
            .pages
            .get(target)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        self.prompt = Some(Prompt::Rename(target));
        self.name.update(cx, |state, cx| {
            state.set_value(name, w, cx);
            state.focus(w, cx);
        });
        cx.notify();
    }

    fn start_edit_note(&mut self, row_idx: usize, w: &mut Window, cx: &mut Context<Self>) {
        let note = self
            .page(cx)
            .commands
            .get(row_idx)
            .map(|r| r.note.clone())
            .unwrap_or_default();
        self.prompt = Some(Prompt::EditNote(row_idx));
        self.note_input.update(cx, |state, cx| {
            state.set_value(note, w, cx);
            state.focus(w, cx);
        });
        cx.notify();
    }

    fn insert_row_below(&mut self, idx: usize, cx: &mut Context<Self>) {
        let page = self.page;
        let insert_at = idx + 1;
        self.pending_focus_row = Some(insert_at);
        self.edit(
            true,
            move |b| {
                let cmds = &mut b.pages[page].commands;
                let pos = insert_at.min(cmds.len());
                cmds.insert(pos, Row::default());
            },
            cx,
        );
    }

    pub fn sync_port(
        &mut self,
        port: Option<neoserial_core::services::connection::WindowPort>,
        cx: &mut Context<Self>,
    ) {
        if self.port != port {
            self.port = port;
            self.running = None;
            self.status = None;
            if let Some(p) = &self.port {
                let core = &self.hub.read(cx).core;
                if let Ok(states) = core.sequences.lock() {
                    if let Some(s) = states.get(&p.port).filter(|s| s.running) {
                        self.running = Some(Running {
                            id: s.run_id,
                            started: Instant::now(),
                            page: usize::MAX,
                            progress: None,
                        });
                    }
                }
            }
            cx.notify();
        }
    }

    fn send_one(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(port) = self.port.clone() else {
            return;
        };
        let Some(row) = self.page(cx).commands.get(i) else {
            return;
        };
        if row.command.trim().is_empty() {
            return;
        }
        let core = &self.hub.read(cx).core;
        let ending = if row.enter { "Crlf" } else { "None" };
        self.status = Some(
            send::send(core, row.command.clone(), ending, row.hex, &port)
                .map(|n| format!("已提交第 {} 行 · {n} 字节", i + 1)),
        );
        self.schedule_status_fade(cx);
        cx.notify();
    }

    fn schedule_status_fade(&mut self, cx: &mut Context<Self>) {
        self._status_clear_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |panel, cx| {
                if panel.status.as_ref().is_some_and(Result::is_ok) {
                    panel.status = None;
                    cx.notify();
                }
            });
        }));
    }

    fn run(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let port = self.port.clone().ok_or("未连接串口")?;
        let count = self
            .count
            .read(cx)
            .value()
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("循环次数必须大于 0")?;
        let interval = self
            .interval
            .read(cx)
            .value()
            .parse::<u32>()
            .map_err(|_| "请输入循环间隔")?;
        let rows = self.page(cx).runnable()?;
        let core = &self.hub.read(cx).core;
        sequence::run_for_window(core, rows, count, interval, &port)?;
        let id = core
            .sequences
            .lock()
            .map_err(|e| e.to_string())?
            .get(&port.port)
            .ok_or("序列已失效")?
            .run_id;
        self.running = Some(Running {
            id,
            started: Instant::now(),
            page: self.page,
            progress: None,
        });
        self.order_mode = false;
        self.status = None;
        Ok(())
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let (Some(port), Some(run)) = (
            self.port.as_ref().map(|t| t.port.as_str()),
            self.running.as_ref(),
        ) else {
            return;
        };
        let core = &self.hub.read(cx).core;
        if sequence::sequence_abort_run(&core.sequences, port, Some(run.id)) {
            self.done(true, cx);
        } else {
            self.running = None;
            self.status = Some(Err("原序列已结束或被替换，未停止其他序列".into()));
        }
        cx.notify();
    }

    pub fn progress(&mut self, progress: SequenceProgress, cx: &mut Context<Self>) {
        if self.port.as_ref().map(|t| t.port.as_str()) != Some(progress.port.as_str()) {
            return;
        }
        let core = &self.hub.read(cx).core;
        let valid = core.sequences.lock().is_ok_and(|m| {
            m.get(&progress.port)
                .is_some_and(|s| s.run_id == progress.run_id && (s.running || s.completed))
        });
        if !valid {
            return;
        }
        if self
            .running
            .as_ref()
            .is_none_or(|r| r.id != progress.run_id)
        {
            self.running = Some(Running {
                id: progress.run_id,
                started: Instant::now(),
                page: usize::MAX,
                progress: None,
            });
        }
        let running = self.running.as_mut().unwrap();
        if running.page == self.page {
            self.scroll.scroll_to_item(progress.row.saturating_sub(1));
        }
        running.progress = Some(progress);
        cx.notify();
    }

    pub fn done(&mut self, aborted: bool, cx: &mut Context<Self>) {
        let Some(port) = self.port.as_ref().map(|t| t.port.as_str()) else {
            return;
        };
        let core = &self.hub.read(cx).core;
        if sequence::sequence_get_state(&core.sequences, port).0 {
            return;
        }
        if let Some(run) = self.running.take() {
            let sent = run.progress.map_or(0, |p| p.sent);
            self.status = Some(Ok(format!(
                "{} · {sent} 条 · {:.1} 秒",
                if aborted { "已停止" } else { "已完成" },
                run.started.elapsed().as_secs_f32()
            )));
            self.schedule_status_fade(cx);
            cx.notify();
        }
    }

    pub(super) fn import(&mut self, legacy: Option<PathBuf>, cx: &mut Context<Self>) {
        self.status = None;
        self._status_clear_task = None;
        cx.notify();
        let hub = self.hub.read(cx);
        let revision = hub.scripts.revision;
        let core = hub.core.clone();
        let from_legacy = legacy.is_some();
        // 首次迁移时定位到旧版目录，避免默认选中本机同名的空草稿。
        let initial_dir = self
            .legacy_file
            .as_ref()
            .filter(|_| hub.scripts.book.command_count() == 0)
            .and_then(|file| file.parent().map(PathBuf::from));
        let request = crate::host::dialog::OpenFileRequest {
            title: "导入快捷指令（JSON 或 INI）".into(),
            initial_dir,
            filters: vec![
                crate::host::dialog::FileFilter::new("快捷指令 (*.json;*.ini)", "*.json;*.ini"),
                crate::host::dialog::FileFilter::new("JSON 文件 (*.json)", "*.json"),
                crate::host::dialog::FileFilter::new("INI 文件 (*.ini)", "*.ini"),
                crate::host::dialog::FileFilter::new("所有文件 (*.*)", "*.*"),
            ],
        };
        cx.spawn(async move |this, cx| {
            let selected = match legacy {
                Some(path) => Ok(Some(path)),
                None => crate::host::dialog::open_file_async(request)
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err("无法获取选择的文件".into())),
            };
            let result = match selected {
                Ok(None) => return,
                Err(e) => Err(e),
                Ok(Some(path))
                    if path == core.paths.sequence_auto_file()
                        || core
                            .shared
                            .as_ref()
                            .is_some_and(|db| db.protected_path(&path)) =>
                {
                    Err("选中的是当前 GPUI 的自动保存文件，请选择其他文件或从旧版导入".into())
                }
                Ok(Some(path)) => core
                    .runtime
                    .spawn(sequence::load_sequence_config(
                        path.to_string_lossy().into_owned(),
                    ))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r),
            };
            let _ = this.update(cx, |panel, cx| {
                let current = &panel.hub.read(cx).scripts;
                let loaded = if revision != current.revision {
                    Err("选择文件期间草稿已改变，请重新导入".into())
                } else if panel.running.is_some() {
                    Err("序列运行期间无法导入，请结束后重试".into())
                } else {
                    result.and_then(|mut data| {
                        // 直接迁移旧版快捷指令时，保留 GPUI 当前的数据处理工具和模板。
                        if from_legacy && data.first().is_some_and(|m| m.get("type").is_some()) {
                            data.retain(|m| m["type"] == "quick_commands");
                        }
                        ScriptBook::import_commands(data, &current.book)
                    })
                };
                match loaded {
                    Ok(book) => {
                        let pages = book.pages.len();
                        let count = book.command_count();
                        let can_save = !current.read_only;
                        panel.page = book
                            .pages
                            .iter()
                            .position(|page| {
                                page.commands
                                    .iter()
                                    .any(|row| !row.command.trim().is_empty())
                            })
                            .unwrap_or(0);
                        panel.page_epoch = panel.page_epoch.wrapping_add(1);
                        panel.pending_focus_row = None;
                        panel.context_menu = None;
                        panel.scroll.scroll_to_item(0);
                        panel.edit(true, |current| *current = book, cx);
                        let source = if from_legacy { "从旧版" } else { "" };
                        panel.status = Some(if can_save {
                            Ok(format!("已{source}导入 {pages} 个页签，{count} 条指令"))
                        } else {
                            Err(format!(
                                "已载入 {pages} 个页签，{count} 条指令，当前只读，请另存为"
                            ))
                        });
                    }
                    Err(e) => panel.status = Some(Err(e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export(&mut self, ini: bool, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let core = Arc::clone(&hub.core);
        let book = hub.scripts.book.clone();
        let ext = if ini { "ini" } else { "json" };
        let picker = crate::host::dialog::save_file_async(crate::host::dialog::SaveFileRequest {
            title: if ini {
                "导出快捷指令为 INI".into()
            } else {
                "导出快捷指令为 JSON".into()
            },
            initial_dir: Some(core.paths.config_dir.clone()),
            default_name: Some(format!("commands.{ext}")),
            default_ext: Some(ext.into()),
            filters: vec![
                if ini {
                    crate::host::dialog::FileFilter::new("INI 文件 (*.ini)", "*.ini")
                } else {
                    crate::host::dialog::FileFilter::new("JSON 文件 (*.json)", "*.json")
                },
                crate::host::dialog::FileFilter::new("所有文件 (*.*)", "*.*"),
            ],
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut path))) = picker.recv().await else {
                return;
            };
            if path.extension().is_none() {
                path.set_extension(ext);
            }
            let result = if !path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case(ext))
            {
                Err(format!("文件扩展名应为 .{ext}"))
            } else if path == core.paths.sequence_auto_file()
                || core
                    .shared
                    .as_ref()
                    .is_some_and(|db| db.protected_path(&path))
            {
                Err("请选择其他文件名，避免覆盖自动保存文件".into())
            } else {
                core.runtime
                    .spawn_blocking(move || {
                        let text = if ini {
                            book.ini()
                        } else {
                            serde_json::to_string_pretty(&book.modules())
                                .map_err(|e| e.to_string())?
                        };
                        std::fs::write(path, text).map_err(|e| e.to_string())
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r)
            };
            let _ = this.update(cx, |panel, cx| {
                panel.status = Some(result.map(|_| format!("已导出 {ext}")));
                cx.notify();
            });
        })
        .detach();
    }
}

mod layout;
