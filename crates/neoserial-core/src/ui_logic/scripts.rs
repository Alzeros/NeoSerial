//! 快捷指令与 sequence.json 的兼容层。数据处理和未来版本的模块按原值保留。
use crate::dataproc::ui_model::{normalize_frame_tool, Tool};
use crate::services::sequence::SequenceCommand;
use crate::util::codec::hex_to_bytes;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Row {
    #[serde(default = "yes")]
    pub enabled: bool,
    pub command: String,
    #[serde(default)]
    pub hex: bool,
    #[serde(default = "yes")]
    pub enter: bool,
    #[serde(default)]
    pub delay_ms: u32,
    #[serde(default)]
    pub note: String,
    #[serde(flatten)]
    extra: Map<String, Value>,
}
fn yes() -> bool {
    true
}
impl Default for Row {
    fn default() -> Self {
        Self {
            enabled: true,
            command: String::new(),
            hex: false,
            enter: true,
            delay_ms: 0,
            note: String::new(),
            extra: Map::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Page {
    pub name: String,
    pub commands: Vec<Row>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl Page {
    pub fn new(n: usize) -> Self {
        Self {
            name: format!("Page{n}"),
            commands: vec![Row::default(); 10],
            extra: Map::new(),
        }
    }
    pub fn move_row(&mut self, from: usize, to: usize) {
        if from != to && from < self.commands.len() && to < self.commands.len() {
            let row = self.commands.remove(from);
            self.commands.insert(to, row);
        }
    }
    /// 保留行号。空白默认行不隐式发送 CRLF，非法 HEX 必须在第一条发出前报错。
    pub fn runnable(&self) -> Result<Vec<SequenceCommand>, String> {
        let mut list = Vec::with_capacity(self.commands.len());
        for (i, row) in self.commands.iter().enumerate() {
            let enabled = row.enabled && !row.command.trim().is_empty();
            if enabled && row.hex {
                hex_to_bytes(&row.command).map_err(|e| format!("第 {} 行 HEX 无效：{e}", i + 1))?;
            }
            list.push(SequenceCommand {
                enabled,
                command: row.command.clone(),
                hex: row.hex,
                enter: row.enter,
                delay_ms: row.delay_ms,
            });
        }
        if !list.iter().any(|r| r.enabled) {
            return Err("请勾选至少一条非空指令".into());
        }
        Ok(list)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScriptBook {
    pub pages: Vec<Page>,
    metadata: Map<String, Value>,
    other: Vec<Value>,
}

impl Default for ScriptBook {
    fn default() -> Self {
        let tools: Value =
            serde_json::from_str(include_str!("preset_tools.json")).expect("内置工具预置");
        Self {
            pages: vec![Page::new(0)],
            metadata: json!({"id":"quick_commands","name":"快捷指令","type":"quick_commands"})
                .as_object()
                .unwrap()
                .clone(),
            other: vec![
                json!({"id":"data_processing","name":"数据处理","type":"data_processing","tools":tools}),
            ],
        }
    }
}

impl ScriptBook {
    /// 默认模块和导入合并都保证三个已知工具存在，未知模块与字段继续原样保存。
    pub fn tool(&self, kind: Tool) -> &Value {
        self.other[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["kind"] == kind.key())
            .unwrap()
    }

    pub fn tool_mut(&mut self, kind: Tool) -> &mut Value {
        self.other[0]["tools"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|t| t["kind"] == kind.key())
            .unwrap()
    }

    /// 手动加载时，不能把空白页或仅含数据处理工具的文件当成导入成功。
    /// 启动加载仍允许空草稿，工具配置也仍可单独恢复。
    pub fn import_commands(raw: Vec<Value>, fallback: &Self) -> Result<Self, String> {
        if raw.first().is_some_and(|m| m.get("type").is_some())
            && !raw.iter().any(|m| m["type"] == "quick_commands")
        {
            return Err("文件不包含快捷指令，已保留当前内容".into());
        }
        let book = Self::import(raw, fallback)?;
        if book.command_count() == 0 {
            return Err("文件中没有非空快捷指令，已保留当前内容".into());
        }
        Ok(book)
    }

    pub fn command_count(&self) -> usize {
        self.pages
            .iter()
            .flat_map(|page| &page.commands)
            .filter(|row| !row.command.trim().is_empty())
            .count()
    }

    pub fn import(raw: Vec<Value>, fallback: &Self) -> Result<Self, String> {
        if raw.is_empty() {
            return Err("序列文件为空".into());
        }
        let mut book = fallback.clone();
        let pages = if raw[0].get("type").is_none() {
            Value::Array(raw)
        } else {
            let mut parsed = None;
            let mut data_loaded = false;
            for mut module in raw {
                let kind = module
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or("模块缺少类型")?
                    .to_string();
                if kind == "quick_commands" && parsed.is_none() {
                    let mut metadata = module.as_object().unwrap().clone();
                    parsed = Some(metadata.remove("pages").ok_or("快捷指令缺少页签")?);
                    book.metadata = metadata;
                } else {
                    let existing = book.other.iter().position(|m| {
                        m["type"] == kind && (kind == "data_processing" || m["id"] == module["id"])
                    });
                    if let Some(i) = existing {
                        if kind == "data_processing" {
                            data_loaded = true;
                            if module.get("tools").is_none_or(Value::is_null) {
                                module["tools"] = json!([]);
                            }
                            let tools = module["tools"]
                                .as_array_mut()
                                .ok_or("数据处理模块缺少工具列表")?;
                            if let Some(old) = book.other[i]["tools"].as_array() {
                                for tool in old {
                                    if !tools.iter().any(|t| t["kind"] == tool["kind"]) {
                                        if tool["kind"] == Tool::Frame.key() {
                                            tools.insert(0, tool.clone());
                                        } else {
                                            tools.push(tool.clone());
                                        }
                                    }
                                }
                            }
                        }
                        book.other[i] = module;
                    } else {
                        book.other.push(module);
                    }
                }
            }
            match parsed {
                Some(pages) => pages,
                None if data_loaded => json!(book.pages),
                None => return Err("文件中没有快捷指令或数据处理模块".into()),
            }
        };
        book.pages = serde_json::from_value(pages).map_err(|e| format!("快捷指令格式错误：{e}"))?;
        if book.pages.is_empty() {
            return Err("文件中没有页签".into());
        }
        for p in &mut book.pages {
            if p.commands.is_empty() {
                p.commands.push(Row::default());
            }
        }
        for kind in Tool::ALL {
            if !book.tool(kind)["config"].is_object() {
                return Err(format!("{}配置格式错误", kind.title()));
            }
        }
        let frame = book.tool_mut(Tool::Frame);
        if ["data", "length", "checksum"]
            .iter()
            .any(|k| !frame["config"][*k].is_object())
        {
            return Err("帧构造器缺少数据、长度或校验配置".into());
        }
        normalize_frame_tool(frame);
        Ok(book)
    }
    pub fn modules(&self) -> Vec<Value> {
        let mut main = self.metadata.clone();
        main.insert("pages".into(), json!(self.pages));
        std::iter::once(Value::Object(main))
            .chain(self.other.iter().cloned())
            .collect()
    }

    /// QSettings 旧工具按页均分数字段。补齐短页，用扩展字段保存原行数、延时和备注。
    pub fn ini(&self) -> String {
        use std::fmt::Write;
        fn quoted(s: &str) -> String {
            let mut out = String::from("\"");
            for ch in s.chars() {
                match ch {
                    '\\' => out.push_str("\\\\"),
                    '"' => out.push_str("\\\""),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        let mut out = String::from("[TabName]\n");
        for (i, p) in self.pages.iter().enumerate() {
            writeln!(out, "{i}={}", quoted(&p.name)).unwrap();
        }
        out.push_str("\n[NeoSerial]\nversion=1\n");
        let width = self
            .pages
            .iter()
            .map(|p| p.commands.len())
            .max()
            .unwrap_or(1);
        for (i, p) in self.pages.iter().enumerate() {
            writeln!(out, "rows{i}={}", p.commands.len()).unwrap();
        }
        for (i, p) in self.pages.iter().enumerate() {
            for j in 0..width {
                let pad = Row {
                    enabled: false,
                    ..Row::default()
                };
                let row = p.commands.get(j).unwrap_or(&pad);
                writeln!(
                    out,
                    "\n[{}]\ncmd={}\nselect={}\nhex={}\nenter={}\ndelay_ms={}\nnote={}",
                    i * width + j + 1,
                    quoted(&row.command),
                    row.enabled,
                    row.hex,
                    row.enter,
                    row.delay_ms,
                    quoted(&row.note)
                )
                .unwrap();
            }
        }
        out
    }
}
