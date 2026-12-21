//! AI/MCP 状态栏活动摘要与修订号合并（1:1 移植自 `src/lib/mcpActivity.ts`）。

use crate::mcp::activity::{McpActivityCall, McpActivitySnapshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityTone {
    Active,
    Idle,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivitySummary {
    pub text: String,
    pub detail: String,
    pub tone: ActivityTone,
}

/// 推导当前窗口关注的端口（未连接时忽略过期的 `current_port`，改看自动重连绑定或下拉选择）。
pub fn activity_port<'a>(
    connected: bool,
    current: Option<&'a str>,
    bound: Option<&'a str>,
    selected: &'a str,
) -> Option<&'a str> {
    if connected {
        if let Some(p) = current.filter(|s| !s.is_empty()) {
            return Some(p);
        }
    }
    if let Some(p) = bound.filter(|s| !s.is_empty()) {
        return Some(p);
    }
    (!selected.is_empty()).then_some(selected)
}

/// 修订号单调保护：不让旧快照覆盖更新的修订号。
pub fn accept_activity_snapshot(
    current: Option<McpActivitySnapshot>,
    incoming: McpActivitySnapshot,
) -> McpActivitySnapshot {
    match current {
        Some(cur) if cur.revision >= incoming.revision => cur,
        _ => incoming,
    }
}

fn tool_labels(tool: &str) -> (&'static str, &'static str) {
    match tool {
        "list_ports" => ("枚举串口", "枚举串口调用已完成"),
        "connect" => ("连接串口", "连接串口调用已完成"),
        "disconnect" => ("断开串口", "断开串口调用已完成"),
        "get_status" => ("查询串口状态", "状态查询已完成"),
        "send" => ("提交发送", "发送已提交"),
        "send_and_read" => ("发送并等待串口响应", "发送并读取调用已完成"),
        "get_history_since" => ("读取串口历史", "读取历史调用已完成"),
        "wait_for" => ("等待串口响应", "条件等待已完成"),
        "search_history" => ("检索串口历史", "历史检索已完成"),
        "reset_stats" => ("清零串口统计", "清零统计调用已完成"),
        "send_file" => ("发送文件", "文件已写入驱动"),
        "start_logging" => ("启动连续存盘", "启动存盘调用已完成"),
        "stop_logging" => ("停止连续存盘", "停止存盘调用已完成"),
        "sequence_run" => ("启动序列", "启动序列调用已完成"),
        "sequence_stop" => ("停止序列", "停止序列调用已完成"),
        "get_sequence_status" => ("查询序列状态", "序列状态查询已完成"),
        "get_settings" => ("读取配置", "读取配置调用已完成"),
        "save_settings" => ("保存配置", "保存配置调用已完成"),
        "kb_search" => ("检索指令手册", "手册检索调用已完成"),
        "kb_get" => ("读取指令手册", "读取手册调用已完成"),
        "kb_manuals" => ("查询手册列表", "手册列表查询已完成"),
        _ => ("工具调用", "工具调用已完成"),
    }
}

fn format_ago(timestamp_ms: i64, now_ms: i64) -> String {
    let seconds = ((now_ms - timestamp_ms) / 1000).max(0);
    if seconds < 60 {
        format!("{seconds} 秒前")
    } else if seconds < 3600 {
        format!("{} 分钟前", seconds / 60)
    } else {
        format!("{} 小时前", seconds / 3600)
    }
}

