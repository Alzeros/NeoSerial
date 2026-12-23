//! NeoSerial 0.4 共享数据协议。与另一分支的 shared/ 保持一致，两个构建互不依赖。
//! 锁覆盖整个读改写，文件替换后才通知界面。偏好使用白名单，凭据永不进入 Settings。
use crate::config::{secret, send_history::SendHistory, settings::Settings};
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub mod handoff;
mod merge;
mod migrate;
pub mod switch;
#[cfg(test)]
mod tests;

const SEQUENCE: &str = "sequence.json";
const HISTORY: &str = "send-history.json";
const PREFS: &str = "preferences.json";
const KEY: &str = "kb-credential.dat";
pub struct Store {
    pub root: PathBuf,
    pub notice: String,
    blocked: Option<String>,
}
fn optional(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("读取 {} 失败：{e}", path.display())),
    }
}
fn parse(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes))
        .map_err(|e| format!("JSON 格式错误：{e}"))
}
fn atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let temp = path.with_extension(format!("{}.tmp", rand::random::<u64>()));
    let mut file = File::create_new(&temp).map_err(|e| e.to_string())?;
    let result = (|| -> io::Result<()> {
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|e| format!("保存 {} 失败：{e}", path.display()))
}
fn write_json(path: &Path, v: &Value) -> Result<(), String> {
    atomic(
        path,
        &serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?,
    )
}
fn preferences(v: &Value) -> Value {
    let mut out = json!({});
    for field in ["last_port", "error_keywords", "command_groups"] {
        if let Some(value) = v.get(field) {
            out[field] = value.clone();
        }
    }
    for (name, keys) in [
        (
            "serial_defaults",
            &[
                "baud_rate",
                "data_bits",
                "parity",
                "stop_bits",
                "flow_control",
            ][..],
        ),
        ("presets", &["baud_rates"][..]),
        (
            "command_index",
            &[
                "base_url",
                "disabled_doc_ids",
                "auto_refresh",
                "suggest_enabled",
                "suggest_min_chars",
                "suggest_ignore_at_prefix",
                "suggest_max_manual",
                "suggest_max_history",
                "history_limit",
            ][..],
        ),
    ] {
        for &key in keys {
            if let Some(value) = v[name].get(key) {
                out[name][key] = value.clone();
            }
        }
    }
    // base_url 为空时 Settings 序列化会省略它，仍须能跨进程清除旧地址。
    if v.get("command_index").is_some() && out["command_index"]["base_url"].is_null() {
        out["command_index"]["base_url"] = json!("");
    }
    out
}

