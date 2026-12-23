//! 设置、指令组与数据目录服务。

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
    pub shared: Option<String>,
    pub config: String,
    pub local: String,
    pub mode: DirMode,
}

pub fn data_dirs(core: &AppCore) -> DataDirs {
    DataDirs {
        shared: core
            .shared
            .as_ref()
            .map(|s| s.root.to_string_lossy().into_owned()),
        config: core.paths.config_dir.to_string_lossy().to_string(),
        local: core.paths.local_dir.to_string_lossy().to_string(),
        mode: core.paths.mode,
    }
}

/// 在系统资源管理器中打开配置或缓存目录。
pub fn open_data_dir(core: &AppCore, cache: bool, shared: bool) -> Result<(), String> {
    let dir = if shared {
        &core.shared.as_ref().ok_or("当前为独立配置")?.root
    } else if cache {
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
    save_preferences(core, &s, &mut settings)?;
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
    let mut next = s.apply_patch(patch)?;
    save_preferences(core, &s, &mut next)?;
    *s = next.clone();
    Ok(next)
}

/// 只有末窗弹窗中的明确选择才写入。启用托盘与记录选择在同一次原子保存中完成。
pub fn save_mcp_close_choice(core: &AppCore, keep_running: bool) -> Result<(), String> {
    {
        let mut current = core.settings.lock().map_err(|e| e.to_string())?;
        let mut next = current.clone();
        next.mcp.background_prompt_answered = true;
        next.ui.background_mode = keep_running;
        next.save_to(&core.paths.settings_file())
            .map_err(|e| e.to_string())?;
        *current = next;
    }
    core.host.sync_background_mode(keep_running);
    core.emit_global(GlobalEvent::SettingsChanged);
    Ok(())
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
        let mut next = current.apply_patch(&patch)?;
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
        if let Some(db) = &worker.shared {
            db.commit(&current, &mut next, key.as_deref(), |s| {
                s.save_to(&worker.paths.settings_file())
            })?;
            *current = next;
            drop(current);
            super::command_index::enforce_history_limit(&worker);
            return Ok(());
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
    let mut next = settings.clone();
    next.command_groups = groups;
    save_preferences(core, &settings, &mut next)?;
    *settings = next;
    Ok(())
}

fn save_preferences(core: &AppCore, current: &Settings, next: &mut Settings) -> Result<(), String> {
    let save = |s: &Settings| s.save_to(&core.paths.settings_file());
    if let Some(db) = &core.shared {
        return db.commit(current, next, None, save);
    }
    save(next).map_err(|e| e.to_string())
}
