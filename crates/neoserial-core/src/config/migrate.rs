//! 存量数据的一次性迁移（纯 Rust 核心版：彻底剥离 WebView2 profile 清理逻辑）。
//!
//! 每步只在检测到旧状态时动手，重复执行无害；失败一律降级不阻断启动。

use std::fs;
use std::path::Path;

use crate::paths::StoragePaths;

/// 需要从配置目录搬到缓存目录的文件（可重建的缓存，不该跟着漫游配置同步）。
const CACHE_FILES: [&str; 2] = ["command-index.json", "command-index.json.bad"];

/// 基于显式注入的 `StoragePaths` 执行一次性存量迁移（绝不触碰 WebView2 目录）。
pub fn run_once(paths: &StoragePaths) {
    migrate_data_dirs(&paths.config_dir, &paths.local_dir);
}

/// 纯路径参数版本：将旧版缓存搬至 local 目录，并将旧版明文 API Key 迁入 DPAPI 凭据文件。
pub fn migrate_data_dirs(config: &Path, local: &Path) {
    if config != local {
        move_cache_files(config, local);
    }
    let settings_path = config.join("settings.json");
    let cred_path = config.join(super::secret::CREDENTIAL_FILE);
    move_plaintext_api_key(&settings_path, &cred_path);
}

fn move_cache_files(config: &Path, local: &Path) {
    for name in CACHE_FILES {
        let from = config.join(name);
        let to = local.join(name);
        if !from.exists() || to.exists() {
            continue;
        }
        if let Some(parent) = to.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let moved = fs::rename(&from, &to).is_ok()
            || (fs::copy(&from, &to).is_ok() && fs::remove_file(&from).is_ok());
        if moved {
            log::info!("已迁移 {} 到 {}", name, local.display());
        } else {
            log::warn!(
                "迁移 {} 失败,保留在 {}(下次刷新会在新位置重建)",
                name,
                config.display()
            );
        }
    }
}

fn move_plaintext_api_key(settings_path: &Path, cred_path: &Path) {
    let text = match fs::read_to_string(settings_path) {
        Ok(t) => t,
        Err(_) => return,
    };
    let v: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return,
    };
    let legacy = match v.pointer("/command_index/api_key").and_then(|k| k.as_str()) {
        Some(k) => k.trim().to_string(),
        None => return,
    };

    if !legacy.is_empty() && legacy != super::secret::builtin_api_key() {
        if let Err(e) = super::secret::set_user_key_at(cred_path, &legacy) {
            log::warn!(
                "迁移知识库 Key 到凭据文件失败,settings.json 暂不重写: {}",
                e
            );
            return;
        }
        log::info!("知识库 Key 已迁移到凭据文件(DPAPI 加密)");
    }

    let backup = settings_path.with_extension("json.bak.pre-secret");
    if !backup.exists() {
        let _ = fs::copy(settings_path, &backup);
    }
    let s = super::settings::Settings::load_from(settings_path);
    if let Err(e) = s.save_to(settings_path) {
        log::warn!("重写 settings.json(移除明文 Key)失败: {}", e);
    } else {
        log::info!("settings.json 已重写:不再包含明文 API Key");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::secret::{read_user_key_at, UserKey};

    fn tmp_dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "neoserial_core_mig_{}_{}",
            std::process::id(),
            name
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn test_move_cache_files_moves_and_skips_existing() {
        let dir = tmp_dir("cache");
        let (config, local) = (dir.join("roaming"), dir.join("local"));
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("command-index.json"), b"old").unwrap();
        move_cache_files(&config, &local);
        assert_eq!(fs::read(local.join("command-index.json")).unwrap(), b"old");
        assert!(!config.join("command-index.json").exists());

        fs::write(config.join("command-index.json"), b"stale").unwrap();
        move_cache_files(&config, &local);
        assert_eq!(fs::read(local.join("command-index.json")).unwrap(), b"old");
        assert!(config.join("command-index.json").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn test_plaintext_key_moves_into_credential_file() {
        let dir = tmp_dir("key");
        let settings = dir.join("settings.json");
        let cred = dir.join("kb-credential.dat");

        let mut v =
            serde_json::to_value(crate::config::settings::Settings::default_settings()).unwrap();
        v["command_index"]["api_key"] = serde_json::json!("kb_user_typed");
        v["command_index"]["base_url"] = serde_json::json!("http://h:8200");
        v["command_index"]["suggest_min_chars"] = serde_json::json!(4);
        fs::write(&settings, serde_json::to_string_pretty(&v).unwrap()).unwrap();

        move_plaintext_api_key(&settings, &cred);

        match read_user_key_at(&cred) {
            UserKey::Ok(k) => assert_eq!(k, "kb_user_typed"),
            _ => panic!("Key 应已进凭据文件"),
        }
        let rewritten = fs::read_to_string(&settings).unwrap();
        assert!(!rewritten.contains("api_key"));
        assert!(!rewritten.contains("kb_user_typed"));
        assert!(settings.with_extension("json.bak.pre-secret").exists());
        let s = crate::config::settings::Settings::load_from(&settings);
        assert_eq!(s.command_index.base_url, "http://h:8200");
        assert_eq!(s.command_index.suggest_min_chars, 4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_no_legacy_key_leaves_file_untouched() {
        let dir = tmp_dir("clean");
        let settings = dir.join("settings.json");
        let cred = dir.join("kb-credential.dat");
        let text =
            serde_json::to_string_pretty(&crate::config::settings::Settings::default_settings())
                .unwrap();
        fs::write(&settings, &text).unwrap();

        move_plaintext_api_key(&settings, &cred);
        assert_eq!(fs::read_to_string(&settings).unwrap(), text);
        assert!(!settings.with_extension("json.bak.pre-secret").exists());
        assert!(!cred.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