#[derive(Default, Clone, PartialEq)]
pub struct Stamp(Option<SystemTime>, u64);
impl Store {
    /// 便携、自定义目录默认不与标准配置串用。两端可显式指定同一独立共享目录。
    pub fn discover(native: bool, local: &Path, standard: bool) -> Option<Self> {
        let env = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let roaming = env("APPDATA")?;
        let classic = roaming.join("neoserial");
        let gpui = env("LOCALAPPDATA")?.join("neoserial-gpui");
        let explicit = env("NEOSERIAL_SHARED_DIR");
        if !standard && explicit.is_none() {
            return None;
        }
        let root = explicit
            .clone()
            .unwrap_or_else(|| roaming.join("neoserial-shared"));
        let (a, b) = if explicit.is_some() {
            let classic = env("NEOSERIAL_DATA_DIR").unwrap_or(classic);
            let gpui = env("NEOSERIAL_GPUI_DATA").unwrap_or(gpui);
            if native {
                (classic, local.to_owned())
            } else {
                (local.to_owned(), gpui)
            }
        } else {
            (classic, gpui)
        };
        Some(Self::open(root.clone(), &a, &b).unwrap_or_else(|err| Self {
            root,
            notice: format!("共享数据已暂停，原文件保留。{err}"),
            blocked: Some(err),
        }))
    }
    fn lock(&self) -> Result<File, String> {
        if let Some(e) = &self.blocked {
            return Err(e.clone());
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.root.join("write.lock"))
            .map_err(|e| e.to_string())?;
        let since = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(std::fs::TryLockError::WouldBlock)
                    if since.elapsed() < Duration::from_secs(3) =>
                {
                    std::thread::sleep(Duration::from_millis(12))
                }
                Err(e) => return Err(format!("共享数据暂时被占用：{e}")),
            }
        }
    }
    fn read(&self, name: &str) -> Result<Value, String> {
        if let Some(e) = &self.blocked {
            return Err(e.clone());
        }
        let path = self.root.join(name);
        let bytes = optional(&path)?.ok_or_else(|| format!("缺少共享文件 {}", path.display()))?;
        parse(&bytes).map_err(|e| format!("{}：{e}", path.display()))
    }
    pub fn stamp(&self) -> [Stamp; 3] {
        [SEQUENCE, HISTORY, PREFS].map(|name| {
            fs::metadata(self.root.join(name))
                .map(|m| Stamp(m.modified().ok(), m.len()))
                .unwrap_or_default()
        })
    }
    pub fn sequence_path(&self) -> PathBuf {
        self.root.join(SEQUENCE)
    }
    pub fn protected_path(&self, path: &Path) -> bool {
        let Ok(target) = path.canonicalize() else {
            return false;
        };
        [
            SEQUENCE,
            HISTORY,
            PREFS,
            KEY,
            "migration-v1.json",
            "write.lock",
        ]
        .iter()
        .any(|name| {
            self.root
                .join(name)
                .canonicalize()
                .is_ok_and(|p| p == target)
        })
    }
    pub fn read_sequence(&self) -> Result<Value, String> {
        merge::normalize(self.read(SEQUENCE)?)
    }
    pub fn save_sequence(&self, base: &Value, local: &Value) -> Result<Value, String> {
        let _guard = self.lock()?;
        let disk = self.read_sequence()?;
        let local = merge::normalize(local.clone())?;
        if local.as_array().is_none_or(|v| v.is_empty()) {
            return Err("拒绝用空模块列表覆盖共享指令".into());
        }
        let merged = merge::merge(base, &local, &disk, "modules")
            .map_err(|_| self.conflict("sequence", &local))?;
        if merged != disk {
            write_json(&self.sequence_path(), &merged)?;
        }
        Ok(merged)
    }
    fn conflict(&self, kind: &str, local: &Value) -> String {
        let dir = self.root.join("conflicts");
        let file = dir.join(format!(
            "{kind}-{}-{}.json",
            std::process::id(),
            rand::random::<u64>()
        ));
        match fs::create_dir_all(dir)
            .map_err(|e| e.to_string())
            .and_then(|_| write_json(&file, local))
        {
            Ok(()) => format!(
                "另一界面同时修改了相同内容，已保留共享版本。本地副本：{}",
                file.display()
            ),
            Err(e) => format!("共享数据冲突且备份失败，请手动导出。{e}"),
        }
    }

    pub fn history(&self) -> Result<Vec<String>, String> {
        serde_json::from_value(self.read(HISTORY)?).map_err(|e| e.to_string())
    }
    pub fn update_history(
        &self,
        mem: &mut SendHistory,
        edit: impl FnOnce(&mut SendHistory),
    ) -> Result<bool, String> {
        let _guard = self.lock()?;
        let disk = self.history()?;
        let mut next = SendHistory::from_items(disk.clone());
        edit(&mut next);
        if next.items() != disk {
            write_json(&self.root.join(HISTORY), &json!(next.items()))?;
        }
        let changed = next.items() != mem.items();
        *mem = next;
        Ok(changed)
    }

    pub fn refresh(&self, settings: &mut Settings) -> Result<bool, String> {
        let doc = self.read(PREFS)?;
        if !doc.is_object() {
            return Err("共享偏好格式错误".into());
        }
        let next = settings.apply_patch(&preferences(&doc))?;
        let changed = preferences(&json!(next)) != preferences(&json!(settings));
        if changed {
            *settings = next;
        }
        Ok(changed)
    }

    // 在同一文件中原子保存偏好和 DPAPI 密文。密文内还绑定生效地址，避免把旧密钥发送到新地址。
    pub fn commit(
        &self,
        current: &Settings,
        next: &mut Settings,
        key: Option<&str>,
        save_local: impl FnOnce(&Settings) -> io::Result<()>,
    ) -> Result<(), String> {
        let _guard = self.lock()?;
        let old = self.read(PREFS)?;
        if !old.is_object() {
            return Err("共享偏好格式错误".into());
        }
        Settings::default_settings().apply_patch(&preferences(&old))?;
        let base = preferences(&json!(current));
        let local = preferences(&json!(next));
        let disk = preferences(&old);
        let merged = merge::merge(&base, &local, &disk, "prefs")
            .map_err(|_| self.conflict("preferences", &local))?;
        *next = next.apply_patch(&merged)?;
        let mut doc = old.clone();
        for (name, v) in merged.as_object().unwrap() {
            if let (Some(existing), Some(fields)) = (doc[name].as_object_mut(), v.as_object()) {
                existing.extend(fields.clone());
            } else {
                doc[name] = v.clone();
            }
        }
        if let Some(index) = doc["command_index"].as_object_mut() {
            index.remove("api_key");
        }
        if let Some(key) = key {
            if current.command_index.effective_base_url() != next.command_index.effective_base_url()
                && local["command_index"]["base_url"] == base["command_index"]["base_url"]
            {
                return Err("知识库地址已在另一版中改变，请刷新后重试".into());
            }
            doc["credential"] = seal(&next.command_index.effective_base_url(), key)?;
        }
        if doc != old {
            write_json(&self.root.join(PREFS), &doc)?;
        }
        if let Err(e) = save_local(next) {
            if doc != old {
                write_json(&self.root.join(PREFS), &old)?;
            }
            return Err(e.to_string());
        }
        Ok(())
    }
    fn credential(&self, base: &str) -> Result<Option<String>, String> {
        let doc = self.read(PREFS)?;
        if doc["credential"].is_null() {
            return Ok(None);
        }
        let bytes: Vec<u8> =
            serde_json::from_value(doc["credential"].clone()).map_err(|_| "无效的密文")?;
        let decrypted = secret::unprotect(&bytes)?;
        let (bound, key): (String, String) =
            serde_json::from_slice(&decrypted).map_err(|_| "无法读取知识库凭据")?;
        if bound.trim_end_matches('/') != base.trim_end_matches('/') {
            return Err("知识库地址已变化，请重新设置密钥".into());
        }
        Ok(Some(key))
    }
    pub fn key_for(&self, base: &str) -> String {
        match self.credential(base) {
            Ok(Some(key)) => key,
            Ok(None) if base == crate::config::settings::builtin_base_url() => {
                secret::builtin_api_key()
            }
            _ => String::new(),
        }
    }
    pub fn key_state(&self, base: &str) -> secret::KeyState {
        match self.credential(base) {
            Ok(Some(_)) => secret::KeyState::Set,
            Ok(None) => secret::KeyState::Unset,
            Err(_) => secret::KeyState::Undecryptable,
        }
    }
}
fn seal(base: &str, key: &str) -> Result<Value, String> {
    if key.trim().is_empty() {
        return Ok(Value::Null);
    }
    let data = serde_json::to_vec(&(base, key.trim())).map_err(|e| e.to_string())?;
    Ok(json!(secret::protect(&data)?))
}

/// 比较三个独立快照，只在发生变更时读盘。相同时间戳的连续替换再由周期性内容比对兜底。
#[derive(Default)]
pub struct Monitor {
    stamps: [Stamp; 3],
    last: [Option<Vec<u8>>; 3],
    ticks: u8,
}
impl Monitor {
    pub fn changes(&mut self, store: &Store) -> [bool; 3] {
        let stamps = store.stamp();
        self.ticks = (self.ticks + 1) % 16;
        let mut changed = [false; 3];
        for (i, name) in [SEQUENCE, HISTORY, PREFS].iter().enumerate() {
            if self.ticks != 0 && self.stamps[i] == stamps[i] && self.last[i].is_some() {
                continue;
            }
            if let Ok(bytes) = fs::read(store.root.join(name)) {
                changed[i] = self.last[i].as_ref() != Some(&bytes);
                self.last[i] = Some(bytes);
                self.stamps[i] = stamps[i].clone();
            }
        }
        changed
    }
}
