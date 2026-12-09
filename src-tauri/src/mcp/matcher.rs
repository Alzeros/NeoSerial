use std::borrow::Cow;
use std::ops::Range;

use regex::{Regex, RegexBuilder};

use crate::buffer::log_line::LogLine;
use crate::util::codec::hex_to_bytes;

const MAX_EXPECT_PATTERNS: usize = 32;
const MAX_PATTERN_LEN: usize = 1024;
const REGEX_SIZE_LIMIT: usize = 1 << 20;
const REGEX_DFA_SIZE_LIMIT: usize = 1 << 20;

pub type MatchSpan = Range<usize>;

#[derive(Debug)]
pub struct ExpectMatcher(Vec<CompiledPattern>);

impl ExpectMatcher {
    pub fn compile(
        patterns: &[String],
        regex: bool,
        case_sensitive: bool,
        is_hex: bool,
    ) -> Result<Self, String> {
        if !(1..=MAX_EXPECT_PATTERNS).contains(&patterns.len()) {
            return Err(format!("expect 必须包含 1 到 {MAX_EXPECT_PATTERNS} 个模式"));
        }
        patterns
            .iter()
            .map(|p| CompiledPattern::compile(p, regex, case_sensitive, is_hex))
            .collect::<Result<_, _>>()
            .map(Self)
    }

    pub fn find_match(&self, line: &LogLine) -> Option<&str> {
        // All patterns use the same options. Build the normalized text at most once per row.
        let text = self.0.first()?.prepare_text(line);
        self.0
            .iter()
            .find(|p| p.span_in(line, &text).is_some())
            .map(|p| p.raw.as_str())
    }
}

#[derive(Debug)]
pub struct CompiledPattern {
    raw: String,
    kind: PatternKind,
}

#[derive(Debug)]
enum PatternKind {
    LiteralText,
    LiteralLower(String),
    LiteralBytes(Vec<u8>),
    TextRegex(Regex),
    HexRegex(Regex),
}

impl CompiledPattern {
    pub fn compile(
        pattern: &str,
        regex: bool,
        case_sensitive: bool,
        is_hex: bool,
    ) -> Result<Self, String> {
        if pattern.is_empty() || pattern.len() > MAX_PATTERN_LEN {
            return Err(format!("匹配模式不能为空且不能超过 {MAX_PATTERN_LEN} 字节"));
        }
        let kind = if regex {
            let re = RegexBuilder::new(pattern)
                .case_insensitive(!case_sensitive)
                .size_limit(REGEX_SIZE_LIMIT)
                .dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
                .build()
                .map_err(|e| format!("正则表达式无效：{e}"))?;
            if is_hex {
                PatternKind::HexRegex(re)
            } else {
                PatternKind::TextRegex(re)
            }
        } else if is_hex {
            let bytes = hex_to_bytes(pattern)?;
            if bytes.is_empty() {
                return Err("HEX 模式必须包含至少一个字节".into());
            }
            PatternKind::LiteralBytes(bytes)
        } else if case_sensitive {
            PatternKind::LiteralText
        } else {
            PatternKind::LiteralLower(pattern.to_lowercase())
        };
        Ok(Self {
            raw: pattern.to_owned(),
            kind,
        })
    }

    pub fn find_span(&self, line: &LogLine) -> Option<MatchSpan> {
        self.span_in(line, &self.prepare_text(line))
    }

    fn prepare_text<'a>(&self, line: &'a LogLine) -> Cow<'a, str> {
        match self.kind {
            PatternKind::LiteralLower(_) => Cow::Owned(line.ascii.to_ascii_lowercase()),
            PatternKind::HexRegex(_) => {
                const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
                let mut text = String::with_capacity(line.raw.len() * 3);
                for &byte in &line.raw {
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    text.push(DIGITS[(byte >> 4) as usize] as char);
                    text.push(DIGITS[(byte & 15) as usize] as char);
                }
                Cow::Owned(text)
            }
            _ => Cow::Borrowed(&line.ascii),
        }
    }

    fn span_in(&self, line: &LogLine, text: &str) -> Option<MatchSpan> {
        let literal = match &self.kind {
            PatternKind::LiteralText => &self.raw,
            PatternKind::LiteralLower(lower) => lower,
            PatternKind::LiteralBytes(bytes) => {
                let start = line.raw.windows(bytes.len()).position(|w| w == bytes)?;
                return Some(start..start + bytes.len());
            }
            PatternKind::TextRegex(re) => return re.find(text).map(|m| m.range()),
            PatternKind::HexRegex(re) => {
                let m = re.find(text)?;
                if m.is_empty() {
                    let offset = (m.start() + 1) / 3;
                    return Some(offset..offset);
                }
                return Some(m.start() / 3..(m.end() - 1) / 3 + 1);
            }
        };
        text.find(literal).map(|start| start..start + literal.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::log_line::{Dir, LogLine};

    fn line(raw: &[u8]) -> LogLine {
        LogLine::new(String::new(), Dir::Rx, raw.to_vec(), &[], 0)
    }

    #[test]
    fn literal_and_regex_respect_case_and_declaration_order() {
        let row = line(b"+CME ERROR: 100");
        let literals = ["ERROR".to_owned(), "+CME ERROR".to_owned()];
        let matcher = ExpectMatcher::compile(&literals, false, true, false).unwrap();
        assert_eq!(matcher.find_match(&row), Some("ERROR"));
        for (pattern, regex, sensitive, expected) in [
            ("+CME ERROR", false, true, Some(0..10)),
            ("+cme error", false, true, None),
            ("+cme error", false, false, Some(0..10)),
            (r"error: \d+$", true, false, Some(5..15)),
            (r"error: \d+$", true, true, None),
        ] {
            let compiled = CompiledPattern::compile(pattern, regex, sensitive, false).unwrap();
            assert_eq!(compiled.find_span(&row), expected);
        }
    }

    #[test]
    fn hex_patterns_cross_dump_groups_and_rows_with_raw_byte_offsets() {
        let row = line(&(0..32).collect::<Vec<u8>>());
        for (pattern, regex, sensitive, expected) in [
            ("07 08", false, true, Some(7..9)),
            ("0f10", false, true, Some(15..17)),
            (r"07 0[89]", true, true, Some(7..9)),
            ("0f 10", true, false, Some(15..17)),
            ("0f 10", true, true, None),
            ("F 1", true, true, Some(15..17)),
            ("$", true, true, Some(32..32)),
        ] {
            let compiled = CompiledPattern::compile(pattern, regex, sensitive, true).unwrap();
            assert_eq!(compiled.find_span(&row), expected, "{pattern}");
        }
    }

    #[test]
    fn rejects_invalid_patterns_and_accepts_the_limits() {
        assert!(ExpectMatcher::compile(&[], false, true, false).is_err());
        assert!(ExpectMatcher::compile(&vec!["x".into(); 33], false, true, false).is_err());
        assert!(ExpectMatcher::compile(&vec!["x".repeat(1024); 32], false, true, false).is_ok());
        for (pattern, regex, hex) in [
            ("", false, false),
            ("", true, true),
            ("(", true, false),
            ("\\w{10000}", true, false),
            ("GG", false, true),
            ("A", false, true),
            (" \t", false, true),
            (&"é".repeat(513), false, false),
        ] {
            assert!(
                CompiledPattern::compile(pattern, regex, false, hex).is_err(),
                "{pattern}"
            );
        }
    }
}
