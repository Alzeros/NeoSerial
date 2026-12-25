//! 数据处理工具的持久化兼容、预览与发送框回填规则。
use super::{
    codec_tool::{self, CodecConfig, CodecResult, SendPayload},
    frame::{self, FrameConfig, FrameResult, SegmentKind},
    sms_pdu::{self, SmsConfig},
};
use crate::config::settings::UiSettings;
use crate::util::codec::hex_to_bytes;
use serde_json::{json, Value};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Frame,
    Codec,
    Sms,
}

impl Tool {
    pub const ALL: [Self; 3] = [Self::Frame, Self::Codec, Self::Sms];
    pub fn key(self) -> &'static str {
        match self {
            Self::Frame => "frame_builder",
            Self::Codec => "codec",
            Self::Sms => "sms",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Frame => "帧构造器",
            Self::Codec => "编解码",
            Self::Sms => "短信 PDU",
        }
    }
    pub fn visible(self, ui: &UiSettings) -> bool {
        !ui.hidden_data_tools.iter().any(|s| s == self.key())
    }

    pub fn apply_defaults(self, tool: &mut Value, ui: &UiSettings, force: bool) -> bool {
        if self == Self::Frame || (!force && tool["defaults_applied"] != false) {
            return false;
        }
        let cfg = &mut tool["config"];
        if !cfg.is_object() {
            return false;
        }
        match self {
            Self::Codec => cfg["encoding"] = json!(ui.codec_default_encoding),
            Self::Sms => {
                cfg["smsc"] = json!(ui.sms_default_smsc.trim());
                cfg["encoding"] = json!(ui.sms_default_encoding);
                cfg["validity_period"] = json!(ui.sms_default_validity_period);
            }
            Self::Frame => unreachable!(),
        }
        tool["defaults_applied"] = json!(true);
        true
    }
}

pub fn available(hidden: &[String], key: &str) -> bool {
    matches!(key, "content" | "none" | "text_to_hex" | "hex_to_text")
        || !hidden.iter().any(|v| v == key)
}

// 只修改需要迁移的字段，避免以强类型重新序列化而丢掉未来版本字段。
pub fn normalize_frame_config(cfg: &mut Value) {
    let Some(data) = cfg.get("data").filter(|d| d.is_object()) else {
        return;
    };
    let charset = data["charset"].as_str().unwrap_or("").to_owned();
    let custom = !charset.is_empty() && charset != "A-Za-z0-9";
    if !data["random_text"].is_object() {
        let mut random = frame::RandomTextSpec::default();
        if custom {
            random.upper = false;
            random.lower = false;
            random.digits = false;
            random.special = true;
            random.special_chars = charset;
        }
        cfg["data"]["random_text"] = json!(random);
    } else if custom {
        let r = &mut cfg["data"]["random_text"];
        if r["special"] == false && r["special_chars"] == "!@#$%^&*" {
            r["special"] = json!(true);
            r["special_chars"] = json!(charset);
        }
    }
    if custom {
        cfg["data"]["charset"] = json!("");
    }
    if cfg["data"]["length_basis"] != "whole_frame" {
        return;
    }
    let Ok(frame) = serde_json::from_value::<FrameConfig>(cfg.clone()) else {
        return;
    };
    let Ok(header) = hex_to_bytes(&frame.header_hex) else {
        return;
    };
    let fixed = header.len()
        + frame::length_field_size(frame.length.size)
        + frame::checksum_byte_len(frame.checksum.algo);
    if let Some(n) = frame.data.length.checked_sub(fixed) {
        cfg["data"]["length"] = json!(n);
        cfg["data"]["length_basis"] = json!("data_field");
    }
}

static SEED: LazyLock<Value> = LazyLock::new(|| {
    let tools: Value = serde_json::from_str(include_str!("../ui_logic/preset_tools.json")).unwrap();
    tools[0]["templates"][0].clone()
});

pub fn normalize_frame_tool(tool: &mut Value) {
    normalize_frame_config(&mut tool["config"]);
    if tool["templates"].is_null() {
        tool["templates"] = json!([]);
    }
    let seed = tool["template_seed_version"].as_u64().unwrap_or(0) < 1;
    if let Some(items) = tool["templates"].as_array_mut() {
        for t in items.iter_mut() {
            if let Some(cfg) = t.get_mut("config") {
                normalize_frame_config(cfg);
            }
        }
        if seed {
            if !items.iter().any(|t| t["name"] == SEED["name"]) {
                items.push(SEED.clone());
            }
            tool["template_seed_version"] = json!(1);
        }
    }
}

pub fn save_template(tool: &mut Value, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("请输入模板名称".into());
    }
    let snapshot = json!({"name":name,"config":tool["config"]});
    let items = tool["templates"].as_array_mut().ok_or("模板列表格式错误")?;
    if let Some(old) = items.iter_mut().find(|t| t["name"] == name) {
        old["config"] = snapshot["config"].clone();
    } else {
        items.push(snapshot);
    }
    Ok(())
}

