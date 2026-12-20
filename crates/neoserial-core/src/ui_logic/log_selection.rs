//! 日志跨行选区文本规范化复制。
//!
//! 对齐原 `src/lib/logSelection.ts` 契约：
//! - 元数据（行号 / 方向 / 时间戳）在左侧，标记与正文在右侧；
//! - 两侧均有选中文本时用 ` | ` 分隔，对应界面竖线；任一侧为空时不留孤立 ` | `。

/// 一条被选中（或部分选中）的日志行切片。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedLogRow {
    pub row_id: usize,
    /// 左侧元数据已选中片段（如 `["#12", "[Rx]", "10:02:03.100"]`）。
    pub meta_parts: Vec<String>,
    /// 右侧标记与正文已选中片段（如 `["[MARK]", "OK"]`）。
    pub content_parts: Vec<String>,
}

/// 将有序的选中日志行格式化为剪贴板文本。
pub fn format_selected_log_text(rows: &[SelectedLogRow]) -> String {
    let mut lines = Vec::with_capacity(rows.len());
    for row in rows {
        let head = row
            .meta_parts
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        let body = row
            .content_parts
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        if !head.is_empty() && !body.is_empty() {
            lines.push(format!("{head} | {body}"));
        } else if !head.is_empty() {
            lines.push(head);
        } else if !body.is_empty() {
            lines.push(body);
        }
    }
    lines.join("\n")
}

/// 提取有非空选区内容的行 ID 列表（供 `复制 AI 引用` 与选区分析共用）。
pub fn selected_row_ids(rows: &[SelectedLogRow]) -> Vec<usize> {
    rows.iter()
        .filter(|r| {
            r.meta_parts.iter().any(|s| !s.is_empty())
                || r.content_parts.iter().any(|s| !s.is_empty())
        })
        .map(|r| r.row_id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_meta_and_content_with_pipe_and_avoids_orphan_separator() {
        let rows = vec![
            SelectedLogRow {
                row_id: 19,
                meta_parts: vec!["#1".into(), "[Rx]".into(), "12:00:00.000".into()],
                content_parts: vec!["AT+CSQ".into()],
            },
            SelectedLogRow {
                row_id: 3,
                meta_parts: vec!["#2".into(), "[Rx]".into()],
                content_parts: vec![],
            },
            SelectedLogRow {
                row_id: 80,
                meta_parts: vec![],
                content_parts: vec!["[标记]".into(), "OK".into()],
            },
            SelectedLogRow {
                row_id: 99,
                meta_parts: vec![],
                content_parts: vec![],
            },
        ];

        assert_eq!(selected_row_ids(&rows), vec![19, 3, 80]);
        assert_eq!(
            format_selected_log_text(&rows),
            "#1 [Rx] 12:00:00.000 | AT+CSQ\n#2 [Rx]\n[标记] OK"
        );
    }
}
