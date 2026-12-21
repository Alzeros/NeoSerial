//! 与旧版 sms.ts 对齐。PDU 始终带 SMSC 长度字节，CMGS 长度只包含 TPDU。
use crate::config::settings::SmsDefaultEncoding;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write,
    sync::LazyLock,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Parse,
    Generate,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct SmsConfig {
    pub mode: Mode,
    pub pdu_input: String,
    pub recipient: String,
    pub smsc: String,
    pub text: String,
    pub encoding: SmsDefaultEncoding,
    pub reference: i64,
    pub validity_period: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Encoding {
    #[serde(rename = "gsm7")]
    Gsm7,
    #[serde(rename = "ucs2")]
    Ucs2,
    #[serde(rename = "8bit")]
    Binary,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Gsm7 => "GSM 7-bit",
            Self::Ucs2 => "UCS-2",
            Self::Binary => "8-bit 二进制",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Concat {
    pub reference: u16,
    pub bits: u8,
    pub total: u8,
    pub sequence: u8,
}

#[derive(Clone, Debug, Serialize, Hash, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    pub id: u8,
    pub data_hex: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub pdu: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub peer: String,
    pub smsc: String,
    pub timestamp: Option<String>,
    pub encoding: Encoding,
    pub text: Option<String>,
    pub data_hex: String,
    pub first_octet: u8,
    pub pid: u8,
    pub dcs: u8,
    pub udl: usize,
    pub tpdu_length: usize,
    pub message_reference: Option<u8>,
    pub validity: Option<String>,
    pub udh: Vec<Header>,
    pub concat: Option<Concat>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    pub pdu: String,
    pub tpdu_length: usize,
    pub text: String,
    pub sequence: usize,
    pub total: usize,
}

#[derive(Debug, Serialize)]
pub struct Generated {
    pub encoding: Encoding,
    pub parts: Vec<Part>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Assembly {
    pub peer: String,
    pub reference: u16,
    pub total: u8,
    pub received: usize,
    pub encoding: Encoding,
    pub complete: bool,
    pub text: Option<String>,
    pub data_hex: Option<String>,
    pub missing: Vec<u8>,
    pub conflicts: Vec<u8>,
}

#[derive(Debug, Serialize, Default)]
pub struct Batch {
    pub messages: Vec<Message>,
    pub errors: Vec<String>,
    pub groups: Vec<Assembly>,
}

fn hex(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        write!(s, "{b:02X}").unwrap();
    }
    s
}

const GSM:&str="@£$¥èéùìòÇ\nØø\rÅåΔ_ΦΓΛΩΠΨΣΘΞ\u{1b}ÆæßÉ !\"#¤%&'()*+,-./0123456789:;<=>?¡ABCDEFGHIJKLMNOPQRSTUVWXYZÄÖÑÜ§¿abcdefghijklmnopqrstuvwxyzäöñüà";
const EXT: [(u8, char); 10] = [
    (10, '\x0c'),
    (20, '^'),
    (40, '{'),
    (41, '}'),
    (47, '\\'),
    (60, '['),
    (61, '~'),
    (62, ']'),
    (64, '|'),
    (101, '€'),
];
static ALPHABET: LazyLock<Vec<char>> = LazyLock::new(|| GSM.chars().collect());
static CODES: LazyLock<HashMap<char, Vec<u8>>> = LazyLock::new(|| {
    let mut codes: HashMap<_, _> = GSM
        .chars()
        .enumerate()
        .filter(|(n, _)| *n != 27)
        .map(|(n, c)| (c, vec![n as u8]))
        .collect();
    for (n, c) in EXT {
        codes.insert(c, vec![27, n]);
    }
    codes
});

fn pack(codes: &[u8], header: &[u8]) -> Vec<u8> {
    let offset = (header.len() * 8).div_ceil(7) * 7;
    let mut out = vec![0; (offset + codes.len() * 7).div_ceil(8)];
    out[..header.len()].copy_from_slice(header);
    for (i, &code) in codes.iter().enumerate() {
        let bit = offset + i * 7;
        out[bit / 8] |= code << (bit % 8);
        if bit % 8 > 1 {
            out[bit / 8 + 1] |= code >> (8 - bit % 8);
        }
    }
    out
}

fn unpack(bytes: &[u8], count: usize, offset: usize) -> Result<String, String> {
    if offset + count * 7 > bytes.len() * 8 {
        return Err("GSM 7-bit 数据长度不足。".into());
    }
    let mut text = String::new();
    let mut escaped = false;
    for i in 0..count {
        let bit = offset + i * 7;
        let word =
            u16::from_le_bytes([bytes[bit / 8], bytes.get(bit / 8 + 1).copied().unwrap_or(0)]);
        let code = ((word >> (bit % 8)) & 127) as u8;
        if escaped {
            let c = EXT
                .iter()
                .find(|(n, _)| *n == code)
                .ok_or("包含暂不支持的 GSM 7-bit 扩展字符。")?
                .1;
            text.push(c);
            escaped = false;
        } else if code == 27 {
            escaped = true;
        } else {
            text.push(ALPHABET[code as usize]);
        }
    }
    if escaped {
        return Err("GSM 7-bit 扩展字符被截断。".into());
    }
    Ok(text)
}

fn address(value: &str, label: &str) -> Result<(u8, Vec<u8>), String> {
    let s = value.trim();
    let digits = s.strip_prefix('+').unwrap_or(s).as_bytes();
    if !(1..=20).contains(&digits.len()) || !digits.iter().all(u8::is_ascii_digit) {
        return Err(format!("{label}需为 1–20 位数字，可用 + 表示国际号码。"));
    }
    let mut bytes = vec![if s.starts_with('+') { 0x91 } else { 0x81 }];
    for pair in digits.chunks(2) {
        let high = pair.get(1).map_or(15, |d| d - b'0');
        bytes.push((high << 4) | (pair[0] - b'0'));
    }
    Ok((digits.len() as u8, bytes))
}

fn read_address(bytes: &[u8], toa: u8, digits: Option<usize>) -> Result<String, String> {
    if toa & 128 == 0 {
        return Err("地址类型字段无效。".into());
    }
    if toa & 0x70 == 0x50 {
        return unpack(
            bytes,
            digits.ok_or("短信中心地址不支持字母格式。")? * 4 / 7,
            0,
        );
    }
    let digits_vec: Vec<_> = bytes.iter().flat_map(|b| [b & 15, b >> 4]).collect();
    let n =
        digits.unwrap_or_else(|| digits_vec.len() - usize::from(digits_vec.last() == Some(&15)));
    if !(1..=20).contains(&n)
        || n > digits_vec.len()
        || digits_vec[..n].contains(&15)
        || (n % 2 == 1 && digits_vec.get(n) != Some(&15))
    {
        return Err("号码的半字节编码或长度无效。".into());
    }
    let mut s = if toa & 0x70 == 0x10 {
        "+".to_owned()
    } else {
        String::new()
    };
    s.extend(
        digits_vec[..n]
            .iter()
            .map(|&d| b"0123456789*#abc"[d as usize] as char),
    );
    Ok(s)
}

pub fn generate(cfg: &SmsConfig) -> Result<Generated, String> {
    let (digits, peer) = address(&cfg.recipient, "接收号码")?;
    let smsc = if cfg.smsc.trim().is_empty() {
        vec![]
    } else {
        address(&cfg.smsc, "短信中心号码")?.1
    };
    let reference = u8::try_from(cfg.reference).map_err(|_| "长短信参考号需为 0–255 的整数。")?;
    let validity = cfg
        .validity_period
        .map(u8::try_from)
        .transpose()
        .map_err(|_| "相对有效期需为 0–255 的整数，或选择不指定。")?;
    let gsm = cfg.text.chars().all(|c| CODES.contains_key(&c));
    let encoding = match cfg.encoding {
        SmsDefaultEncoding::Gsm7 if !gsm => {
            return Err("正文包含 GSM 7-bit 无法表示的字符，请使用自动或 UCS-2。".into())
        }
        SmsDefaultEncoding::Ucs2 => Encoding::Ucs2,
        _ if gsm => Encoding::Gsm7,
        _ => Encoding::Ucs2,
    };
    if encoding == Encoding::Ucs2 && cfg.text.chars().any(|c| c.len_utf16() > 1) {
        return Err("UCS-2 不支持 emoji 等增补字符或不完整的 Unicode 字符，请修改正文。".into());
    }
    let is_gsm = encoding == Encoding::Gsm7;
    let units = |c: char| if is_gsm { CODES[&c].len() } else { 1 };
    let total_units: usize = cfg.text.chars().map(units).sum();
    let (single, multi) = if is_gsm { (160, 153) } else { (70, 67) };
    let limit = if total_units <= single { single } else { multi };
    // 按字符分段，GSM 扩展字符的 ESC 与后继 septet 必须在同一段。
    let mut chunks = Vec::new();
    let (mut start, mut size) = (0, 0);
    for (i, ch) in cfg.text.char_indices() {
        let width = units(ch);
        if size + width > limit {
            chunks.push(&cfg.text[start..i]);
            if chunks.len() >= 255 {
                return Err("长短信最多支持 255 段，请缩短正文。".into());
            }
            start = i;
            size = 0;
        }
        size += width;
    }
    chunks.push(&cfg.text[start..]);
    let total = chunks.len();
    let mut parts = Vec::with_capacity(total);
    for (i, text) in chunks.into_iter().enumerate() {
        let sequence = i + 1;
        let header = if total > 1 {
            vec![5, 0, 3, reference, total as u8, sequence as u8]
        } else {
            vec![]
        };
        let (data, udl) = if is_gsm {
            let codes: Vec<u8> = text
                .chars()
                .flat_map(|c| CODES[&c].iter().copied())
                .collect();
            (
                pack(&codes, &header),
                codes.len() + (header.len() * 8).div_ceil(7),
            )
        } else {
            let mut bytes = header;
            bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
            let n = bytes.len();
            (bytes, n)
        };
        let first =
            1 | if total > 1 { 0x40 } else { 0 } | if validity.is_some() { 0x10 } else { 0 };
        let mut bytes = vec![smsc.len() as u8];
        bytes.extend_from_slice(&smsc);
        let tpdu_start = bytes.len();
        bytes.extend([first, 0, digits]);
        bytes.extend_from_slice(&peer);
        bytes.extend([0, if is_gsm { 0 } else { 8 }]);
        bytes.extend(validity);
        bytes.push(udl as u8);
        bytes.extend(data);
        parts.push(Part {
            pdu: hex(&bytes),
            tpdu_length: bytes.len() - tpdu_start,
            text: text.to_string(),
            sequence,
            total,
        });
    }
    Ok(Generated { encoding, parts })
}

fn timestamp(bytes: &[u8]) -> Result<String, String> {
    let bcd = |b: u8| {
        if b & 15 > 9 || b >> 4 > 9 {
            Err("时间字段不是有效的 BCD。")
        } else {
            Ok(((b & 15) * 10 + (b >> 4)) as u32)
        }
    };
    let (year, month, day) = (bcd(bytes[0])?, bcd(bytes[1])?, bcd(bytes[2])?);
    let (hour, minute, second) = (bcd(bytes[3])?, bcd(bytes[4])?, bcd(bytes[5])?);
    let zone = bcd(bytes[6] & 0xf7)? * 15;
    if chrono::NaiveDate::from_ymd_opt(2000 + year as i32, month, day).is_none()
        || hour > 23
        || minute > 59
        || second > 59
        || zone > 840
    {
        return Err("短信时间或时区超出有效范围。".into());
    }
    let sign = if bytes[6] & 8 != 0 { '-' } else { '+' };
    Ok(format!(
        "{year:02}/{month:02}/{day:02} {hour:02}:{minute:02}:{second:02} UTC{sign}{:02}:{:02}",
        zone / 60,
        zone % 60
    ))
}

fn dcs_encoding(dcs: u8) -> Result<Encoding, String> {
    use Encoding::*;
    if dcs < 128 {
        if dcs & 32 != 0 {
            return Err("暂不支持压缩短信（DCS）。".into());
        }
        return match (dcs >> 2) & 3 {
            0 => Ok(Gsm7),
            1 => Ok(Binary),
            2 => Ok(Ucs2),
            _ => Err("DCS 使用保留的编码值。".into()),
        };
    }
    match dcs >> 4 {
        12 | 13 if dcs & 4 == 0 => Ok(Gsm7),
        14 if dcs & 4 == 0 => Ok(Ucs2),
        15 if dcs & 8 == 0 => Ok(if dcs & 4 == 0 { Gsm7 } else { Binary }),
        _ => Err(format!("暂不支持 DCS 0x{dcs:02X} 的编码。")),
    }
}

pub fn relative_validity(vp: u8) -> String {
    let vp = u32::from(vp);
    match vp {
        0..=143 => format!("{} 分钟", (vp + 1) * 5),
        144..=167 => format!("{} 分钟", 720 + (vp - 143) * 30),
        168..=196 => format!("{} 天", vp - 166),
        _ => format!("{} 周", vp - 192),
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize, label: &str) -> Result<&'a [u8], String> {
        let b = self
            .bytes
            .get(self.pos..self.pos + n)
            .ok_or_else(|| format!("{label} 数据被截断（字节 {}）。", self.pos + 1))?;
        self.pos += n;
        Ok(b)
    }
    fn byte(&mut self, label: &str) -> Result<u8, String> {
        Ok(self.take(1, label)?[0])
    }
}

