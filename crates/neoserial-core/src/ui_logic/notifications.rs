//! 非模态错误浮层与单槽位成功提示模型（1:1 移植自 `src/lib/notificationModel.ts`）。

pub const MAX_NOTIFICATIONS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationKind {
    Error,
    Success,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub id: u64,
    pub kind: NotificationKind,
    pub title: String,
    pub detail: String,
    pub count: u64,
}

/// 规范化原始错误信息，确保绝不返回空白串。
pub fn normalize_error_text(raw: Option<&str>) -> String {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => "未知错误".to_string(),
    }
}

/// 折叠态单行摘要：
/// - JSON 对象含 `message`（及可选 `port`）→ `"{port} · {message}"`（若 message 已含 port 则不重复）
/// - JSON 对象无 `message` → 单行紧凑 JSON
/// - 普通文本/堆栈 → 首条非空行
pub fn summarize_detail(detail: &str) -> String {
    let text = detail.trim();
    if text.starts_with('{') {
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(text)
        {
            let message = map
                .get("message")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            let port = map
                .get("port")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            if message.is_empty() {
                return serde_json::to_string(&serde_json::Value::Object(map))
                    .unwrap_or_else(|_| text.to_string());
            }
            if !port.is_empty() && !message.contains(port) {
                return format!("{port} · {message}");
            }
            return message.to_string();
        }
    }
    text.lines()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_string())
        .unwrap_or_default()
}

/// 不可变追加通知（不修改旧快照）：
/// - `Success` 为单槽位瞬时反馈，总是替换上一条成功提示、不计数、不挤掉错误；
/// - `Error` 相同 `(title, detail)` 合并计数并置顶，最多保留 `MAX_NOTIFICATIONS` 条错误。
pub fn add_notification(
    items: &[Notification],
    id: u64,
    kind: NotificationKind,
    title: impl Into<String>,
    detail: impl Into<String>,
) -> Vec<Notification> {
    let title = title.into();
    let detail = detail.into();
    let successes: Vec<Notification> = items
        .iter()
        .filter(|i| i.kind == NotificationKind::Success)
        .cloned()
        .collect();
    let errors: Vec<Notification> = items
        .iter()
        .filter(|i| i.kind == NotificationKind::Error)
        .cloned()
        .collect();

    if kind == NotificationKind::Success {
        let mut out = errors;
        out.push(Notification {
            id,
            kind: NotificationKind::Success,
            title,
            detail,
            count: 1,
        });
        return out;
    }

    let next = if let Some(dup) = errors
        .iter()
        .find(|i| i.title == title && i.detail == detail)
    {
        Notification {
            count: dup.count.saturating_add(1),
            ..dup.clone()
        }
    } else {
        Notification {
            id,
            kind: NotificationKind::Error,
            title,
            detail,
            count: 1,
        }
    };

    let mut out = Vec::with_capacity(MAX_NOTIFICATIONS + successes.len());
    out.push(next.clone());
    for err in errors.into_iter().filter(|e| e.id != next.id) {
        if out.len() >= MAX_NOTIFICATIONS {
            break;
        }
        out.push(err);
    }
    out.extend(successes);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_structured_json_and_plain_text() {
        let json_err = serde_json::to_string_pretty(&serde_json::json!({
            "message": "串口读取错误: 设备不识别此命令。(os error 22)",
            "port": "COM14",
            "source": "read"
        }))
        .unwrap();
        assert_eq!(
            summarize_detail(&json_err),
            "COM14 · 串口读取错误: 设备不识别此命令。(os error 22)"
        );

        let no_msg =
            serde_json::to_string_pretty(&serde_json::json!({"code": 28, "path": "/logs/a.log"}))
                .unwrap();
        assert_eq!(
            summarize_detail(&no_msg),
            r#"{"code":28,"path":"/logs/a.log"}"#
        );

        let dup_port =
            serde_json::json!({"message": "COM3: access denied", "port": "COM3"}).to_string();
        assert_eq!(summarize_detail(&dup_port), "COM3: access denied");

        assert_eq!(
            summarize_detail("COM3: access denied"),
            "COM3: access denied"
        );
        assert_eq!(
            summarize_detail("Error: write failed\n    at send"),
            "Error: write failed"
        );
        assert_eq!(summarize_detail("\n   \n"), "");
        assert_eq!(summarize_detail("{not json\nsecond line"), "{not json");
        assert_eq!(normalize_error_text(Some("   ")), "未知错误");
        assert_eq!(normalize_error_text(None), "未知错误");
    }

    #[test]
    fn dedups_errors_separates_success_and_stays_bounded() {
        let mut items = Vec::new();
        items = add_notification(&items, 1, NotificationKind::Error, "连接失败", "busy");
        items = add_notification(&items, 2, NotificationKind::Error, "发送失败", "offline");
        let snapshot = items.clone();
        items = add_notification(&items, 3, NotificationKind::Error, "连接失败", "busy");
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].id, items[0].count), (1, 2));
        assert_eq!((items[1].id, items[1].count), (2, 1));
        assert_eq!(snapshot[0].count, 1);

        // Success never merges with error & never evicts errors
        items = add_notification(&items, 4, NotificationKind::Error, "错误3", "d3");
        items = add_notification(&items, 5, NotificationKind::Success, "已复制", "");
        assert_eq!(
            items.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![4, 1, 2, 5]
        );
        // Latest success replaces previous success
        items = add_notification(
            &items,
            6,
            NotificationKind::Success,
            "AI 引用已复制",
            "COM1",
        );
        assert_eq!(
            items.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![4, 1, 2, 6]
        );

        // Bounded under bursts
        let mut burst = Vec::new();
        for id in 1..=200u64 {
            burst = add_notification(
                &burst,
                id,
                NotificationKind::Error,
                format!("err {id}"),
                "disk full",
            );
            assert!(burst.len() <= MAX_NOTIFICATIONS);
        }
        assert_eq!(
            burst.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![200, 199, 198]
        );
    }
}
