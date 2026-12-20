//! 本地联想、手册合并和多关键词查询。索引只在缓存或勾选手册变化时建立。
use crate::config::command_index::{CommandIndexCache, ManualCommand, ManualDocument};
use crate::config::settings::CommandIndexSettings;
use regex::Regex;
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

#[derive(Debug)]
pub struct ManualEntry {
    pub key: String,
    pub records: Vec<ManualCommand>,
    names: Vec<String>,
    summary: String,
}

#[derive(Default, Debug)]
pub struct ManualIndex {
    pub documents: Vec<ManualDocument>,
    pub entries: Vec<ManualEntry>,
    pub fetched_at: Option<String>,
    pub command_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub text: String,
    /// 历史记录没有手册说明。
    pub detail: Option<String>,
}

#[derive(Default, Debug)]
pub struct Suggestions {
    pub items: Vec<Suggestion>,
    pub hidden: usize,
    pub selected: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SuggestAction {
    Pass,
    History,
    Select(usize),
    Accept(usize),
    Dismiss,
}

impl Suggestions {
    /// 只判定弹层消费的按键。无高亮时的 Enter 仍由发送输入框处理。
    pub fn key(
        &self,
        key: &str,
        shift: bool,
        composing: bool,
        can_open_history: bool,
    ) -> SuggestAction {
        use SuggestAction::*;
        if composing {
            return Pass;
        }
        let len = self.items.len();
        if len == 0 {
            return if key == "up" && can_open_history {
                History
            } else {
                Pass
            };
        }
        let current = self.selected.filter(|&i| i < len);
        match key {
            "escape" => Dismiss,
            "up" => Select(current.map_or(0, |i| (i + 1).min(len - 1))),
            "down" => current.map_or(Pass, |i| Select(i.saturating_sub(1))),
            "tab" if !shift => Accept(current.unwrap_or(0)),
            "enter" => current.map_or(Pass, Accept),
            _ => Pass,
        }
    }
}

pub fn strip_at_prefix(s: &str) -> &str {
    if s.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("at")) {
        let rest = &s[2..];
        rest.strip_prefix(['+', '&']).unwrap_or(rest)
    } else {
        s
    }
}

fn prefix(text: &str, query: &str) -> bool {
    text.starts_with(query)
        || (!query.starts_with("AT") && strip_at_prefix(text).starts_with(query))
}

impl ManualIndex {
    pub fn build(cache: CommandIndexCache, disabled: &[i64]) -> Self {
        let order: HashMap<i64, usize> = cache
            .documents
            .iter()
            .enumerate()
            .filter(|(_, doc)| doc.cmd_status == "done" && !disabled.contains(&doc.id))
            .map(|(i, d)| (d.id, i))
            .collect();
        let command_count = cache.commands.len();
        let mut groups = BTreeMap::<String, Vec<ManualCommand>>::new();
        for cmd in cache.commands {
            if !order.contains_key(&cmd.document_id) {
                continue;
            }
            let key = cmd.command.trim().to_uppercase();
            if !key.is_empty() {
                groups.entry(key).or_default().push(cmd);
            }
        }
        let entries = groups
            .into_iter()
            .map(|(key, mut records)| {
                records.sort_by_key(|r| (order[&r.document_id], r.id));
                ManualEntry {
                    key,
                    names: records.iter().map(|r| r.name.to_uppercase()).collect(),
                    summary: records[0].summary.to_uppercase(),
                    records,
                }
            })
            .collect();
        Self {
            entries,
            command_count,
            documents: cache.documents,
            fetched_at: cache.fetched_at,
        }
    }