fn headers(
    user: &[u8],
    encoding: Encoding,
) -> Result<(usize, Vec<Header>, Option<Concat>), String> {
    let len = *user.first().ok_or("UDHI 已设置，但没有 UDH。")? as usize + 1;
    let mut bytes = user.get(1..len).ok_or("UDH 长度超过用户数据长度。")?;
    let mut udh = vec![];
    let mut concat = None;
    while !bytes.is_empty() {
        let [id, n, rest @ ..] = bytes else {
            return Err("UDH 信息元素被截断。".into());
        };
        let id = *id;
        let (data, tail) = rest
            .split_at_checked(*n as usize)
            .ok_or("UDH 信息元素长度无效。")?;
        bytes = tail;
        udh.push(Header {
            id,
            data_hex: hex(data),
        });
        if id == 0 || id == 8 {
            if concat.is_some() || data.len() != if id == 0 { 3 } else { 4 } {
                return Err("长短信分段信息重复或长度无效。".into());
            }
            let total = data[data.len() - 2];
            let sequence = data[data.len() - 1];
            if sequence == 0 || sequence > total {
                return Err("长短信分段序号或总数无效。".into());
            }
            let reference = if id == 0 {
                data[0] as u16
            } else {
                u16::from_be_bytes([data[0], data[1]])
            };
            concat = Some(Concat {
                reference,
                bits: if id == 0 { 8 } else { 16 },
                total,
                sequence,
            });
        }
        if encoding == Encoding::Gsm7 && matches!(id, 0x24 | 0x25) {
            return Err("暂不支持国家语言切换表，未将其按默认 GSM7 误解码。".into());
        }
    }
    Ok((len, udh, concat))
}

