//! 设置编辑事务。以字段为单位合并，提交时不携带未编辑的串口参数、历史或密钥。
use crate::config::settings::Settings;
use serde_json::{json, Value};

#[derive(Clone)]
pub struct SettingsDraft {
    base: Value,
    pub current: Value,
}

fn document(s: &Settings) -> Value {
    let mut doc = json!(s);
    // 持久化时空地址被省略，编辑时仍需支持从非空改成空串。
    doc["command_index"]["base_url"] = json!(s.command_index.base_url);
    doc
}

fn changed(base: &Value, next: &Value) -> Option<Value> {
    if base == next {
        return None;
    }
    if let (Some(a), Some(b)) = (base.as_object(), next.as_object()) {
        let mut diff = serde_json::Map::new();
        for (k, v) in b {
            if let Some(value) = changed(a.get(k).unwrap_or(&Value::Null), v) {
                diff.insert(k.clone(), value);
            }
        }
        return (!diff.is_empty()).then_some(Value::Object(diff));
    }
    Some(next.clone())
}

fn merge(doc: &mut Value, patch: &Value) {
    if let (Some(dst), Some(src)) = (doc.as_object_mut(), patch.as_object()) {
        for (key, v) in src {
            merge(dst.entry(key.clone()).or_insert(Value::Null), v);
        }
    } else {
        *doc = patch.clone();
    }
}

impl SettingsDraft {
    pub fn new(settings: &Settings) -> Self {
        let base = document(settings);
        Self {
            current: base.clone(),
            base,
        }
    }

    pub fn patch(&self) -> Value {
        changed(&self.base, &self.current).unwrap_or_else(|| json!({}))
    }
    pub fn dirty(&self) -> bool {
        self.current != self.base
    }

    /// 外部设置变更只更新未编辑的字段。保存成功后仅保留提交快照之后的新编辑。
    pub fn rebase(&mut self, latest: &Settings, submitted: Option<&Value>) {
        let edits = changed(submitted.unwrap_or(&self.base), &self.current);
        *self = Self::new(latest);
        if let Some(patch) = edits {
            merge(&mut self.current, &patch);
        }
    }

    /// 主题编辑器独立保存后，设置窗中的旧主题草稿不能再覆盖这次保存。
    pub fn accept_theme(&mut self, settings: &Settings) {
        for key in ["theme", "custom_theme"] {
            let value = &json!(settings.presets)[key];
            self.base["presets"][key] = value.clone();
            self.current["presets"][key] = value.clone();
        }
    }

    /// 只预览可逆的显示项，日志缓存缩容、自动连接和后台服务必须等应用后生效。
    pub fn preview(&self) -> Value {
        let patch = self.patch();
        let mut out = json!({});
        for key in [
            "log_font_size",
            "log_line_height",
            "log_font_latin",
            "log_font_cjk",
            "log_dir_label",
            "text_encoding",
            "qc_font_size",
            "qc_input_height",
            "qc_row_gap",
            "qc_font_family",
        ] {
            if let Some(value) = patch["ui"].get(key) {
                out["ui"][key] = value.clone();
            }
        }
        for key in ["theme", "custom_theme"] {
            if let Some(value) = patch["presets"].get(key) {
                out["presets"][key] = value.clone();
            }
        }
        out
    }

    pub fn add_baud(&mut self, raw: &str) -> Result<(), String> {
        let value = raw
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("波特率须为正整数")?;
        let list = self.current["presets"]["baud_rates"]
            .as_array_mut()
            .unwrap();
        if !list.contains(&json!(value)) {
            list.push(json!(value));
            list.sort_by_key(|v| v.as_u64());
        }
        Ok(())
    }

    pub fn add_keyword(&mut self, raw: &str) -> Result<(), String> {
        let keyword = raw.trim();
        if keyword.is_empty() {
            return Err("关键词不能为空".into());
        }
        let items = self.current["error_keywords"].as_array_mut().unwrap();
        if !items.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s.to_lowercase() == keyword.to_lowercase())
        }) {
            items.push(json!(keyword));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_rebase_on_other_windows_without_rolling_back_new_edits() {
        let mut s = Settings::default_settings();
        s.command_index.base_url = "https://example.invalid".into();
        let mut edit = SettingsDraft::new(&s);
        edit.current["ui"]["log_font_size"] = json!(18);
        edit.current["command_index"]["base_url"] = json!("");
        let other = s
            .apply_patch(
                &json!({"ui":{"log_send":false},"last_port":"COM4","presets":{"theme":"preset-4"}}),
            )
            .unwrap();
        edit.rebase(&other, None);
        assert_eq!(
            edit.patch(),
            json!({"ui":{"log_font_size":18},"command_index":{"base_url":""}})
        );
        assert_eq!(edit.current["last_port"], "COM4");
        let snapshot = edit.current.clone();
        let saved = other.apply_patch(&edit.patch()).unwrap();
        edit.current["ui"]["log_font_size"] = json!(14);
        edit.rebase(&saved, Some(&snapshot));
        assert_eq!(edit.patch(), json!({"ui":{"log_font_size":14}}));
        assert_eq!(edit.current["presets"]["theme"], "preset-4");
    }

    #[test]
    fn preview_is_reversible_and_independent_of_theme_commits() {
        let s = Settings::default_settings();
        let mut edit = SettingsDraft::new(&s);
        edit.current["ui"]["ring_buffer_capacity"] = json!(1000);
        edit.current["ui"]["log_font_size"] = json!(17);
        edit.current["presets"]["theme"] = json!("preset-2");
        edit.accept_theme(
            &s.apply_patch(&json!({"presets":{"theme":"custom","custom_theme":{"rx":"#123456"}}}))
                .unwrap(),
        );
        assert_eq!(edit.preview(), json!({"ui":{"log_font_size":17}}));
        assert_eq!(
            edit.patch(),
            json!({"ui":{"log_font_size":17,"ring_buffer_capacity":1000}})
        );
    }

    #[test]
    fn lists_normalize_and_do_not_duplicate() {
        let mut edit = SettingsDraft::new(&Settings::default_settings());
        assert!(edit.add_baud("0").is_err());
        edit.add_baud(" 4800 ").unwrap();
        edit.add_baud("4800").unwrap();
        assert_eq!(
            edit.current["presets"]["baud_rates"],
            json!([4800, 9600, 115200, 921600])
        );
        edit.add_keyword(" Timeout ").unwrap();
        let n = edit.current["error_keywords"].as_array().unwrap().len();
        edit.add_keyword("TIMEOUT").unwrap();
        assert_eq!(edit.current["error_keywords"].as_array().unwrap().len(), n);
    }
}
