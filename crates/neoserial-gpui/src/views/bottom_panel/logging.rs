use super::{BottomPanel, BottomPanelEvent, GlobalAppHub};
use gpui_kit::gpui::Context;
use neoserial_core::logging::port_log_manager::default_log_path;
use neoserial_core::services::logging::{self, LoggingStatus};
use std::sync::Arc;

pub(super) struct LogControls {
    label: String,
    pub(super) status: LoggingStatus,
    // 对话框新选的文件尚未开始，不能因旧文件的停止通知而切成续写。
    pub(super) selected_path: Option<String>,
    pub(super) busy: bool,
    revision: u64,
    // 同一窗口依次处理启动、切换和停止，其他窗口独立运行。
    operations: Arc<tokio::sync::Mutex<()>>,
}

impl LogControls {
    pub(super) fn new(label: String) -> Self {
        Self {
            label,
            status: LoggingStatus::default(),
            selected_path: None,
            busy: false,
            revision: 0,
            operations: Arc::default(),
        }
    }

    pub(super) fn path(&self) -> Option<&str> {
        self.selected_path
            .as_deref()
            .or(self.status.path.as_deref())
    }

    fn select(&mut self, status: LoggingStatus) {
        self.revision += 1;
        self.status = status;
        self.selected_path = None;
        self.busy = false;
    }

    fn apply(&mut self, status: &LoggingStatus) -> bool {
        if self.status.port != status.port {
            return false;
        }
        if status.active {
            self.selected_path = None;
        }
        self.status = status.clone();
        true
    }
}

impl BottomPanel {
    pub(crate) fn select_logging_port(&mut self, port: &str, cx: &mut Context<Self>) {
        let old = &self.logging.status;
        if old.port == port {
            return;
        }
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        let label = self.logging.label.clone();
        if !old.port.is_empty() && (old.active || self.logging.busy) {
            let previous = old.port.clone();
            let owner = label.clone();
            let gate = self.logging.operations.clone();
            let runtime = core.runtime.clone();
            let core = core.clone();
            cx.spawn(async move |_, _| {
                let _guard = gate.lock().await;
                let _ = runtime
                    .spawn_blocking(move || {
                        logging::stop_if_owned(&core, &owner, &previous);
                    })
                    .await;
            })
            .detach();
        }
        self.logging
            .select(logging::window_status(&core, &label, port));
        cx.notify();
    }

    pub(crate) fn sync_logging_status(
        &mut self,
        status: &LoggingStatus,
        cx: &mut Context<Self>,
    ) -> bool {
        let accepted = self.logging.apply(status);
        if accepted {
            cx.notify();
        }
        accepted
    }

