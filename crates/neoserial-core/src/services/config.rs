//! 设置、指令组、数据目录与自定义主题文件读写服务。

use std::sync::Arc;

use crate::config::command_group::CommandGroup;
use crate::config::settings::Settings;
use crate::events::GlobalEvent;
use crate::paths::DirMode;
use crate::state::AppCore;

pub fn get_settings(core: &AppCore) -> Result<Settings, String> {
    let settings = core.settings.lock().map_err(|e| e.to_string())?;
    Ok(settings.clone())
}

/// 当前使用的数据目录快照（供设置页展示）。
#[derive(Clone, Debug, serde::Serialize)]
pub struct DataDirs {
    pub config: String,
    pub local: String,
    pub mode: DirMode,
}

pub fn data_dirs(core: &AppCore) -> DataDirs {
    DataDirs {
        config: core.paths.config_dir.to_string_lossy().to_string(),
        local: core.paths.local_dir.to_string_lossy().to_string(),
        mode: core.paths.mode,
    }
}

/// 在系统资源管理器中打开配置或缓存目录。
pub fn open_data_dir(core: &AppCore, cache: bool) -> Result<(), String> {
    let dir = if cache {
        &core.paths.local_dir
    } else {
        &core.paths.config_dir
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("建目录失败: {}", e))?;
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("打开目录失败: {}", e))?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("打开目录失败: {}", e))?;
    }
    Ok(())
}

pub async fn save_settings(core: Arc<AppCore>, settings: Settings) -> Result<(), String> {
    let core_bg = Arc::clone(&core);
    let bg_mode = tokio::task::spawn_blocking(move || {
        let next_bg = save_settings_impl(&core_bg, settings)?;
        crate::services::command_index::enforce_history_limit(&core_bg);
        Ok::<bool, String>(next_bg)
    })
    .await
    .map_err(|e| format!("保存设置任务执行异常: {}", e))??;

    core.host.sync_background_mode(bg_mode);
    core.emit_global(GlobalEvent::SettingsChanged);
    Ok(())
}

pub(crate) fn save_settings_impl(core: &AppCore, mut settings: Settings) -> Result<bool, String> {
    let mut s = core.settings.lock().map_err(|e| e.to_string())?;
    settings.merge_backend_owned(&s);
    settings
        .save_to(&core.paths.settings_file())
        .map_err(|e| e.to_string())?;
    let bg = settings.ui.background_mode;
    *s = settings;
    Ok(bg)
}

pub async fn patch_settings(
    core: Arc<AppCore>,
    patch: serde_json::Value,
) -> Result<Settings, String> {
    let core_bg = Arc::clone(&core);
    let next = tokio::task::spawn_blocking(move || {
        let next = patch_settings_impl(&core_bg, &patch)?;
        crate::services::command_index::enforce_history_limit(&core_bg);
        Ok::<Settings, String>(next)
    })
    .await
    .map_err(|e| format!("保存设置任务执行异常: {}", e))??;

    core.host.sync_background_mode(next.ui.background_mode);
    core.emit_global(GlobalEvent::SettingsChanged);
    Ok(next)
}

pub fn patch_settings_impl(core: &AppCore, patch: &serde_json::Value) -> Result<Settings, String> {
    let mut s = core.settings.lock().map_err(|e| e.to_string())?;
    let next = s.apply_patch(patch)?;
    next.save_to(&core.paths.settings_file())
        .map_err(|e| e.to_string())?;
    *s = next.clone();
    Ok(next)
}

/// 设置窗口只提交改动的字段。凭据独立经 DPAPI 写入，绝不并入设置或事件。
pub async fn commit_dialog(
    core: Arc<AppCore>,
    patch: serde_json::Value,
    key: Option<String>,
) -> Result<(), String> {
    let worker = core.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut current = worker.settings.lock().map_err(|e| e.to_string())?;
        let next = current.apply_patch(&patch)?;
        if next.mcp.port < 1024 && patch["mcp"].get("port").is_some() {
            return Err("MCP 端口须为 1024–65535 的整数".into());
        }
        if let Some(url) = patch["command_index"]["base_url"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            let valid = reqwest::Url::parse(url).is_ok_and(|u| {
                matches!(u.scheme(), "http" | "https")
                    && u.has_host()
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.query().is_none()
                    && u.fragment().is_none()
            });
            if !valid {
                return Err("请填写不含凭据或查询参数的 HTTP/HTTPS 知识库地址".into());
            }
        }
        let path = worker.paths.credential_file();
        let mut original = None;
        if let Some(value) = &key {
            original = match std::fs::read(&path) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(format!("无法读取原凭据：{e}")),
            };
            crate::config::secret::set_user_key_at(&path, value)?;
        }
        if let Err(error) = next.save_to(&worker.paths.settings_file()) {
            if key.is_some() {
                let restored = match original {
                    Some(blob) => std::fs::write(&path, blob),
                    None if path.exists() => std::fs::remove_file(&path),
                    None => Ok(()),
                };
                if let Err(e) = restored {
                    return Err(format!("保存设置失败：{error}。凭据回滚失败：{e}"));
                }
            }
            return Err(format!("保存设置失败：{error}"));
        }
        *current = next;
        drop(current);
        super::command_index::enforce_history_limit(&worker);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;
    core.host.sync_background_mode(core.background_mode());
    core.emit_global(GlobalEvent::SettingsChanged);
    Ok(())
}

pub async fn save_commands(core: Arc<AppCore>, groups: Vec<CommandGroup>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || save_commands_impl(&core, groups))
        .await
        .map_err(|e| format!("保存指令组任务执行异常: {}", e))?
}

fn save_commands_impl(core: &AppCore, groups: Vec<CommandGroup>) -> Result<(), String> {
    let mut settings = core.settings.lock().map_err(|e| e.to_string())?;
    settings.command_groups = groups;
    settings
        .save_to(&core.paths.settings_file())
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn export_theme_file(path: String, data: serde_json::Value) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let text = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("写入主题文件失败: {}", e))
    })
    .await
    .map_err(|e| format!("导出主题任务执行异常: {}", e))?
}

pub async fn import_theme_file(path: String) -> Result<serde_json::Value, String> {
    let text = tokio::task::spawn_blocking(move || {
        std::fs::read_to_string(&path).map_err(|e| format!("读取主题文件失败: {}", e))
    })
    .await
    .map_err(|e| format!("导入主题任务执行异常: {}", e))??;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("主题文件不是有效 JSON: {}", e))
}