    pub fn title(&self, id: i64) -> String {
        self.documents
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.title.clone())
            .unwrap_or_else(|| format!("手册 {id}"))
    }

    pub fn suggest(
        &self,
        query: &str,
        history: &[String],
        cfg: &CommandIndexSettings,
        forced: bool,
    ) -> Suggestions {
        let mut out = Suggestions::default();
        if !cfg.suggest_enabled {
            return out;
        }
        let q = query.trim();
        let upper = q.to_uppercase();
        let history_only = forced && q.is_empty();
        let gauged = if cfg.suggest_ignore_at_prefix {
            strip_at_prefix(&upper)
        } else {
            &upper
        };
        if !history_only && gauged.encode_utf16().count() < cfg.suggest_min_chars.max(1) as usize {
            return out;
        }
        let max_history = if history_only {
            50
        } else {
            cfg.suggest_max_history as usize
        };
        for text in history {
            if !history_only {
                let t = text.trim();
                let key = t.to_uppercase();
                if t == q
                    || !prefix(&key, &upper)
                    || self.entries.binary_search_by(|e| e.key.cmp(&key)).is_ok()
                {
                    continue;
                }
            }
            if out.items.len() < max_history {
                out.items.push(Suggestion {
                    text: text.clone(),
                    detail: None,
                });
            } else {
                out.hidden += 1;
            }
        }
        if history_only {
            return out;
        }
        let limit = out.items.len() + cfg.suggest_max_manual as usize;
        for by_name in [false, true] {
            for e in &self.entries {
                if prefix(&e.key, &upper) == by_name {
                    continue;
                }
                if by_name && !e.names.iter().any(|name| name.contains(&upper)) {
                    continue;
                }
                if out.items.len() >= limit {
                    out.hidden += 1;
                    continue;
                }
                let primary = &e.records[0];
                let mut detail = format!(
                    "{} · {}",
                    display_name(primary),
                    short_title(&self.title(primary.document_id))
                );
                if e.records.len() > 1 {
                    detail.push_str(&format!(" +{}", e.records.len() - 1));
                }
                out.items.push(Suggestion {
                    text: e.key.clone(),
                    detail: Some(detail),
                });
            }
        }
        out
    }

    /// 排序权重与 suggest.ts 一致，返回下标以避免每次输入复制整本手册。
    pub fn search(&self, query: &str) -> Vec<usize> {
        let q = query.to_uppercase();
        let tokens: Vec<_> = q.split_whitespace().collect();
        if tokens.is_empty() {
            return vec![];
        }
        let mut scores = Vec::new();
        'entry: for (i, e) in self.entries.iter().enumerate() {
            let mut score = 0i64;
            for t in &tokens {
                score += if let Some(pos) = e.key.find(t) {
                    1000 - e.key[..pos].encode_utf16().count() as i64
                } else if e.names.iter().any(|n| n.contains(t)) {
                    500
                } else if let Some(pos) = e.summary.find(t) {
                    100 - e.summary[..pos].encode_utf16().count() as i64
                } else {
                    continue 'entry;
                };
            }
            scores.push((std::cmp::Reverse(score), i));
        }
        scores.sort_unstable();
        scores.into_iter().map(|(_, i)| i).collect()
    }
}

fn shorten(text: &str, limit: usize) -> String {
    if text.encode_utf16().count() <= limit {
        return text.to_owned();
    }
    let mut len = 0;
    let prefix: String = text
        .chars()
        .take_while(|c| {
            len += c.len_utf16();
            len <= limit
        })
        .collect();
    format!("{prefix}…")
}

pub fn display_name(rec: &ManualCommand) -> String {
    fn norm(s: &str) -> String {
        let t = s.trim().to_uppercase();
        let bare = t.strip_prefix("AT").unwrap_or(&t);
        bare.strip_prefix(['+', '&']).unwrap_or(bare).to_owned()
    }
    let name = rec.name.trim();
    shorten(
        if name.is_empty() || norm(name) == norm(&rec.command) {
            rec.summary.trim()
        } else {
            name
        },
        30,
    )
}

pub fn short_title(title: &str) -> String {
    let title = title.trim();
    let t = title
        .strip_suffix("用户手册")
        .or_else(|| title.strip_suffix("手册"))
        .unwrap_or(title)
        .trim();
    let t = if t.is_empty() { title } else { t };
    if t.encode_utf16().count() > 8 {
        shorten(t, 7)
    } else {
        t.to_owned()
    }
}

pub fn split_syntax(text: &str) -> impl Iterator<Item = &str> {
    static SPLIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\r?\n| \| |;\s+").unwrap());
    SPLIT.split(text).map(str::trim).filter(|s| !s.is_empty())
}

/// 标签与响应行不可填入发送框。
pub fn example_command(line: &str) -> Option<(&str, &str)> {
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^((?:[^:：]{0,40}[:：]|[-*>•]|\d+[.)])\s*)(AT\S.*)$").unwrap()
    });
    let s = line.trim();
    if s.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("AT")) {
        return Some(("", s));
    }
    let parts = LABEL.captures(s)?;
    Some((parts.get(1)?.as_str().trim(), parts.get(2)?.as_str().trim()))
}