pub fn parse(input: &str) -> Result<Message, String> {
    let bytes = crate::util::codec::hex_to_bytes(&input.replace('\u{feff}', ""))
        .ok()
        .filter(|b| !b.is_empty())
        .ok_or("PDU 必须是完整的 Hex 字节，不能含奇数位或非 Hex 字符。")?;
    let mut r = Reader {
        bytes: &bytes,
        pos: 0,
    };
    let n = r.byte("SMSC 长度")? as usize;
    if n > 12 {
        return Err("SMSC 长度无效；请输入包含 SMSC 长度字段的完整 PDU。".into());
    }
    let sc = r.take(n, "SMSC")?;
    let smsc = if n == 0 {
        String::new()
    } else {
        read_address(&sc[1..], sc[0], None)?
    };
    let tpdu_length = bytes.len() - r.pos;
    let first_octet = r.byte("TPDU 首字节")?;
    let (kind, message_reference) = match first_octet & 3 {
        0 => ("SMS-DELIVER", None),
        1 => ("SMS-SUBMIT", Some(r.byte("TP-MR")?)),
        _ => return Err("首版仅支持 SMS-DELIVER 和 SMS-SUBMIT，暂不支持状态报告等类型。".into()),
    };
    let digits = r.byte("号码长度")? as usize;
    if !(1..=20).contains(&digits) {
        return Err("号码长度应为 1–20 个半字节。".into());
    }
    let toa = r.byte("号码类型")?;
    let peer = read_address(r.take(digits.div_ceil(2), "号码")?, toa, Some(digits))?;
    let pid = r.byte("PID")?;
    let dcs = r.byte("DCS")?;
    let encoding = dcs_encoding(dcs)?;
    let (time, validity) = if message_reference.is_none() {
        (Some(timestamp(r.take(7, "短信时间")?)?), None)
    } else {
        (
            None,
            match (first_octet >> 3) & 3 {
                1 => Some(format!("增强格式 {}", hex(r.take(7, "增强有效期")?))),
                2 => Some(relative_validity(r.byte("相对有效期")?)),
                3 => Some(timestamp(r.take(7, "绝对有效期")?)?),
                _ => None,
            },
        )
    };
    let udl = r.byte("UDL")? as usize;
    let len = if encoding == Encoding::Gsm7 {
        (udl * 7).div_ceil(8)
    } else {
        udl
    };
    if len > 140 {
        return Err("短信用户数据超过 140 字节。".into());
    }
    let user = r.take(len, "短信正文")?;
    if r.pos != bytes.len() {
        return Err("PDU 尾部存在多余字节，与 UDL 长度不符。".into());
    }
    let (skip, udh, concat) = if first_octet & 64 != 0 {
        headers(user, encoding)?
    } else {
        (0, vec![], None)
    };
    let data = &user[skip..];
    let text = match encoding {
        Encoding::Gsm7 => {
            let septets = (skip * 8).div_ceil(7);
            let count = udl.checked_sub(septets).ok_or("GSM 7-bit 数据长度不足。")?;
            Some(unpack(user, count, septets * 7)?)
        }
        Encoding::Ucs2 => {
            if data.len() % 2 != 0 {
                return Err("UCS-2 正文需要偶数字节。".into());
            }
            let mut text = String::new();
            for b in data.as_chunks::<2>().0 {
                text.push(
                    char::from_u32(u16::from_be_bytes([b[0], b[1]]) as u32)
                        .ok_or("正文包含 UCS-2 不支持的代理项，无法按 UCS-2 解码。")?,
                );
            }
            Some(text)
        }
        Encoding::Binary => None,
    };
    Ok(Message {
        pdu: hex(&bytes),
        kind,
        peer,
        smsc,
        timestamp: time,
        encoding,
        text,
        data_hex: hex(data),
        first_octet,
        pid,
        dcs,
        udl,
        tpdu_length,
        message_reference,
        validity,
        udh,
        concat,
    })
}