pub fn load_template(tool: &mut Value, i: usize) -> Result<(), String> {
    let mut config = tool["templates"][i]["config"].clone();
    normalize_frame_config(&mut config);
    serde_json::from_value::<FrameConfig>(config.clone()).map_err(|e| format!("模板无效：{e}"))?;
    tool["config"] = config;
    Ok(())
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Sections {
    pub header: bool,
    pub length: bool,
    pub checksum: bool,
}
impl Sections {
    pub fn from_config(cfg: &Value) -> Self {
        Self {
            header: cfg["header_hex"].as_str().is_some_and(|s| !s.is_empty()),
            length: cfg["length"]["size"] != "none",
            checksum: cfg["checksum"]["algo"] != "none",
        }
    }
}

impl FrameResult {
    pub fn data_text(&self, limit: usize) -> (String, usize) {
        let Some(seg) = self.breakdown.iter().find(|s| s.kind == SegmentKind::Data) else {
            return (String::new(), 0);
        };
        let text = self
            .hex
            .split_ascii_whitespace()
            .skip(seg.offset)
            .take(limit.min(seg.len))
            .filter_map(|s| u8::from_str_radix(s, 16).ok())
            .map(|b| {
                if (32..=126).contains(&b) {
                    b as char
                } else {
                    '·'
                }
            })
            .collect();
        (text, seg.len)
    }

    pub fn send_payload(&self) -> SendPayload {
        let printable = hex_to_bytes(&self.hex)
            .ok()
            .filter(|buf| !buf.is_empty() && buf.iter().all(|b| (32..=126).contains(b)));
        match printable {
            Some(b) => SendPayload {
                text: String::from_utf8(b).unwrap(),
                hex: false,
            },
            None => SendPayload {
                text: self.hex.clone(),
                hex: true,
            },
        }
    }
}

#[derive(Debug)]
pub enum ResultData {
    Frame(FrameResult),
    Codec(CodecResult),
    Parsed(sms_pdu::Batch),
    Generated(sms_pdu::Generated),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessError {
    pub field: Option<String>,
    pub message: String,
}

impl ProcessError {
    pub fn plain(message: impl Into<String>) -> Self {
        Self {
            field: None,
            message: message.into(),
        }
    }
}

pub fn process_detailed(kind: Tool, config: Value) -> Result<ResultData, ProcessError> {
    let invalid =
        |err: serde_json::Error| ProcessError::plain(format!("{}配置无效：{err}", kind.title()));
    match kind {
        Tool::Frame => {
            let frame: FrameConfig = serde_json::from_value(config).map_err(invalid)?;
            crate::services::data_processing::build_frame(&frame)
                .map(ResultData::Frame)
                .map_err(|e| ProcessError {
                    field: e.field.map(|f| {
                        match f {
                            frame::BuildField::Header => "header",
                            frame::BuildField::Length => "length",
                            frame::BuildField::Data => "data",
                            frame::BuildField::Custom => "custom",
                            frame::BuildField::Charset => "charset",
                        }
                        .to_string()
                    }),
                    message: e.message,
                })
        }
        Tool::Codec => {
            let config: CodecConfig = serde_json::from_value(config).map_err(invalid)?;
            codec_tool::convert(&config)
                .map(ResultData::Codec)
                .map_err(ProcessError::plain)
        }
        // 解析只依赖原始行，不让另一模式中尚未填完的号码或有效期阻塞解析。
        Tool::Sms if config["mode"] == "parse" || config.get("mode").is_none() => {
            Ok(ResultData::Parsed(sms_pdu::parse_batch(
                config["pdu_input"].as_str().unwrap_or_default(),
            )))
        }
        Tool::Sms => {
            let config: SmsConfig = serde_json::from_value(config).map_err(invalid)?;
            sms_pdu::generate(&config)
                .map(ResultData::Generated)
                .map_err(ProcessError::plain)
        }
    }
}

pub fn process(kind: Tool, config: Value) -> Result<ResultData, String> {
    process_detailed(kind, config).map_err(|e| e.message)
}

/// 预览与复制共用的 Hex 展示格式化：紧凑模式去掉字节间空格，便于直接粘贴到 AT 指令。
pub fn format_hex_display(hex: &str, compact: bool) -> String {
    if compact {
        hex.chars().filter(|&c| c != ' ').collect()
    } else {
        hex.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::format_hex_display;

    #[test]
    fn format_hex_display_strips_spaces_only_when_compact() {
        assert_eq!(format_hex_display("AA 55 13 15", false), "AA 55 13 15");
        assert_eq!(format_hex_display("AA 55 13 15", true), "AA551315");
        assert_eq!(format_hex_display("", true), "");
    }
}
