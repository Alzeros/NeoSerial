//! 编解码工具与发送框之间的字节契约。显示文本不一定能作为串口文本原样发送。
use crate::config::settings::CodecTextEncoding;
use crate::util::codec::text_to_gbk;
use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
    Engine as _,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    TextToHex,
    HexToText,
    Base64Encode,
    Base64Decode,
    EscapedToHex,
    HexToEscaped,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Text,
    Hex,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CodecConfig {
    pub operation: Operation,
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub format: Format,
    #[serde(default)]
    pub encoding: CodecTextEncoding,
}

impl CodecConfig {
    pub fn uses_encoding(&self) -> bool {
        use Operation::*;
        match self.operation {
            TextToHex | HexToText | EscapedToHex => true,
            HexToEscaped => false,
            Base64Encode | Base64Decode => self.format == Format::Text,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodecResult {
    pub value: String,
    pub format: &'static str,
    pub byte_length: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding: Option<CodecTextEncoding>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SendPayload {
    pub text: String,
    pub hex: bool,
}

impl CodecResult {
    pub fn send_payload(&self) -> SendPayload {
        let printable =
            self.value.bytes().all(|b| (32..=126).contains(&b)) && self.value.trim() == self.value;
        if self.format == "hex" {
            return SendPayload {
                text: self.value.clone(),
                hex: true,
            };
        }
        if self.format == "escaped"
            || !matches!(self.encoding, None | Some(CodecTextEncoding::Utf8))
            || !printable
        {
            return SendPayload {
                text: self
                    .bytes_hex
                    .clone()
                    .unwrap_or_else(|| hex(self.value.as_bytes())),
                hex: true,
            };
        }
        SendPayload {
            text: self.value.clone(),
            hex: false,
        }
    }
}

pub fn encoding_label(enc: CodecTextEncoding) -> &'static str {
    use CodecTextEncoding::*;
    match enc {
        Utf8 => "UTF-8",
        Gbk => "GBK",
        Utf16le => "UTF-16 LE",
        Utf16be => "UTF-16 BE",
    }
}

fn encode(text: &str, enc: CodecTextEncoding) -> Result<Vec<u8>, String> {
    use CodecTextEncoding::*;
    Ok(match enc {
        Utf8 => text.as_bytes().to_vec(),
        Gbk => text_to_gbk(text)?,
        Utf16le => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        Utf16be => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
    })
}

fn decode(bytes: &[u8], enc: CodecTextEncoding) -> Result<String, String> {
    use CodecTextEncoding::*;
    let error = || {
        format!(
            "数据不是有效的 {} 文本；请检查编码，二进制数据可转为转义文本查看。",
            encoding_label(enc)
        )
    };
    match enc {
        Utf8 => std::str::from_utf8(bytes)
            .map(String::from)
            .map_err(|_| error()),
        Utf16le | Utf16be => {
            if !bytes.len().is_multiple_of(2) {
                return Err(error());
            }
            let units = bytes.as_chunks::<2>().0.iter().map(|b| {
                if matches!(enc, Utf16le) {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            });
            char::decode_utf16(units)
                .map(|c| c.map_err(|_| error()))
                .collect()
        }
        Gbk => {
            // encoding_rs 的 GBK 解码器也接受 GB18030 四字节序列。这里限定为 GBK。
            let mut it = bytes.iter().copied();
            while let Some(b) = it.next() {
                if b <= 0x80 {
                    continue;
                }
                if b == 0xff || !matches!(it.next(), Some(0x40..=0x7e | 0x80..=0xfe)) {
                    return Err(error());
                }
            }
            encoding_rs::GBK
                .decode_without_bom_handling_and_without_replacement(bytes)
                .map(|s| s.into_owned())
                .ok_or_else(error)
        }
    }
}

fn parse_hex(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for group in input.split(|c: char| c.is_whitespace() || c == '\u{feff}') {
        if group.len() % 2 != 0 || !group.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(
                "Hex 需由完整的两位字节组成，可连续输入或用空白分隔，例如 41 42 FF。".into(),
            );
        }
        for i in (0..group.len()).step_by(2) {
            out.push(u8::from_str_radix(&group[i..i + 2], 16).unwrap());
        }
    }
    Ok(out)
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 3);
    for b in bytes {
        if !s.is_empty() {
            s.push(' ');
        }
        write!(s, "{b:02X}").unwrap();
    }
    s
}

fn unescape(input: &str, enc: CodecTextEncoding) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = input;
    while let Some(i) = rest.find('\\') {
        out.extend(encode(&rest[..i], enc)?);
        rest = &rest[i + 1..];
        let error = |reason: &str| {
            format!(
                "第 {} 个字符处的转义无效：{reason}",
                input[..input.len() - rest.len()].encode_utf16().count()
            )
        };
        let byte = match rest.as_bytes().first().copied() {
            Some(b'x') => {
                let hex = rest
                    .get(1..3)
                    .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or_else(|| error(r"\x 后需两位 Hex。"))?;
                out.push(u8::from_str_radix(hex, 16).unwrap());
                rest = &rest[3..];
                continue;
            }
            Some(b @ (b'\\' | b'"' | b'\'')) => b,
            Some(b'r') => 13,
            Some(b'n') => 10,
            Some(b't') => 9,
            Some(b'0') => 0,
            Some(b'b') => 8,
            Some(b'f') => 12,
            Some(b'v') => 11,
            _ => return Err(error(r"支持 \\、\r、\n、\t、\0、\b、\f、\v、引号及 \xHH。")),
        };
        out.push(byte);
        rest = &rest[1..];
    }
    out.extend(encode(rest, enc)?);
    Ok(out)
}

fn escaped(bytes: &[u8]) -> String {
    let mut s = String::new();
    for &b in bytes {
        match b {
            0 => s.push_str(r"\0"),
            8 => s.push_str(r"\b"),
            9 => s.push_str(r"\t"),
            10 => s.push_str(r"\n"),
            11 => s.push_str(r"\v"),
            12 => s.push_str(r"\f"),
            13 => s.push_str(r"\r"),
            92 => s.push_str(r"\\"),
            32..=126 => s.push(b as char),
            _ => write!(s, "\\x{b:02X}").unwrap(),
        }
    }
    s
}

pub fn convert(config: &CodecConfig) -> Result<CodecResult, String> {
    use Operation::*;
    let input = &config.input;
    let enc = config.encoding;
    let bytes = match config.operation {
        TextToHex => encode(input, enc)?,
        HexToText | HexToEscaped => parse_hex(input)?,
        EscapedToHex => unescape(input, enc)?,
        Base64Encode => {
            if config.format == Format::Hex {
                parse_hex(input)?
            } else {
                encode(input, enc)?
            }
        }
        Base64Decode => {
            let clean: String = input
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '\u{feff}')
                .collect();
            let engine = if clean.ends_with('=') {
                &STANDARD
            } else {
                &STANDARD_NO_PAD
            };
            engine
                .decode(clean)
                .map_err(|_| "Base64 格式无效，请检查字符和末尾的 = 补位。")?
        }
    };
    let (format, value) = match config.operation {
        Base64Encode => ("base64", STANDARD.encode(&bytes)),
        HexToEscaped => ("escaped", escaped(&bytes)),
        HexToText | Base64Decode
            if config.operation == HexToText || config.format == Format::Text =>
        {
            ("text", decode(&bytes, enc)?)
        }
        _ => ("hex", hex(&bytes)),
    };
    Ok(CodecResult {
        byte_length: if format == "base64" {
            value.len()
        } else {
            bytes.len()
        },
        bytes_hex: matches!(format, "escaped" | "text").then(|| hex(&bytes)),
        encoding: (format == "text").then_some(enc),
        value,
        format,
    })
}