pub fn assemble(messages: &[Message]) -> Vec<Assembly> {
    // 同一个参考号可以被不同设备、不同端口寻址的短信同时使用，非拼接 UDH 也是身份的一部分。
    let mut index = HashMap::new();
    let mut groups: Vec<Vec<(&Message, &Concat)>> = vec![];
    for m in messages {
        let Some(c) = &m.concat else { continue };
        let other: Vec<_> = m.udh.iter().filter(|h| !matches!(h.id, 0 | 8)).collect();
        let key = (
            m.kind,
            &m.peer,
            &m.smsc,
            m.pid,
            m.dcs,
            c.bits,
            c.reference,
            c.total,
            other,
        );
        let i = *index.entry(key).or_insert_with(|| {
            groups.push(vec![]);
            groups.len() - 1
        });
        groups[i].push((m, c));
    }
    groups
        .into_iter()
        .map(|group| {
            let (first, c) = group[0];
            let mut parts = BTreeMap::new();
            let mut conflicts = BTreeSet::new();
            for (m, c) in group {
                if let Some(prev) = parts.insert(c.sequence, m) {
                    if prev.text != m.text || prev.data_hex != m.data_hex {
                        conflicts.insert(c.sequence);
                    }
                }
            }
            let missing: Vec<_> = (1..=c.total).filter(|n| !parts.contains_key(n)).collect();
            let complete = missing.is_empty() && conflicts.is_empty();
            let binary = first.encoding == Encoding::Binary;
            Assembly {
                peer: first.peer.clone(),
                reference: c.reference,
                total: c.total,
                received: parts.len(),
                encoding: first.encoding,
                complete,
                missing,
                conflicts: conflicts.into_iter().collect(),
                text: (complete && !binary)
                    .then(|| parts.values().filter_map(|m| m.text.as_deref()).collect()),
                data_hex: (complete && binary)
                    .then(|| parts.values().map(|m| m.data_hex.as_str()).collect()),
            }
        })
        .collect()
}