/// 按当前窗口端口作用域生成状态栏 AI/MCP 活动摘要与 tooltip 明细。
pub fn activity_summary(
    snapshot: &McpActivitySnapshot,
    port: Option<&str>,
    now_ms: i64,
) -> ActivitySummary {
    let mut active: Vec<&McpActivityCall> = snapshot
        .active
        .iter()
        .filter(|c| c.port.as_deref() == port)
        .collect();
    active.sort_by_key(|c| c.started_at_ms);

    let scope = match port {
        Some(p) => format!("当前端口：{p}"),
        None => "应用级".to_string(),
    };
    let prefix = if port.is_some() { "" } else { "应用级 · " };

    if let Some(first) = active.first() {
        let elapsed = ((now_ms - first.started_at_ms) / 1000).max(0);
        let name = tool_labels(&first.tool).0;
        let count_prefix = if active.len() > 1 {
            format!("{} 项调用 · ", active.len())
        } else {
            String::new()
        };
        let detail_list = active
            .iter()
            .map(|c| tool_labels(&c.tool).0)
            .collect::<Vec<_>>()
            .join("、");
        return ActivitySummary {
            text: format!("{prefix}{count_prefix}{name} · {elapsed}s"),
            detail: format!("{scope}\n{detail_list}"),
            tone: ActivityTone::Active,
        };
    }

    if let Some(recent) = snapshot.recent.iter().find(|c| c.port.as_deref() == port) {
        let ok = recent.ok.unwrap_or(false);
        let name = if ok {
            tool_labels(&recent.tool).1.to_string()
        } else {
            format!("{}失败", tool_labels(&recent.tool).0)
        };
        let ts = recent.finished_at_ms.unwrap_or(recent.started_at_ms);
        return ActivitySummary {
            text: format!("{prefix}最近：{name} · {}", format_ago(ts, now_ms)),
            detail: format!("{scope}\n{name}"),
            tone: if ok {
                ActivityTone::Idle
            } else {
                ActivityTone::Error
            },
        };
    }

    ActivitySummary {
        text: format!("{prefix}暂无执行中的调用"),
        detail: scope,
        tone: ActivityTone::Idle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(
        id: u64,
        port: Option<&str>,
        tool: &str,
        ok: Option<bool>,
        started: i64,
    ) -> McpActivityCall {
        McpActivityCall {
            id,
            tool: tool.into(),
            port: port.map(str::to_string),
            started_at_ms: started,
            finished_at_ms: ok.map(|_| started + 1000),
            ok,
        }
    }

    fn snap(
        active: Vec<McpActivityCall>,
        recent: Vec<McpActivityCall>,
        rev: u64,
    ) -> McpActivitySnapshot {
        McpActivitySnapshot {
            revision: rev,
            active,
            recent,
        }
    }

    #[test]
    fn activity_port_and_scoping_and_elapsed_match_spec() {
        assert_eq!(
            activity_port(true, Some("COM1"), None, "COM2"),
            Some("COM1")
        );
        assert_eq!(
            activity_port(false, Some("COM1"), None, "COM2"),
            Some("COM2")
        );
        assert_eq!(
            activity_port(false, Some("COM1"), Some("COM3"), "COM2"),
            Some("COM3")
        );
        assert_eq!(activity_port(false, Some("COM1"), None, ""), None);

        let s = snap(
            vec![
                call(1, Some("COM1"), "send_and_read", None, 1000),
                call(2, Some("COM1"), "send_file", None, 2000),
                call(3, Some("COM2"), "wait_for", None, 1000),
            ],
            vec![],
            1,
        );
        let sum = activity_summary(&s, Some("COM1"), 5500);
        assert_eq!(sum.tone, ActivityTone::Active);
        assert!(sum.text.contains("2 项调用") && sum.text.ends_with(" · 4s"));
        assert!(sum.detail.contains("发送并等待串口响应、发送文件"));
        assert!(!sum.detail.contains("COM2"));

        let failed = activity_summary(
            &snap(
                vec![],
                vec![call(1, Some("COM1"), "send", Some(false), 1000)],
                2,
            ),
            Some("COM1"),
            2000,
        );
        assert_eq!(failed.tone, ActivityTone::Error);
        assert!(failed.text.contains("提交发送失败") && failed.text.contains("0 秒前"));

        let app_scope = activity_summary(
            &snap(
                vec![
                    call(1, Some("COM1"), "send_and_read", None, 1000),
                    call(2, None, "get_settings", None, 1000),
                ],
                vec![],
                3,
            ),
            None,
            5000,
        );
        assert!(app_scope.text.contains("应用级") && app_scope.text.contains("读取配置"));

        let cur = snap(vec![], vec![], 4);
        assert_eq!(
            accept_activity_snapshot(Some(cur.clone()), snap(vec![], vec![], 2)).revision,
            4
        );
        assert_eq!(
            accept_activity_snapshot(Some(cur), snap(vec![], vec![], 5)).revision,
            5
        );
    }
}