    pub(super) fn handle_pick_log_path(&mut self, cx: &mut Context<Self>) {
        if self.logging.busy {
            return;
        }
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        let default_dir = core.paths.default_logs_dir();
        let _ = std::fs::create_dir_all(&default_dir);
        let stamp = neoserial_core::util::time_fmt::now_local_compact();
        let port = &self.logging.status.port;
        let suggested = if port.is_empty() {
            format!("neoserial_{stamp}.log")
        } else {
            default_log_path(std::path::Path::new(""), port, &stamp)
                .to_string_lossy()
                .into_owned()
        };
        let rx = crate::host::dialog::save_file_async(crate::host::dialog::SaveFileRequest {
            title: "选择串口日志保存位置".into(),
            initial_dir: Some(default_dir),
            default_name: Some(suggested),
            default_ext: Some("log".into()),
            filters: vec![
                crate::host::dialog::FileFilter::new("日志文件 (*.log;*.txt)", "*.log;*.txt"),
                crate::host::dialog::FileFilter::new("所有文件 (*.*)", "*.*"),
            ],
        });
        let revision = self.logging.revision;
        self.logging.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = rx.recv().await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |panel, cx| {
                if panel.logging.revision != revision {
                    return;
                }
                panel.logging.busy = false;
                match result {
                    Ok(Some(path)) => {
                        let path = path.to_string_lossy().into_owned();
                        if panel.logging.status.active {
                            panel.change_logging(Some(path), cx);
                        } else {
                            panel.logging.selected_path = Some(path);
                            panel.logging.status.error = None;
                        }
                    }
                    Ok(None) => {}
                    Err(detail) => cx.emit(BottomPanelEvent::Error {
                        title: "选择日志路径失败".into(),
                        detail,
                    }),
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(test)]
    pub(crate) fn logging_status(&self) -> &LoggingStatus {
        &self.logging.status
    }

    #[cfg(test)]
    pub(crate) fn logging_busy(&self) -> bool {
        self.logging.busy
    }

    pub(crate) fn handle_toggle_logging(&mut self, cx: &mut Context<Self>) {
        if self.logging.busy {
            return;
        }
        if self.logging.path().is_none() && !self.logging.status.active {
            self.handle_pick_log_path(cx);
            return;
        }
        self.change_logging(None, cx);
    }

    fn change_logging(&mut self, next_path: Option<String>, cx: &mut Context<Self>) {
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        let label = self.logging.label.clone();
        let port = self.logging.status.port.clone();
        let stopping = self.logging.status.active;
        let path = self.logging.selected_path.clone();
        let revision = self.logging.revision;
        let gate = self.logging.operations.clone();
        self.logging.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let _guard = gate.lock().await;
            if !this
                .read_with(cx, |panel, _| panel.logging.revision == revision)
                .unwrap_or(false)
            {
                return;
            }
            let app = core.clone();
            let result = core
                .runtime
                .spawn_blocking(move || {
                    if stopping {
                        logging::stop_for_window(&app, &label, &port)?;
                    } else {
                        logging::start_for_window(&app, &label, &port, path)?;
                    }
                    Ok(logging::window_status(&app, &label, &port))
                })
                .await
                .unwrap_or_else(|e| Err(format!("日志存盘任务异常: {e}")));
            let _ = this.update(cx, |panel, cx| {
                if panel.logging.revision != revision {
                    return;
                }
                panel.logging.busy = false;
                match result {
                    Ok(status) => {
                        panel.logging.apply(&status);
                        if !status.active {
                            panel.logging.selected_path = next_path;
                        }
                    }
                    Err(detail) => {
                        panel.logging.status.error = Some(detail.clone());
                        let title = if stopping {
                            "停止存盘失败"
                        } else {
                            "启动日志存盘失败"
                        };
                        cx.emit(BottomPanelEvent::Error {
                            title: title.into(),
                            detail,
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(port: &str, active: bool, path: Option<&str>) -> LoggingStatus {
        LoggingStatus {
            port: port.into(),
            active,
            path: path.map(str::to_owned),
            error: None,
        }
    }

    #[test]
    fn change_port_resets_path_and_ignores_late_events() {
        let mut controls = LogControls::new("win-a".into());
        let first = status("COM5", true, Some("first.log"));
        controls.select(first.clone());
        controls.busy = true;
        let previous = controls.revision;
        controls.select(status("COM6", false, None));
        assert_ne!(controls.revision, previous);
        assert!(!controls.busy);
        assert!(!controls.apply(&first));
        assert!(!controls.status.active);
        assert!(controls.path().is_none());
    }

    #[test]
    fn new_file_choice_survives_the_previous_stop_notification() {
        let mut controls = LogControls::new("win-a".into());
        controls.select(status("COM5", false, Some("previous.log")));
        controls.selected_path = Some("next.log".into());
        controls.apply(&status("COM5", false, Some("previous.log")));
        assert_eq!(controls.path(), Some("next.log"));
        controls.apply(&status("COM5", true, Some("next.log")));
        controls.apply(&status("COM5", false, Some("next.log")));
        assert!(controls.selected_path.is_none());
        assert_eq!(controls.path(), Some("next.log"));
    }
}