pub fn parse_batch(input: &str) -> Batch {
    static HEAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^(?:\+CM(?:GR|GL):\s*[0-9]+.*,|\+CMT:\s*(?:"[^"]*")?\s*,\s*)([0-9]+)$"#)
            .unwrap()
    });
    let mut out = Batch::default();
    let mut pending = None;
    for (i, s) in input.lines().enumerate() {
        let line = s.trim();
        let n = i + 1;
        if line.is_empty() {
            continue;
        }
        if ["+CMGR:", "+CMGL:", "+CMT:"]
            .iter()
            .any(|p| line.starts_with(p))
        {
            if let Some((prev, _)) = pending.take() {
                out.errors.push(format!("第 {prev} 行：返回头后缺少 PDU。"));
            }
            pending = HEAD
                .captures(line)
                .and_then(|m| m[1].parse::<usize>().ok())
                .map(|len| (n, len));
            if pending.is_none() {
                out.errors.push(format!(
                    "第 {n} 行：不是支持的 PDU 模式返回头，Text 模式解析暂未提供。"
                ));
            }
            continue;
        }
        if line == "OK"
            || ["AT+CMGR=", "AT+CMGR?", "AT+CMGL=", "AT+CMGL?"]
                .iter()
                .any(|p| line.starts_with(p))
        {
            continue;
        }
        let expected = pending.take();
        match parse(line) {
            Err(e) => out.errors.push(format!("第 {n} 行：{e}")),
            Ok(msg) => {
                if let Some((_, len)) = expected.filter(|(_, len)| *len != msg.tpdu_length) {
                    out.errors.push(format!(
                        "第 {n} 行：返回头长度 {len} 与实际 TPDU 长度 {} 不一致。",
                        msg.tpdu_length
                    ));
                } else {
                    out.messages.push(msg);
                }
            }
        }
    }
    if let Some((n, _)) = pending {
        out.errors.push(format!("第 {n} 行：返回头后缺少 PDU。"));
    }
    if out.messages.is_empty() && out.errors.is_empty() {
        out.errors.push("请输入完整 PDU，每条一行。".into());
    }
    out.groups = assemble(&out.messages);
    out
}
