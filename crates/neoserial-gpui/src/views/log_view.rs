//! 生产级串口日志视图（M03 核心 + M04 搜索栏 / 筛选诊断工具条 / 右键「复制 AI 引用」）：
//! - 接入 `WindowLogBackfill` + `LogRetentionBuffer`（双上限淘汰 + 历史回填去重）；
//! - 支持 ASCII / UTF-8 / GBK 实时解码与控制字符剥离、自适应 HEX（16/8/4/2/1 列）；
//! - `Ctrl+F` 搜索栏（单行选区预填、`F3`/`Shift+F3`、`Aa` 大小写、`W` 全词、跨 HEX 折行高亮定位）；
//! - 筛选与诊断工具条（方向/仅错误/包含/排除、上下错误跳转、双行时间差、人工标记、±上下文复制与 TXT 导出）；
//! - 右键菜单快照选区与边界定位器，经 `validate_ai_log_ref` 校验后生成 MCP `search_history(...)` 引用。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle as _};
use gpui_kit::component::{v_virtual_list, Sizable as _, VirtualListScrollHandle};
use gpui_kit::gpui::{
    div, fill, point, prelude::FluentBuilder as _, px, quad, size, transparent_black, App,
    AppContext as _, BorderStyle, Bounds, ClipboardItem, Context, Corners, CursorStyle, Edges,
    Element, ElementId, Entity, EventEmitter, FocusHandle, Focusable, Font, FontFallbacks,
    FontStyle, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId,
    InteractiveElement as _, IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render, ScrollStrategy,
    ShapedLine, SharedString, Size, Styled as _, Subscription, TextAlign, TextRun, Window,
};
use neoserial_core::buffer::log_line::Dir;
use neoserial_core::config::settings::{DisplayMode, TextEncoding, UiSettings};
use neoserial_core::ui_logic::ai_log_ref::{
    format_ai_log_ref, log_locator, resolve_ai_log_selection, snapshot_ai_log_ref, AiLogMode,
    AiLogRef, PartialLogContent,
};
use neoserial_core::ui_logic::log_backfill::{
    BackfillRequest, CounterSyncToken, WindowLogBackfill,
};
use neoserial_core::ui_logic::log_diagnostics::{
    elapsed_milliseconds, format_diagnostic_snippet, hex_search_marks, matches_log, render_log_hex,
    snippet_range, FilterDirection, LogFilter, LogSearch, SnippetFormatParams,
};
use neoserial_core::ui_logic::log_retention::{resolve_log_limits, LogLimits, RetainedLogLine};
use neoserial_core::ui_logic::log_selection::{format_selected_log_text, SelectedLogRow};
use neoserial_core::util::codec::decode_log_text;

use crate::app_hub::GlobalAppHub;
use crate::components::{
    exec_input_edit_action, input_edit_menu_items, render_context_menu, ContextMenuItem,
    ContextMenuState,
};
use crate::spike::log_viewport::{clamp_utf8_boundary, word_bounds_at};
use crate::theme::NeoThemeState;

/// 视图向父窗口发出的用户反馈事件。
#[derive(Clone, Debug)]
pub enum LogViewEvent {
    Copied { lines: usize, bytes: usize },
    Success { title: String, detail: String },
    Error { title: String, detail: String },
    TogglePaused(bool),
    Cleared,
}

/// 日志显示配置快照（由父窗口随设置和工具开关同步更新）。
#[derive(Clone, Debug)]
pub struct LogRenderOptions {
    pub display_mode: DisplayMode,
    pub text_encoding: TextEncoding,
    pub show_timestamp: bool,
    pub show_line_index: bool,
    pub show_dir_tag: bool,
    pub dir_label_full: bool,
    pub pause_follow_on_scroll: bool,
    pub show_log_tools: bool,
    pub font_family: String,
    pub cjk_font_family: String,
    pub font_size: f32,
    pub line_height_ratio: f32,
    pub limits: LogLimits,
}

/// 将请求的等宽字体按本机已安装字体解析；若缺失（如未安装 JetBrains Mono）则回退到已安装的等宽字体，
/// 防止 Windows DirectWrite 直接退回比例字体 `Segoe UI` 导致 HEX 列与 ASCII 列错位。
pub(crate) fn resolve_installed_mono_font(requested: &str, cx: &App) -> SharedString {
    use std::collections::HashSet;
    use std::sync::OnceLock;
    static INSTALLED: OnceLock<HashSet<String>> = OnceLock::new();
    let installed = INSTALLED.get_or_init(|| {
        cx.text_system()
            .all_font_names()
            .into_iter()
            .map(|n| n.to_ascii_lowercase())
            .collect()
    });
    let req_lower = requested.to_ascii_lowercase();
    if installed.contains(&req_lower) {
        return SharedString::from(requested.to_owned());
    }
    for fallback in ["Consolas", "Cascadia Mono", "Cascadia Code", "Courier New"] {
        if installed.contains(&fallback.to_ascii_lowercase()) {
            return SharedString::from(fallback);
        }
    }
    SharedString::from(requested.to_owned())
}

fn resolve_font_name(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        return fallback.to_string();
    }
    let first = trimmed
        .split(',')
        .next()
        .unwrap_or(trimmed)
        .trim()
        .trim_matches(|c| c == '"' || c == '\'');
    if first.is_empty() {
        fallback.to_string()
    } else {
        first.to_string()
    }
}

impl LogRenderOptions {
    pub fn from_ui(ui: &UiSettings) -> Self {
        Self {
            display_mode: ui.display_mode,
            text_encoding: ui.text_encoding,
            show_timestamp: ui.show_timestamp,
            show_line_index: ui.show_line_index,
            show_dir_tag: ui.log_send,
            dir_label_full: ui.log_dir_label == "full",
            pause_follow_on_scroll: ui.pause_follow_on_scroll,
            show_log_tools: ui.show_log_tools,
            font_family: resolve_font_name(&ui.log_font_latin, "Consolas"),
            cjk_font_family: resolve_font_name(&ui.log_font_cjk, "Microsoft YaHei"),
            font_size: (ui.log_font_size as f32).clamp(10.0, 24.0),
            line_height_ratio: (ui.log_line_height as f32).clamp(1.0, 3.0),
            limits: resolve_log_limits(
                Some(ui.ring_buffer_capacity),
                Some(ui.log_buffer_max_bytes),
            ),
        }
    }

    pub fn row_height_px(&self) -> f32 {
        (self.font_size * self.line_height_ratio).round().max(18.0)
    }

    pub fn ai_log_mode(&self) -> AiLogMode {
        if self.display_mode == DisplayMode::Hex {
            AiLogMode::Hex
        } else {
            match self.text_encoding {
                TextEncoding::Ascii => AiLogMode::Ascii,
                TextEncoding::Utf8 => AiLogMode::Utf8,
                TextEncoding::Gbk => AiLogMode::Gbk,
            }
        }
    }
}

/// 逻辑跨行选区坐标（`row_idx` 为当前可见列表下标，方便在筛选态下稳定拖选）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LogSelPos {
    pub row_idx: usize,
    pub sub_row: usize,
    pub byte_offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogSelection {
    pub anchor: LogSelPos,
    pub head: LogSelPos,
}

impl LogSelection {
    pub fn normalized(self) -> (LogSelPos, LogSelPos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    fn subrow_range(self, row_idx: usize, sub_row: usize, text: &str) -> Option<Range<usize>> {
        if self.is_empty() {
            return None;
        }
        let (s, e) = self.normalized();
        let cur = (row_idx, sub_row);
        let sr = (s.row_idx, s.sub_row);
        let er = (e.row_idx, e.sub_row);
        if cur < sr || cur > er {
            return None;
        }
        let start = if cur == sr {
            clamp_utf8_boundary(text, s.byte_offset)
        } else {
            0
        };
        let end = if cur == er {
            clamp_utf8_boundary(text, e.byte_offset)
        } else {
            text.len()
        };
        (start < end).then_some(start..end)
    }
}

fn format_row_meta(
    line: &RetainedLogLine,
    opts: &LogRenderOptions,
    checked: Option<bool>,
) -> String {
    let mut parts = Vec::with_capacity(4);
    if let Some(is_checked) = checked {
        parts.push(if is_checked { "[✓]" } else { "[ ]" }.to_string());
    }
    if opts.show_line_index && line.line_index > 0 {
        parts.push(format!("#{}", line.line_index));
    }
    if opts.show_dir_tag {
        let dir_tag = match (line.dir, opts.dir_label_full) {
            (Dir::Rx, false) => "[Rx]",
            (Dir::Tx, false) => "[Tx]",
            (Dir::Rx, true) => "[接收]",
            (Dir::Tx, true) => "[发送]",
        };
        parts.push(dir_tag.to_string());
    }
    if opts.show_timestamp && !line.ts.is_empty() {
        parts.push(line.ts.clone());
    }
    parts.join(" ")
}

fn render_canonical_body(line: &RetainedLogLine, opts: &LogRenderOptions) -> String {
    if line.omitted_bytes.is_some() {
        return line.ascii_text().to_string();
    }
    match opts.display_mode {
        DisplayMode::Ascii => {
            let enc = match opts.text_encoding {
                TextEncoding::Ascii => "ascii",
                TextEncoding::Utf8 => "utf8",
                TextEncoding::Gbk => "gbk",
            };
            decode_log_text(line.raw_bytes(), line.ascii_text(), enc)
        }
        DisplayMode::Hex => render_log_hex(line.raw_bytes(), 16),
    }
}

fn char_display_cols(ch: char) -> usize {
    let cp = ch as u32;
    if cp >= 0x1100
        && (cp <= 0x115F
            || cp == 0x2329
            || cp == 0x232A
            || (0x2E80..=0xA4CF).contains(&cp)
            || (0xAC00..=0xD7A3).contains(&cp)
            || (0xF900..=0xFAFF).contains(&cp)
            || (0xFE10..=0xFE19).contains(&cp)
            || (0xFE30..=0xFE6F).contains(&cp)
            || (0xFF00..=0xFF60).contains(&cp)
            || (0xFFE0..=0xFFE6).contains(&cp)
            || cp >= 0x1F300)
    {
        2
    } else {
        1
    }
}

/// 将单行正文按等宽字符列上限软折行为连续 UTF-8 字节区间（保留精确偏移，不插入伪换行）。
#[allow(clippy::single_range_in_vec_init)]
fn wrap_ascii_ranges(body: &str, first_cols: usize, cont_cols: usize) -> Vec<Range<usize>> {
    if body.is_empty() || cont_cols == 0 {
        return vec![0..body.len()];
    }
    let first_limit = first_cols.max(8);
    let cont_limit = cont_cols.max(8);
    // 快速路径：按字符最宽 2 列估算也不会越界时直接返回整段。
    if body.len() * 2 <= first_limit {
        return vec![0..body.len()];
    }
    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut cols = 0usize;
    let mut limit = first_limit;
    for (idx, ch) in body.char_indices() {
        let w = char_display_cols(ch);
        if cols > 0 && cols + w > limit {
            ranges.push(start..idx);
            start = idx;
            cols = w;
            limit = cont_limit;
        } else {
            cols += w;
        }
    }
    ranges.push(start..body.len());
    ranges
}

fn compute_ascii_wrap_cols(viewport_w: f32, char_w: f32, meta_chars: usize) -> usize {
    let cw = char_w.max(4.0);
    let avail_chars = ((viewport_w - 36.0).max(0.0) / cw).floor() as usize;
    avail_chars.saturating_sub(meta_chars + 3).max(24)
}

fn format_line_subrows(
    line: &RetainedLogLine,
    opts: &LogRenderOptions,
    hex_cols: usize,
    ascii_cols: usize,
    marker: Option<&str>,
    checked: Option<bool>,
) -> Vec<(String, usize, usize)> {
    let meta = format_row_meta(line, opts, checked);
    let sep = if meta.is_empty() { "" } else { " | " };
    let mark_prefix = marker
        .filter(|m| !m.trim().is_empty())
        .map(|m| format!("[标记:{}] ", m.trim()))
        .unwrap_or_default();

    let is_hex = opts.display_mode == DisplayMode::Hex && line.omitted_bytes.is_none();
    let content = if is_hex {
        render_log_hex(line.raw_bytes(), hex_cols)
    } else {
        render_canonical_body(line, opts)
    };
    if content.is_empty() && mark_prefix.is_empty() {
        return vec![(meta.clone(), meta.len(), meta.len())];
    }
    let meta_cols: usize = meta.chars().map(char_display_cols).sum();
    let indent = " ".repeat(meta_cols);
    if is_hex {
        return content
            .split('\n')
            .enumerate()
            .map(|(i, body)| {
                let (prefix, mark) = if i == 0 {
                    (&meta, mark_prefix.as_str())
                } else {
                    (&indent, "")
                };
                let full = format!("{prefix}{sep}{mark}{body}");
                let body_start = full.len() - body.len();
                (full, prefix.len(), body_start)
            })
            .collect();
    }

    let mark_cols: usize = mark_prefix.chars().map(char_display_cols).sum();
    let first_cols = ascii_cols.saturating_sub(mark_cols).max(16);
    let mut out = Vec::new();
    for (seg_idx, segment) in content.split('\n').enumerate() {
        let slices = wrap_ascii_ranges(
            segment,
            if seg_idx == 0 { first_cols } else { ascii_cols },
            ascii_cols,
        );
        for (slice_idx, range) in slices.into_iter().enumerate() {
            let body = &segment[range];
            let first_visual = seg_idx == 0 && slice_idx == 0;
            let (prefix, mark) = if first_visual {
                (&meta, mark_prefix.as_str())
            } else {
                (&indent, "")
            };
            let full = format!("{prefix}{sep}{mark}{body}");
            let body_start = full.len() - body.len();
            out.push((full, prefix.len(), body_start));
        }
    }
    out
}

/// 选区坐标包括元数据和人工标记，MCP 定位器只接受正文内的 UTF-16 偏移。
fn partial_selection(
    selection: LogSelection,
    row: usize,
    subrows: &[(String, usize, usize)],
    is_hex: bool,
) -> Option<PartialLogContent> {
    let (first, last) = selection.normalized();
    let mut offset = 0;
    let mut selected_text = String::new();
    let mut selected_start: Option<usize> = None;
    let mut from_start = false;
    let mut to_end = false;

    for (sub, (text, _, body)) in subrows.iter().enumerate() {
        if let Some(range) = selection.subrow_range(row, sub, text) {
            let left = range.start.max(*body);
            if left < range.end {
                if selected_start.is_none() {
                    selected_start = Some(offset + text[*body..left].encode_utf16().count());
                    from_start = row > first.row_idx || (sub == 0 && left == *body);
                } else if is_hex {
                    selected_text.push('\n');
                }
                selected_text.push_str(&text[left..range.end]);
                to_end = row < last.row_idx
                    || (last.sub_row == sub && sub + 1 == subrows.len() && range.end >= text.len());
            }
        }
        offset += text[*body..].encode_utf16().count() + usize::from(is_hex);
    }

    let start = selected_start?;
    if from_start && to_end {
        return None;
    }
    Some(PartialLogContent {
        start,
        text: selected_text,
    })
}

fn compute_hex_cols(viewport_w: f32, char_w: f32, meta_chars: usize) -> usize {
    let cw = char_w.max(4.0);
    let avail_chars = ((viewport_w - 32.0).max(0.0) / cw).floor() as usize;
    let payload_chars = avail_chars.saturating_sub(meta_chars + 3);
    for cols in [16usize, 8, 4, 2, 1] {
        if payload_chars >= cols * 4 + 2 {
            return cols;
        }
    }
    1
}

struct RenderedRowHit {
    visible_idx: usize,
    sub_row: usize,
    bounds: Bounds<Pixels>,
    text_origin_x: Pixels,
    meta_byte_offset: usize,
    shaped: ShapedLine,
    text: String,
}

#[derive(Clone)]
struct RowMetaVisual {
    checked: Option<bool>,
    line_index: Option<u64>,
    dir_badge: Option<&'static str>,
    dir_label_full: bool,
    timestamp: Option<String>,
    marker: Option<String>,
}

struct SerialLogRowElement {
    visible_idx: usize,
    subrows: Vec<(String, usize, usize)>,
    meta: RowMetaVisual,
    char_w: f32,
    is_error: bool,
    is_checked: bool,
    row_tint: Option<Hsla>,
    search_marks: Vec<(usize, Range<usize>)>,
    search_mark_bg: Hsla,
    font: Font,
    font_size: Pixels,
    line_height: Pixels,
    meta_color: Hsla,
    dir_color: Hsla,
    border_color: Hsla,
    border_strong: Hsla,
    input_bg: Hsla,
    primary_color: Hsla,
    primary_fg: Hsla,
    marker_bg: Hsla,
    content_color: Hsla,
    error_bg: Hsla,
    checked_bg: Hsla,
    selection: Option<LogSelection>,
    selection_bg: Hsla,
    hit_registry: Rc<RefCell<Vec<RenderedRowHit>>>,
}

struct ShapedSubrowPrepaint {
    sub_idx: usize,
    body_x: Pixels,
    body_shaped: ShapedLine,
    sel_local: Option<Range<usize>>,
    search_local: Vec<Range<usize>>,
    marker_pill: Option<(Bounds<Pixels>, ShapedLine)>,
}

struct SerialLogRowPrepaint {
    body_base_x: Pixels,
    index_divider_x: Option<Pixels>,
    meta_divider_x: Option<Pixels>,
    index_shaped: Option<(Pixels, ShapedLine)>,
    badge_pill: Option<(Bounds<Pixels>, ShapedLine)>,
    ts_shaped: Option<(Pixels, ShapedLine)>,
    checkbox_bounds: Option<(Bounds<Pixels>, bool, Option<ShapedLine>)>,
    subrows: Vec<ShapedSubrowPrepaint>,
}

impl Element for SerialLogRowElement {
    type RequestLayoutState = ();
    type PrepaintState = SerialLogRowPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = gpui_kit::gpui::Style::default();
        style.size.width = gpui_kit::gpui::relative(1.0).into();
        style.size.height = (self.line_height * self.subrows.len().max(1) as f32).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _req: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let _hitbox: Hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let pad_x = px(12.0);
        let first_top = bounds.origin.y;
        let line_h_f = f32::from(self.line_height);
        let mut x = bounds.origin.x + pad_x;

        // 1. 可选诊断勾选框（14×14px）
        let checkbox_bounds = self.meta.checked.map(|checked| {
            let box_sz = px(14.0);
            let box_y = first_top + ((self.line_height - box_sz) * 0.5).round();
            let cb_bounds = Bounds::new(point(x, box_y), size(box_sz, box_sz));
            let mark = checked.then(|| {
                let txt = SharedString::from("✓");
                let run = TextRun {
                    len: txt.len(),
                    font: Font {
                        family: SharedString::from("Microsoft YaHei"),
                        features: Default::default(),
                        fallbacks: None,
                        weight: FontWeight::BOLD,
                        style: FontStyle::Normal,
                    },
                    color: self.primary_fg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                window.text_system().shape_line(txt, px(10.0), &[run], None)
            });
            x += box_sz + px(8.0);
            (cb_bounds, checked, mark)
        });

        // 2. 可选行号列（右对齐无 `#` + 1px 竖分隔线，对齐 LogView.svelte）
        let mut index_shaped = None;
        let mut index_divider_x = None;
        if let Some(idx) = self.meta.line_index {
            let txt = SharedString::from(idx.to_string());
            let run = TextRun {
                len: txt.len(),
                font: self.font.clone(),
                color: self.meta_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window
                .text_system()
                .shape_line(txt, self.font_size, &[run], None);
            let col_w = px((self.char_w * 3.0).max(24.0)).max(shaped.width);
            let draw_x = x + (col_w - shaped.width);
            index_shaped = Some((draw_x, shaped));
            x += col_w + px(8.0);
            index_divider_x = Some(x);
            x += px(9.0);
        }

        // 3. 方向徽章 + 时间戳组（对齐 .dir-badge 与设置页实时预览）
        let mut badge_pill = None;
        let mut ts_shaped = None;
        let mut meta_divider_x = None;
        let has_dir = self.meta.dir_badge.is_some();
        let has_ts = self.meta.timestamp.is_some();

        if let Some(label) = self.meta.dir_badge {
            let badge_fs = px(11.0);
            let badge_h = px((11.0 * 1.48f32).round().max(15.0).min(line_h_f - 2.0));
            let badge_w = px(if self.meta.dir_label_full { 36.0 } else { 28.0 });
            let pill_y = first_top + ((self.line_height - badge_h) * 0.5).round();
            let txt = SharedString::from(label);
            let run = TextRun {
                len: txt.len(),
                font: Font {
                    family: SharedString::from("Microsoft YaHei"),
                    features: Default::default(),
                    fallbacks: None,
                    weight: FontWeight::SEMIBOLD,
                    style: FontStyle::Normal,
                },
                color: self.dir_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(txt, badge_fs, &[run], None);
            badge_pill = Some((
                Bounds::new(point(x, pill_y), size(badge_w, badge_h)),
                shaped,
            ));
            x += badge_w;
            if has_ts {
                x += px(8.0);
            }
        }

        if let Some(ref ts) = self.meta.timestamp {
            let txt = SharedString::from(ts.clone());
            let run = TextRun {
                len: txt.len(),
                font: self.font.clone(),
                color: self.meta_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window
                .text_system()
                .shape_line(txt, self.font_size, &[run], None);
            let draw_x = x;
            x += shaped.width;
            ts_shaped = Some((draw_x, shaped));
        }

        if has_dir || has_ts {
            x += px(8.0);
            meta_divider_x = Some(x);
            x += px(9.0);
        }

        let body_base_x = x;
        let mut shaped_subrows = Vec::with_capacity(self.subrows.len());

        for (sub_idx, (text, _meta_len, content_start)) in self.subrows.iter().enumerate() {
            let body_start = (*content_start).min(text.len());
            let mut body_x = body_base_x;

            // 首行可选人工标记徽章
            let marker_pill = if sub_idx == 0 {
                self.meta
                    .marker
                    .as_deref()
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(|m| {
                        let txt = SharedString::from(format!("标记：{m}"));
                        let run = TextRun {
                            len: txt.len(),
                            font: Font {
                                family: SharedString::from("Microsoft YaHei"),
                                features: Default::default(),
                                fallbacks: None,
                                weight: FontWeight::MEDIUM,
                                style: FontStyle::Normal,
                            },
                            color: self.primary_color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let shaped = window.text_system().shape_line(txt, px(11.5), &[run], None);
                        let pill_w = shaped.width + px(10.0);
                        let pill_h = px(18.0_f32.min((line_h_f - 2.0).max(14.0)));
                        let pill_y = first_top + ((self.line_height - pill_h) * 0.5).round();
                        let pill_b = Bounds::new(point(body_x, pill_y), size(pill_w, pill_h));
                        body_x += pill_w + px(8.0);
                        (pill_b, shaped)
                    })
            } else {
                None
            };

            let body_text = &text[body_start..];
            let body_runs = if body_text.is_empty() {
                Vec::new()
            } else {
                vec![TextRun {
                    len: body_text.len(),
                    font: self.font.clone(),
                    color: self.content_color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }]
            };
            let body_shaped = window.text_system().shape_line(
                SharedString::from(body_text.to_owned()),
                self.font_size,
                &body_runs,
                None,
            );

            let sel_local = self
                .selection
                .and_then(|s| s.subrow_range(self.visible_idx, sub_idx, text))
                .and_then(|r| {
                    let s = r.start.saturating_sub(body_start).min(body_text.len());
                    let e = r.end.saturating_sub(body_start).min(body_text.len());
                    (s < e).then_some(s..e)
                });
            let search_local: Vec<Range<usize>> = self
                .search_marks
                .iter()
                .filter(|(hit_sub, _)| *hit_sub == sub_idx)
                .filter_map(|(_, r)| {
                    let s = r.start.saturating_sub(body_start).min(body_text.len());
                    let e = r.end.saturating_sub(body_start).min(body_text.len());
                    (s < e).then_some(s..e)
                })
                .collect();

            let sub_bounds = Bounds::new(
                point(
                    bounds.origin.x,
                    first_top + self.line_height * sub_idx as f32,
                ),
                size(bounds.size.width, self.line_height),
            );
            self.hit_registry.borrow_mut().push(RenderedRowHit {
                visible_idx: self.visible_idx,
                sub_row: sub_idx,
                bounds: sub_bounds,
                text_origin_x: body_x,
                meta_byte_offset: body_start,
                shaped: body_shaped.clone(),
                text: text.clone(),
            });
            shaped_subrows.push(ShapedSubrowPrepaint {
                sub_idx,
                body_x,
                body_shaped,
                sel_local,
                search_local,
                marker_pill,
            });
        }

        SerialLogRowPrepaint {
            body_base_x,
            index_divider_x,
            meta_divider_x,
            index_shaped,
            badge_pill,
            ts_shaped,
            checkbox_bounds,
            subrows: shaped_subrows,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _req: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let _ = prepaint.body_base_x;
        if let Some(tint) = self.row_tint {
            window.paint_quad(fill(bounds, tint));
        } else if self.is_checked {
            window.paint_quad(fill(bounds, self.checked_bg));
        } else if self.is_error {
            window.paint_quad(fill(bounds, self.error_bg));
        }

        let first_top = bounds.origin.y;
        // 勾选框
        if let Some((cb_bounds, checked, mark)) = &prepaint.checkbox_bounds {
            window.paint_quad(quad(
                *cb_bounds,
                Corners::all(px(3.5)),
                if *checked {
                    self.primary_color
                } else {
                    self.input_bg
                },
                Edges::all(px(1.0)),
                if *checked {
                    self.primary_color
                } else {
                    self.border_strong
                },
                BorderStyle::Solid,
            ));
            if let Some(shaped) = mark {
                let mx = cb_bounds.origin.x + ((cb_bounds.size.width - shaped.width) * 0.5).round();
                let _ = shaped.paint(
                    point(mx, cb_bounds.origin.y - px(0.5)),
                    cb_bounds.size.height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }

        // 行号与右侧 1px 竖分隔线
        if let Some((draw_x, shaped)) = &prepaint.index_shaped {
            let _ = shaped.paint(
                point(*draw_x, first_top),
                self.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        if let Some(dx) = prepaint.index_divider_x {
            window.paint_quad(fill(
                Bounds::new(
                    point(dx, first_top + px(2.0)),
                    size(px(1.0), (bounds.size.height - px(4.0)).max(px(1.0))),
                ),
                self.border_color,
            ));
        }

        // 方向圆角徽章（.dir-badge）
        if let Some((pill_b, shaped)) = &prepaint.badge_pill {
            window.paint_quad(quad(
                *pill_b,
                Corners::all(px(4.0)),
                self.dir_color.alpha(0.14),
                Edges::all(px(0.0)),
                transparent_black(),
                BorderStyle::Solid,
            ));
            let tx = pill_b.origin.x + ((pill_b.size.width - shaped.width) * 0.5).round();
            let _ = shaped.paint(
                point(tx, pill_b.origin.y),
                pill_b.size.height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }

        // 时间戳与右侧 1px 竖分隔线
        if let Some((draw_x, shaped)) = &prepaint.ts_shaped {
            let _ = shaped.paint(
                point(*draw_x, first_top),
                self.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        if let Some(dx) = prepaint.meta_divider_x {
            window.paint_quad(fill(
                Bounds::new(
                    point(dx, first_top + px(2.0)),
                    size(px(1.0), (bounds.size.height - px(4.0)).max(px(1.0))),
                ),
                self.border_color,
            ));
        }

        // 正文、人工标记徽章、搜索高亮与选区高亮
        for sub in &prepaint.subrows {
            let top = bounds.origin.y + self.line_height * (sub.sub_idx as f32);
            if let Some((pill_b, m_shaped)) = &sub.marker_pill {
                window.paint_quad(quad(
                    *pill_b,
                    Corners::all(px(4.0)),
                    self.marker_bg,
                    Edges::all(px(0.0)),
                    transparent_black(),
                    BorderStyle::Solid,
                ));
                let _ = m_shaped.paint(
                    point(pill_b.origin.x + px(5.0), pill_b.origin.y),
                    pill_b.size.height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }

            for range in &sub.search_local {
                let x0 = sub.body_x + sub.body_shaped.x_for_index(range.start);
                let x1 = sub.body_x + sub.body_shaped.x_for_index(range.end);
                window.paint_quad(fill(
                    Bounds::new(
                        point(x0, top + px(1.0)),
                        size((x1 - x0).max(px(4.0)), self.line_height - px(2.0)),
                    ),
                    self.search_mark_bg,
                ));
            }
            if let Some(range) = &sub.sel_local {
                let x0 = sub.body_x + sub.body_shaped.x_for_index(range.start);
                let x1 = sub.body_x + sub.body_shaped.x_for_index(range.end);
                window.paint_quad(fill(
                    Bounds::new(
                        point(x0, top + px(1.0)),
                        size((x1 - x0).max(px(4.0)), self.line_height - px(2.0)),
                    ),
                    self.selection_bg,
                ));
            }
            let _ = sub.body_shaped.paint(
                point(sub.body_x, top),
                self.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

/// 生产级串口日志视图实体（含搜索栏、筛选诊断工具条、人工标记与复制 AI 引用）。
pub struct SerialLogView {
    focus_handle: FocusHandle,
    pub backfill: WindowLogBackfill,
    pub options: LogRenderOptions,
    pub paused: bool,
    pub auto_follow: bool,
    connected: bool,
    unseen_count: usize,
    evicted_since_clear: usize,
    eviction_baseline: usize,
    hex_cols: usize,
    ascii_wrap_cols: usize,
    measured_char_w: f32,
    /// 可见行到 `backfill.buffer.lines()` 的下标映射。
    visible_indices: Vec<usize>,
    item_sizes: Rc<Vec<Size<Pixels>>>,
    scroll_handle: VirtualListScrollHandle,
    pub(super) selection: Option<LogSelection>,
    selecting: bool,
    hit_registry: Rc<RefCell<Vec<RenderedRowHit>>>,
    context_menu: Option<ContextMenuState>,
    context_menu_input: Option<Entity<InputState>>,
    /// 打开右键菜单时瞬间快照的 AI 引用对象或不可用原因。
    ai_ref_snapshot: Option<Result<AiLogRef, String>>,
    // ---- M04 搜索栏 ----
    search_open: bool,
    search_input: Entity<InputState>,
    search_case_sensitive: bool,
    search_whole_word: bool,
    search: LogSearch,
    search_hits: Vec<usize>,
    search_cursor: usize,
    // ---- M04 筛选与诊断工具条 ----
    tools_open: bool,
    filter: LogFilter,
    include_input: Entity<InputState>,
    exclude_input: Entity<InputState>,
    marker_input: Entity<InputState>,
    selection_mode: bool,
    /// 双行时间差复选（存 `backfill.buffer` 原始下标，最多 2 条）。
    checked_rows: Vec<usize>,
    /// 人工标记表（key = `backfill.buffer` 原始下标）。
    markers: HashMap<usize, String>,
    context_lines: i64,
    error_cursor_buf_idx: Option<usize>,
    snippet_busy: bool,
    /// 当前窗口设置摘要（用于诊断片段头部说明）。
    settings_summary: String,
    selected_port: String,
    _subs: Vec<Subscription>,
}

impl EventEmitter<LogViewEvent> for SerialLogView {}

impl SerialLogView {
    pub fn new(ui: &UiSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .context_menu(false)
                .placeholder("搜索日志 (Enter/F3 下一个, Esc 关闭)")
        });
        let include_input = cx.new(|cx| {
            InputState::new(window, cx)
                .context_menu(false)
                .placeholder("包含关键词（字面匹配）")
        });
        let exclude_input = cx.new(|cx| {
            InputState::new(window, cx)
                .context_menu(false)
                .placeholder("排除关键词")
        });
        let marker_input = cx.new(|cx| {
            InputState::new(window, cx)
                .context_menu(false)
                .placeholder("为选中首条或最新记录添加标记")
        });

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(
            &search_input,
            window,
            |this, _, ev: &InputEvent, _w, cx| match ev {
                InputEvent::Change => {
                    this.reset_search(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { shift, .. } => {
                    this.step_search(if *shift { -1 } else { 1 }, cx);
                }
                _ => {}
            },
        ));
        subs.push(cx.subscribe_in(
            &include_input,
            window,
            |this, state, ev: &InputEvent, _w, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.filter.include = state.read(cx).value().to_string();
                    this.rebuild_visible_and_sizes(cx);
                    cx.notify();
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &exclude_input,
            window,
            |this, state, ev: &InputEvent, _w, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.filter.exclude = state.read(cx).value().to_string();
                    this.rebuild_visible_and_sizes(cx);
                    cx.notify();
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &marker_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.add_marker_from_input(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        ));

        Self {
            focus_handle: cx.focus_handle(),
            backfill: WindowLogBackfill::new(),
            options: LogRenderOptions::from_ui(ui),
            paused: false,
            auto_follow: ui.auto_scroll,
            connected: false,
            unseen_count: 0,
            evicted_since_clear: 0,
            eviction_baseline: 0,
            hex_cols: 16,
            ascii_wrap_cols: 96,
            measured_char_w: 7.8,
            visible_indices: Vec::new(),
            item_sizes: Rc::new(Vec::new()),
            scroll_handle: VirtualListScrollHandle::new(),
            selection: None,
            selecting: false,
            hit_registry: Rc::new(RefCell::new(Vec::new())),
            context_menu: None,
            context_menu_input: None,
            ai_ref_snapshot: None,
            search_open: false,
            search_input,
            search_case_sensitive: false,
            search_whole_word: false,
            search: LogSearch::default(),
            search_hits: Vec::new(),
            search_cursor: 0,
            tools_open: ui.show_log_tools,
            filter: LogFilter::default(),
            include_input,
            exclude_input,
            marker_input,
            selection_mode: false,
            checked_rows: Vec::new(),
            markers: HashMap::new(),
            context_lines: 10,
            error_cursor_buf_idx: None,
            snippet_busy: false,
            settings_summary: String::new(),
            selected_port: String::new(),
            _subs: subs,
        }
    }

    pub fn set_settings_summary(&mut self, port: &str, summary: String) {
        self.selected_port = port.to_owned();
        self.settings_summary = summary;
    }

    pub fn set_connected(&mut self, connected: bool, cx: &mut Context<Self>) {
        self.connected = connected;
        cx.notify();
    }

    pub fn is_search_open(&self) -> bool {
        self.search_open
    }

    /// 供外层通知浮层避让搜索栏与筛选诊断工具条。
    pub fn top_overlay_offset(&self) -> f32 {
        let mut y = 10.0;
        if self.search_open {
            y += 42.0;
        }
        if self.tools_open {
            y += 74.0;
        }
        y
    }

    /// 供右下角成功提示避让“回到最新”按钮。
    pub fn jump_button_visible(&self) -> bool {
        !self.auto_follow && !self.visible_indices.is_empty()
    }

    /// 供父窗口 `Ctrl+F` 快捷键或按钮呼出搜索栏（首次打开若有单行选区自动预填，并停止自动跟随）。
    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_open = self.search_open;
        self.search_open = true;
        self.auto_follow = false;
        if !was_open {
            if let Some(prefill) = self.extract_single_line_selection() {
                self.search_input
                    .update(cx, |s, cx| s.set_value(prefill, window, cx));
            }
        }
        let fh = self.search_input.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
        self.reset_search(cx);
        cx.notify();
    }

    /// 关闭搜索栏并清空搜索词与命中状态。
    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search_open {
            return;
        }
        self.search_open = false;
        self.search_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.search = LogSearch::default();
        self.search_hits.clear();
        self.search_cursor = 0;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// 供窗口级 `F3`/`Shift+F3` 调用。
    pub fn step_search_from_window(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.search_open {
            self.step_search(delta, cx);
        }
    }

    pub fn toggle_tools(&mut self, cx: &mut Context<Self>) {
        self.tools_open = !self.tools_open;
        if !self.tools_open {
            self.selection_mode = false;
            self.checked_rows.clear();
            self.filter = LogFilter::default();
            self.error_cursor_buf_idx = None;
            self.selection = None;
            self.selecting = false;
        }
        self.rebuild_visible_and_sizes(cx);
        cx.notify();
    }

    pub fn tools_open(&self) -> bool {
        self.tools_open
    }

    pub fn line_count(&self) -> usize {
        self.backfill.buffer.len()
    }

    pub fn set_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.paused = paused;
        cx.notify();
    }

    pub fn apply_options(&mut self, next: LogRenderOptions, cx: &mut Context<Self>) {
        let limits_changed = next.limits != self.options.limits;
        let mode_changed = next.display_mode != self.options.display_mode
            || next.text_encoding != self.options.text_encoding;
        let layout_changed = mode_changed
            || next.show_timestamp != self.options.show_timestamp
            || next.show_line_index != self.options.show_line_index
            || next.show_dir_tag != self.options.show_dir_tag
            || next.dir_label_full != self.options.dir_label_full;
        if self.options.show_log_tools != next.show_log_tools {
            self.tools_open = next.show_log_tools;
            if !self.tools_open {
                self.selection_mode = false;
                self.checked_rows.clear();
                self.filter = LogFilter::default();
                self.error_cursor_buf_idx = None;
            }
        }
        self.options = next;
        if limits_changed {
            let (_, dropped) = self.backfill.buffer.trim(self.options.limits);
            if dropped > 0 {
                self.shift_indices_after_evict(dropped);
                self.evicted_since_clear += dropped;
            }
        }
        if layout_changed {
            self.selection = None;
        }
        if mode_changed {
            self.search_cursor = 0;
        }
        self.rebuild_visible_and_sizes(cx);
        if mode_changed {
            self.scroll_to_search_cursor();
        }
        if self.auto_follow {
            self.scroll_handle.scroll_to_bottom();
        }
        cx.notify();
    }

    pub fn receive_lines(&mut self, rows: Vec<RetainedLogLine>, cx: &mut Context<Self>) {
        if rows.is_empty() {
            return;
        }
        let before_len = self.backfill.buffer.len();
        self.backfill
            .receive(rows, self.paused, self.options.limits);
        let after_len = self.backfill.buffer.len();
        let dropped = self.sync_evictions();
        let added = (after_len + dropped).saturating_sub(before_len);
        if added == 0 {
            return;
        }
        self.append_visible_rows(before_len.saturating_sub(dropped), cx);
        if self.auto_follow {
            self.unseen_count = 0;
            self.scroll_handle.scroll_to_bottom();
        } else if !self.paused {
            self.unseen_count = self.unseen_count.saturating_add(added);
        }
        cx.notify();
    }

    fn sync_evictions(&mut self) -> usize {
        let evicted = self.backfill.buffer.evicted();
        let dropped = evicted.saturating_sub(self.evicted_since_clear);
        if dropped > 0 {
            self.shift_indices_after_evict(dropped);
            self.evicted_since_clear = evicted;
        }
        dropped
    }

    pub fn apply_history(
        &mut self,
        req: &BackfillRequest,
        rows: Vec<RetainedLogLine>,
        cx: &mut Context<Self>,
    ) -> Option<CounterSyncToken> {
        // 历史可能插在已经显示的实时行之间。仅回填时按连接和序号重新定位标记与复选项。
        let before = self.backfill.buffer.lines();
        let previous_len = before.len();
        let anchors: HashMap<_, _> = self
            .markers
            .keys()
            .chain(&self.checked_rows)
            .chain(&self.error_cursor_buf_idx)
            .filter_map(|&idx| {
                let line = before.get(idx)?;
                Some(((line.conn_id.clone()?, line.seq), idx))
            })
            .collect();
        let token = self
            .backfill
            .apply_history(req, rows, self.options.limits)?;
        let evicted = self.backfill.buffer.evicted();
        if previous_len != self.backfill.buffer.len() || evicted != self.evicted_since_clear {
            let mut positions = HashMap::new();
            if !anchors.is_empty() {
                for (idx, line) in self.backfill.buffer.lines().iter().enumerate() {
                    if let Some(id) = &line.conn_id {
                        if let Some(&old) = anchors.get(&(id.clone(), line.seq)) {
                            positions.insert(old, idx);
                        }
                    }
                }
            }
            self.markers = self
                .markers
                .drain()
                .filter_map(|(i, text)| Some((*positions.get(&i)?, text)))
                .collect();
            self.checked_rows = self
                .checked_rows
                .iter()
                .filter_map(|i| positions.get(i).copied())
                .collect();
            self.error_cursor_buf_idx = self
                .error_cursor_buf_idx
                .and_then(|i| positions.get(&i).copied());
            self.selection = None;
            self.selecting = false;
            if evicted != self.evicted_since_clear {
                self.evicted_since_clear = evicted;
            }
            self.sync_after_backfill(cx);
        }
        Some(token)
    }

    pub fn sync_after_backfill(&mut self, cx: &mut Context<Self>) {
        self.sync_evictions();
        self.rebuild_visible_and_sizes(cx);
        if self.auto_follow {
            self.scroll_handle.scroll_to_bottom();
        }
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.backfill.clear_display();
        self.context_menu = None;
        self.ai_ref_snapshot = None;
        self.visible_indices.clear();
        self.item_sizes = Rc::new(Vec::new());
        self.selection = None;
        self.selecting = false;
        self.checked_rows.clear();
        self.markers.clear();
        self.search_hits.clear();
        self.search_cursor = 0;
        self.error_cursor_buf_idx = None;
        self.unseen_count = 0;
        self.evicted_since_clear = 0;
        self.eviction_baseline = 0;
        self.auto_follow = true;
        cx.emit(LogViewEvent::Cleared);
        cx.notify();
    }

    pub fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.auto_follow = true;
        self.unseen_count = 0;
        self.scroll_handle.scroll_to_bottom();
        cx.notify();
    }

    fn filtering_active(&self) -> bool {
        self.tools_open && self.filter.is_active()
    }

    fn rebuild_visible_and_sizes(&mut self, cx: &App) {
        let previous = std::mem::take(&mut self.visible_indices);
        self.search_hits.clear();
        self.append_visible_rows(0, cx);
        if previous != self.visible_indices {
            self.selection = None;
            self.selecting = false;
        }
    }

    // 实时收发时只解码新增记录，避免启用筛选或搜索后每批都重新扫描整个缓存。
    fn append_visible_rows(&mut self, start: usize, cx: &App) {
        let lines = self.backfill.buffer.lines();
        let filtering = self.filtering_active();
        let searching = self.search_open && !self.search_input.read(cx).value().is_empty();
        for (idx, line) in lines.iter().enumerate().skip(start) {
            if filtering
                && !matches_log(line, &self.filter, || {
                    render_canonical_body(line, &self.options)
                })
            {
                continue;
            }
            if searching
                && self
                    .search
                    .is_match(&render_canonical_body(line, &self.options))
            {
                self.search_hits.push(self.visible_indices.len());
            }
            self.visible_indices.push(idx);
        }
        self.search_cursor = self
            .search_cursor
            .min(self.search_hits.len().saturating_sub(1));
        self.rebuild_item_sizes();
    }

    fn rebuild_item_sizes(&mut self) {
        let line_h = px(self.options.row_height_px());
        let w = self.scroll_handle.bounds().size.width.max(px(640.0));
        let cols = self.hex_cols.max(1);
        let ascii_cols = self.ascii_wrap_cols.max(24);
        let mode = self.options.display_mode;
        let lines = self.backfill.buffer.lines();
        let sizes: Vec<Size<Pixels>> = self
            .visible_indices
            .iter()
            .map(|&buf_idx| {
                let rows = lines
                    .get(buf_idx)
                    .map(|line| {
                        if mode == DisplayMode::Hex && line.omitted_bytes.is_none() {
                            line.raw_bytes().len().div_ceil(cols).max(1)
                        } else {
                            let marker = self.markers.get(&buf_idx).map(String::as_str);
                            let checked = self
                                .selection_mode
                                .then(|| self.checked_rows.contains(&buf_idx));
                            // 快速路径：无标记、无嵌入换行且按最宽 2 列也不会超出当前列宽时直接 1 行
                            if marker.is_none()
                                && line.omitted_bytes.is_none()
                                && !line.ascii_text().contains('\n')
                                && line.raw_bytes().len() * 2 <= ascii_cols
                            {
                                1
                            } else {
                                format_line_subrows(
                                    line,
                                    &self.options,
                                    cols,
                                    ascii_cols,
                                    marker,
                                    checked,
                                )
                                .len()
                                .max(1)
                            }
                        }
                    })
                    .unwrap_or(1);
                size(w, line_h * rows as f32)
            })
            .collect();
        self.item_sizes = Rc::new(sizes);
    }

    fn reset_search(&mut self, cx: &App) {
        self.search_cursor = 0;
        self.search_hits.clear();
        let query = self.search_input.read(cx).value();
        self.search = LogSearch::new(&query, self.search_case_sensitive, self.search_whole_word);
        if !self.search_open || query.is_empty() {
            return;
        }
        let lines = self.backfill.buffer.lines();
        for (vis_idx, &buf_idx) in self.visible_indices.iter().enumerate() {
            if self
                .search
                .is_match(&render_canonical_body(&lines[buf_idx], &self.options))
            {
                self.search_hits.push(vis_idx);
            }
        }
        self.scroll_to_search_cursor();
    }

    fn step_search(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.search_hits.is_empty() {
            return;
        }
        let len = self.search_hits.len() as isize;
        self.search_cursor = (self.search_cursor as isize + delta).rem_euclid(len) as usize;
        self.scroll_to_search_cursor();
        cx.notify();
    }

    fn scroll_to_search_cursor(&mut self) {
        if let Some(hit) = self.search_hits.get(self.search_cursor) {
            self.auto_follow = false;
            self.scroll_handle
                .scroll_to_item(*hit, ScrollStrategy::Center);
        }
    }

    fn step_error(&mut self, delta: isize, cx: &mut Context<Self>) {
        let lines = self.backfill.buffer.lines();
        let err_vis: Vec<(usize, usize)> = self
            .visible_indices
            .iter()
            .enumerate()
            .filter_map(|(vis_idx, &buf_idx)| {
                lines
                    .get(buf_idx)
                    .is_some_and(|l| l.is_error)
                    .then_some((vis_idx, buf_idx))
            })
            .collect();
        if err_vis.is_empty() {
            return;
        }
        let cur_pos = self
            .error_cursor_buf_idx
            .and_then(|target| err_vis.iter().position(|(_, b)| *b == target));
        let next_pos = match cur_pos {
            Some(i) => (i as isize + delta).rem_euclid(err_vis.len() as isize) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    err_vis.len() - 1
                }
            }
        };
        let (vis_idx, buf_idx) = err_vis[next_pos];
        self.error_cursor_buf_idx = Some(buf_idx);
        self.auto_follow = false;
        self.scroll_handle
            .scroll_to_item(vis_idx, ScrollStrategy::Center);
        cx.notify();
    }

    fn add_marker_from_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.marker_input.read(cx).value().to_string();
        let trimmed: String = raw.trim().chars().take(120).collect();
        if trimmed.is_empty() {
            return;
        }
        let target_buf_idx = self
            .checked_rows
            .iter()
            .copied()
            .min()
            .or_else(|| self.backfill.buffer.len().checked_sub(1));
        let Some(buf_idx) = target_buf_idx else {
            return;
        };
        self.markers.insert(buf_idx, trimmed);
        self.selection = None;
        self.selecting = false;
        self.marker_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        cx.emit(LogViewEvent::Success {
            title: "已添加人工标记".into(),
            detail: format!("记录 #{}", buf_idx + 1),
        });
        cx.notify();
    }

    fn build_diagnostic_snippet(&self) -> Result<String, String> {
        let lines = self.backfill.buffer.lines();
        let (rows, scope): (Vec<(usize, &RetainedLogLine)>, &'static str) =
            if !self.checked_rows.is_empty() {
                let range =
                    snippet_range(lines.len(), &self.checked_rows, Some(self.context_lines))?;
                let slice = range.filter_map(|i| lines.get(i).map(|l| (i, l))).collect();
                (slice, "选中记录及前后上下文（含被筛选隐藏的记录）")
            } else {
                let slice = self
                    .visible_indices
                    .iter()
                    .filter_map(|&i| lines.get(i).map(|l| (i, l)))
                    .collect();
                (slice, "当前筛选结果（无额外上下文）")
            };
        if rows.is_empty() {
            return Err("当前没有可导出的记录，请先调整筛选或等待日志。".into());
        }
        let port = self
            .backfill
            .current_state
            .as_ref()
            .filter(|s| s.connected)
            .and_then(|s| s.port.as_deref())
            .or(Some(&self.selected_port));
        let mode = format!(
            "{:?} / {:?}",
            self.options.display_mode, self.options.text_encoding
        )
        .to_ascii_lowercase();
        let captured_at = neoserial_core::util::time_fmt::now_utc_iso();
        let opts = &self.options;
        format_diagnostic_snippet(
            &rows,
            &SnippetFormatParams {
                captured_at: &captured_at,
                port,
                settings: &self.settings_summary,
                mode: &mode,
                scope,
            },
            &self.markers,
            |l| render_canonical_body(l, opts),
        )
    }

    fn handle_copy_snippet(&mut self, cx: &mut Context<Self>) {
        match self.build_diagnostic_snippet() {
            Ok(text) => {
                let bytes = text.len();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                cx.emit(LogViewEvent::Success {
                    title: "日志片段已复制".into(),
                    detail: format!("{bytes} 字节"),
                });
            }
            Err(err) => {
                cx.emit(LogViewEvent::Error {
                    title: "生成日志片段失败".into(),
                    detail: err,
                });
            }
        }
    }

    fn handle_export_snippet(&mut self, cx: &mut Context<Self>) {
        if self.snippet_busy {
            return;
        }
        let text = match self.build_diagnostic_snippet() {
            Ok(t) => t,
            Err(err) => {
                cx.emit(LogViewEvent::Error {
                    title: "导出日志片段失败".into(),
                    detail: err,
                });
                return;
            }
        };
        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        let default_dir = core.paths.default_logs_dir();
        let _ = std::fs::create_dir_all(&default_dir);
        let suggested = format!(
            "neoserial_snippet_{}.txt",
            neoserial_core::util::time_fmt::now_local_compact()
        );
        self.snippet_busy = true;
        cx.notify();
        let rx = crate::host::dialog::save_file_async(crate::host::dialog::SaveFileRequest {
            title: "导出日志诊断片段".into(),
            initial_dir: Some(default_dir),
            default_name: Some(suggested),
            default_ext: Some("txt".into()),
            filters: vec![
                crate::host::dialog::FileFilter::new("文本文件 (*.txt)", "*.txt"),
                crate::host::dialog::FileFilter::new("所有文件 (*.*)", "*.*"),
            ],
        });
        cx.spawn(async move |this, cx| {
            let picked = rx.recv().await.ok().and_then(|r| r.ok()).flatten();
            let Some(path) = picked else {
                let _ = this.update(cx, |v, cx| {
                    v.snippet_busy = false;
                    cx.notify();
                });
                return;
            };
            let path_str = path.to_string_lossy().to_string();
            let res = core
                .runtime
                .spawn(neoserial_core::services::logging::export_log_snippet(
                    path_str.clone(),
                    text,
                ))
                .await
                .unwrap_or_else(|e| Err(format!("导出片段任务异常: {e}")));
            let _ = this.update(cx, |v, cx| {
                v.snippet_busy = false;
                match res {
                    Ok(()) => cx.emit(LogViewEvent::Success {
                        title: "日志片段已导出".into(),
                        detail: path_str,
                    }),
                    Err(err) => cx.emit(LogViewEvent::Error {
                        title: "导出日志片段失败".into(),
                        detail: err,
                    }),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 右键打开瞬间快照 AI 引用（含连接身份、区间合并与边界定位器）。
    fn snapshot_ai_ref_from_selection(&self) -> Result<AiLogRef, String> {
        let lines = self.backfill.buffer.lines();
        let active_port = self
            .backfill
            .current_state
            .as_ref()
            .filter(|s| s.connected)
            .and_then(|s| s.port.as_deref());
        let active_conn_id = self
            .backfill
            .current_state
            .as_ref()
            .filter(|s| s.connected)
            .and_then(|s| s.conn_id.as_deref());

        let mut selected_buf_indices: Vec<usize> = Vec::new();
        let mut partial_map: HashMap<usize, PartialLogContent> = HashMap::new();

        if let Some(sel) = self.selection.filter(|s| !s.is_empty()) {
            let (s, e) = sel.normalized();
            let Some(visible) = self.visible_indices.get(s.row_idx..=e.row_idx) else {
                return Err("选区已失效，请重新选择".into());
            };
            for (offset, &buf_idx) in visible.iter().enumerate() {
                let vis_idx = s.row_idx + offset;
                if vis_idx == e.row_idx && e.sub_row == 0 && e.byte_offset == 0 {
                    break;
                }
                selected_buf_indices.push(buf_idx);
                if vis_idx == s.row_idx || vis_idx == e.row_idx {
                    let is_hex = self.options.display_mode == DisplayMode::Hex
                        && lines[buf_idx].omitted_bytes.is_none();
                    let subrows = format_line_subrows(
                        &lines[buf_idx],
                        &self.options,
                        self.hex_cols,
                        self.ascii_wrap_cols,
                        self.markers.get(&buf_idx).map(String::as_str),
                        self.selection_mode
                            .then(|| self.checked_rows.contains(&buf_idx)),
                    );
                    if let Some(part) = partial_selection(sel, vis_idx, &subrows, is_hex) {
                        partial_map.insert(buf_idx, part);
                    }
                }
            }
        } else if !self.checked_rows.is_empty() {
            selected_buf_indices.extend(self.checked_rows.iter().copied());
        }

        let indexed: Vec<(usize, &RetainedLogLine)> = selected_buf_indices
            .into_iter()
            .filter_map(|i| lines.get(i).map(|l| (i, l)))
            .collect();
        let line_refs: Vec<&RetainedLogLine> = indexed.iter().map(|(_, l)| *l).collect();
        let hist = resolve_ai_log_selection(&line_refs, active_port, active_conn_id)?;
        let mode = self.options.ai_log_mode();
        let cols = self.hex_cols;
        Ok(snapshot_ai_log_ref(
            hist,
            &indexed,
            mode,
            &self.markers,
            |buf_idx, line| {
                partial_map
                    .get(&buf_idx)
                    .and_then(|part| log_locator(line, mode, part, cols))
            },
        ))
    }

    fn handle_copy_ai_ref(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.ai_ref_snapshot.clone() else {
            return;
        };
        let ai_ref = match snapshot {
            Ok(r) => r,
            Err(reason) => {
                cx.emit(LogViewEvent::Error {
                    title: "无法复制 AI 引用".into(),
                    detail: reason,
                });
                return;
            }
        };

        let core = Arc::clone(&cx.global::<GlobalAppHub>().0.read(cx).core);
        match neoserial_core::services::connection::validate_ai_log_ref(
            &core,
            &ai_ref.history.port,
            &ai_ref.history.conn_id,
            ai_ref.history.min_seq,
            ai_ref.history.max_seq,
        ) {
            Ok(validation) if validation.ok => {
                let text = format_ai_log_ref(&ai_ref);
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                cx.emit(LogViewEvent::Success {
                    title: "AI 引用已复制".into(),
                    detail: format!(
                        "{} · seq {}-{}",
                        ai_ref.history.port, ai_ref.history.min_seq, ai_ref.history.max_seq
                    ),
                });
            }
            Ok(validation) => {
                cx.emit(LogViewEvent::Error {
                    title: "无法复制 AI 引用".into(),
                    detail: validation
                        .error
                        .unwrap_or_else(|| "所选日志引用已失效，请改用普通复制".into()),
                });
            }
            Err(err) => {
                cx.emit(LogViewEvent::Error {
                    title: "校验 AI 引用失败".into(),
                    detail: err,
                });
            }
        }
    }

    fn extract_single_line_selection(&self) -> Option<String> {
        let sel = self.selection.filter(|s| !s.is_empty())?;
        let (s, e) = sel.normalized();
        if s.row_idx != e.row_idx || s.sub_row != e.sub_row {
            return None;
        }
        let buf_idx = *self.visible_indices.get(s.row_idx)?;
        let line = self.backfill.buffer.lines().get(buf_idx)?;
        let subrows = format_line_subrows(
            line,
            &self.options,
            self.hex_cols,
            self.ascii_wrap_cols,
            self.markers.get(&buf_idx).map(String::as_str),
            self.selection_mode
                .then(|| self.checked_rows.contains(&buf_idx)),
        );
        let (full, _, _) = subrows.get(s.sub_row)?;
        let r = sel.subrow_range(s.row_idx, s.sub_row, full)?;
        let text = full[r].trim().to_string();
        (!text.is_empty() && text.len() <= 200).then_some(text)
    }

    pub fn copy_selection(&mut self, cx: &mut Context<Self>) -> usize {
        let Some(sel) = self.selection.filter(|s| !s.is_empty()) else {
            return 0;
        };
        let lines = self.backfill.buffer.lines();
        if self.visible_indices.is_empty() {
            return 0;
        }
        let (start, end) = sel.normalized();
        let last_vis = end
            .row_idx
            .min(self.visible_indices.len().saturating_sub(1));
        if start.row_idx > last_vis {
            return 0;
        }

        let mut selected_rows = Vec::with_capacity(last_vis - start.row_idx + 1);
        for vis_idx in start.row_idx..=last_vis {
            let buf_idx = self.visible_indices[vis_idx];
            let Some(line) = lines.get(buf_idx) else {
                continue;
            };
            let is_hex =
                self.options.display_mode == DisplayMode::Hex && line.omitted_bytes.is_none();
            let subrows = format_line_subrows(
                line,
                &self.options,
                self.hex_cols,
                self.ascii_wrap_cols,
                self.markers.get(&buf_idx).map(String::as_str),
                self.selection_mode
                    .then(|| self.checked_rows.contains(&buf_idx)),
            );
            let mut meta_parts = Vec::new();
            let mut content_parts = Vec::new();
            for (sub_idx, (full, meta_len, body_start)) in subrows.iter().enumerate() {
                let range = sel.subrow_range(vis_idx, sub_idx, full);
                let Some(r) = range else {
                    if (vis_idx, sub_idx) > (start.row_idx, start.sub_row)
                        && (vis_idx, sub_idx) < (end.row_idx, end.sub_row)
                    {
                        if sub_idx == 0 && *meta_len > 0 {
                            meta_parts.push(full[..*meta_len].to_string());
                        }
                        if full.len() > *body_start {
                            content_parts.push(full[*body_start..].to_string());
                        }
                    }
                    continue;
                };
                if sub_idx == 0 && r.start < *meta_len {
                    let m_end = r.end.min(*meta_len);
                    let m_slice = full[r.start..m_end].trim();
                    if !m_slice.is_empty() {
                        meta_parts.push(m_slice.to_string());
                    }
                }
                if r.end > *body_start {
                    let b_start = r.start.max(*body_start);
                    if b_start < r.end {
                        content_parts.push(full[b_start..r.end].to_string());
                    }
                }
            }
            if !meta_parts.is_empty() || !content_parts.is_empty() {
                selected_rows.push(SelectedLogRow {
                    row_id: buf_idx,
                    meta_parts,
                    content_parts: if content_parts.len() > 1 {
                        vec![content_parts.join(if is_hex { "\n" } else { "" })]
                    } else {
                        content_parts
                    },
                });
            }
        }

        let formatted = format_selected_log_text(&selected_rows);
        let bytes = formatted.len();
        if bytes > 0 {
            cx.write_to_clipboard(ClipboardItem::new_string(formatted));
            cx.emit(LogViewEvent::Copied {
                lines: selected_rows.len(),
                bytes,
            });
        }
        bytes
    }

    fn shift_indices_after_evict(&mut self, dropped: usize) {
        let hidden = self.visible_indices.partition_point(|&idx| idx < dropped);
        self.visible_indices.drain(..hidden);
        for idx in &mut self.visible_indices {
            *idx -= dropped;
        }
        let lost_hits = self.search_hits.partition_point(|&hit| hit < hidden);
        self.search_hits.drain(..lost_hits);
        self.search_cursor = self.search_cursor.saturating_sub(lost_hits);
        for hit in &mut self.search_hits {
            *hit -= hidden;
        }
        if let Some(sel) = &mut self.selection {
            if sel.anchor.row_idx < hidden || sel.head.row_idx < hidden {
                self.selection = None;
                self.selecting = false;
            } else {
                sel.anchor.row_idx -= hidden;
                sel.head.row_idx -= hidden;
            }
        }
        self.checked_rows = self
            .checked_rows
            .iter()
            .filter_map(|&idx| idx.checked_sub(dropped))
            .collect();
        self.markers = self
            .markers
            .drain()
            .filter_map(|(idx, text)| idx.checked_sub(dropped).map(|n| (n, text)))
            .collect();
        self.error_cursor_buf_idx = self
            .error_cursor_buf_idx
            .and_then(|i| i.checked_sub(dropped));
    }

    fn build_font(&self, cx: &App) -> Font {
        Font {
            family: resolve_installed_mono_font(&self.options.font_family, cx),
            features: Default::default(),
            fallbacks: Some(FontFallbacks::from_fonts(vec![self
                .options
                .cjk_font_family
                .clone()])),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        }
    }

    fn hit_test(&self, pos: Point<Pixels>) -> Option<(LogSelPos, String)> {
        let rows = self.hit_registry.borrow();
        if rows.is_empty() {
            return None;
        }
        let target = rows
            .iter()
            .find(|r| pos.y >= r.bounds.top() && pos.y <= r.bounds.bottom())
            .or_else(|| {
                if pos.y < rows.first()?.bounds.top() {
                    rows.first()
                } else {
                    rows.last()
                }
            })?;
        let local_x = (pos.x - target.text_origin_x).max(px(0.0));
        let local_byte = target.shaped.closest_index_for_x(local_x);
        let byte_offset = clamp_utf8_boundary(
            &target.text,
            (target.meta_byte_offset + local_byte).min(target.text.len()),
        );
        Some((
            LogSelPos {
                row_idx: target.visible_idx,
                sub_row: target.sub_row,
                byte_offset,
            },
            target.text.clone(),
        ))
    }

    fn check_scroll_follow(&mut self) {
        if !self.options.pause_follow_on_scroll {
            return;
        }
        let offset_y = self.scroll_handle.offset().y;
        let max_scroll_y = (self.scroll_handle.content_size().height
            - self.scroll_handle.bounds().size.height)
            .max(px(0.0));
        let dist = (max_scroll_y + offset_y).max(px(0.0));
        if dist > px(self.options.row_height_px() * 1.5) {
            self.auto_follow = false;
        } else if !self.auto_follow && dist <= px(4.0) {
            self.auto_follow = true;
            self.unseen_count = 0;
        }
    }
}

impl Focusable for SerialLogView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SerialLogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        let bg_data = p.background_data;
        let bg_elev = p.background_elevated;
        let bg_deep = p.background_deep;
        let bg_input = p.background_input;
        let border = p.border;
        let border_strong = p.border_strong;
        let fg = p.foreground;
        let muted = p.muted_foreground;
        let primary = p.primary;
        let primary_fg = p.primary_foreground;
        let rx_color = p.rx;
        let tx_color = p.tx;
        let err_color = p.error;
        let err_bg = p.danger_overlay;
        let checked_bg = primary.alpha(if p.is_dark { 0.18 } else { 0.10 });
        let sel_bg = primary.alpha(if p.is_dark { 0.34 } else { 0.24 });
        let search_hit_bg = p.search_hit;
        let search_hit_active_bg = p.search_hit_active;
        let search_mark_bg = p.search_mark;
        let radius_sm = px(p.radius_sm);

        let font = self.build_font(cx);
        let font_size = px(self.options.font_size);
        let row_h = px(self.options.row_height_px());

        let font_id = window.text_system().resolve_font(&font);
        let cw = f32::from(window.text_system().layout_width(font_id, font_size, '0'));
        if cw > 1.0 {
            self.measured_char_w = cw;
        }
        let vp_w = f32::from(self.scroll_handle.bounds().size.width);
        if vp_w > 100.0 {
            let meta_chars = (if self.selection_mode { 4 } else { 0 })
                + (if self.options.show_line_index { 7 } else { 0 })
                + (if self.options.show_dir_tag {
                    if self.options.dir_label_full {
                        6
                    } else {
                        5
                    }
                } else {
                    0
                })
                + (if self.options.show_timestamp { 13 } else { 0 });
            let cols = compute_hex_cols(vp_w, self.measured_char_w, meta_chars);
            let ascii_cols = compute_ascii_wrap_cols(vp_w, self.measured_char_w, meta_chars);
            let mut relayout = false;
            if cols != self.hex_cols {
                self.hex_cols = cols;
                if self.options.display_mode == DisplayMode::Hex {
                    relayout = true;
                }
            }
            if ascii_cols != self.ascii_wrap_cols {
                self.ascii_wrap_cols = ascii_cols;
                if self.options.display_mode == DisplayMode::Ascii {
                    relayout = true;
                }
            }
            if relayout {
                self.rebuild_item_sizes();
                self.selection = None;
                self.selecting = false;
            }
        }

        self.hit_registry.borrow_mut().clear();

        let opts = self.options.clone();
        let hex_cols = self.hex_cols;
        let ascii_cols = self.ascii_wrap_cols;
        let selection = self.selection;
        let hit_registry = self.hit_registry.clone();
        let is_empty = self.visible_indices.is_empty();
        let total_retained = self.backfill.buffer.len();
        let visible_len = self.visible_indices.len();
        let has_errors = self.visible_indices.iter().any(|&idx| {
            self.backfill
                .buffer
                .lines()
                .get(idx)
                .is_some_and(|l| l.is_error)
        });
        let elapsed = if self.checked_rows.len() == 2 {
            let lines = self.backfill.buffer.lines();
            lines
                .get(self.checked_rows[0])
                .zip(lines.get(self.checked_rows[1]))
                .map(|(a, b)| elapsed_milliseconds(a, b))
        } else {
            None
        };
        let active_search_vis = self.search_hits.get(self.search_cursor).copied();
        let active_err_buf = self.error_cursor_buf_idx;

        let evicted_n = self
            .evicted_since_clear
            .saturating_sub(self.eviction_baseline);
        let show_eviction = evicted_n > 0;
        let show_jump = !self.auto_follow && !is_empty;
        let unseen = self.unseen_count;
        let has_sel = selection.is_some_and(|s| !s.is_empty());
        let menu_state = self.context_menu.clone();
        let search_open = self.search_open;
        let tools_open = self.tools_open;
        let hit_count = self.search_hits.len();
        let hit_label = if hit_count == 0 {
            "0 / 0".to_string()
        } else {
            format!("{} / {}", self.search_cursor + 1, hit_count)
        };

        let view = cx.entity().clone();
        let char_w = self.measured_char_w;
        let list_elem = v_virtual_list(
            view,
            "serial-log-virtual-list",
            self.item_sizes.clone(),
            move |this: &mut Self, visible: Range<usize>, _window, _cx| {
                visible
                    .filter_map(|vis_idx| {
                        let buf_idx = *this.visible_indices.get(vis_idx)?;
                        let line = this.backfill.buffer.lines().get(buf_idx)?;
                        let is_checked = this.checked_rows.contains(&buf_idx);
                        let checked_opt = this.selection_mode.then_some(is_checked);
                        let marker = this.markers.get(&buf_idx).map(String::as_str);
                        let subrows = format_line_subrows(
                            line,
                            &opts,
                            hex_cols,
                            ascii_cols,
                            marker,
                            checked_opt,
                        );
                        let dir_color = match line.dir {
                            Dir::Rx => rx_color,
                            Dir::Tx => tx_color,
                        };
                        let dir_badge =
                            opts.show_dir_tag
                                .then_some(match (line.dir, opts.dir_label_full) {
                                    (Dir::Rx, false) => "Rx",
                                    (Dir::Tx, false) => "Tx",
                                    (Dir::Rx, true) => "接收",
                                    (Dir::Tx, true) => "发送",
                                });
                        let meta = RowMetaVisual {
                            checked: checked_opt,
                            line_index: (opts.show_line_index && line.line_index > 0)
                                .then_some(line.line_index),
                            dir_badge,
                            dir_label_full: opts.dir_label_full,
                            timestamp: (opts.show_timestamp && !line.ts.is_empty())
                                .then(|| line.ts.clone()),
                            marker: marker.map(str::to_owned),
                        };
                        let content_color = if line.is_error { err_color } else { fg };

                        let mut search_marks = Vec::new();
                        if this.search_hits.binary_search(&vis_idx).is_ok() {
                            let body = render_canonical_body(line, &opts);
                            let hits = this.search.ranges(&body);
                            if opts.display_mode == DisplayMode::Hex && line.omitted_bytes.is_none()
                            {
                                for (sub, r) in
                                    hex_search_marks(&hits, line.raw_bytes().len(), hex_cols)
                                {
                                    if let Some((text, _, start)) = subrows.get(sub) {
                                        let end = (start + r.end).min(text.len());
                                        if start + r.start < end {
                                            search_marks.push((sub, start + r.start..end));
                                        }
                                    }
                                }
                            } else {
                                // 软折行 ASCII：将原文命中区间精确映射到对应的可视子行
                                let mut sub_offset = 0usize;
                                for (sub, (text, _, start)) in subrows.iter().enumerate() {
                                    let seg_len = text.len().saturating_sub(*start);
                                    let seg_end = sub_offset + seg_len;
                                    for h in &hits {
                                        let lo = h.start.max(sub_offset);
                                        let hi = h.end.min(seg_end);
                                        if lo < hi {
                                            search_marks.push((
                                                sub,
                                                (start + (lo - sub_offset))
                                                    ..(start + (hi - sub_offset)),
                                            ));
                                        }
                                    }
                                    sub_offset = seg_end;
                                }
                            }
                        }
                        let row_tint = if active_search_vis == Some(vis_idx)
                            || active_err_buf == Some(buf_idx)
                        {
                            Some(search_hit_active_bg)
                        } else if !search_marks.is_empty() {
                            Some(search_hit_bg)
                        } else {
                            None
                        };

                        Some(SerialLogRowElement {
                            visible_idx: vis_idx,
                            subrows,
                            meta,
                            char_w,
                            is_error: line.is_error,
                            is_checked,
                            row_tint,
                            search_marks,
                            search_mark_bg,
                            font: font.clone(),
                            font_size,
                            line_height: row_h,
                            meta_color: muted,
                            dir_color,
                            border_color: border,
                            border_strong,
                            input_bg: bg_input,
                            primary_color: primary,
                            primary_fg,
                            marker_bg: bg_elev,
                            content_color,
                            error_bg: err_bg,
                            checked_bg,
                            selection,
                            selection_bg: sel_bg,
                            hit_registry: hit_registry.clone(),
                        })
                    })
                    .collect::<Vec<_>>()
            },
        )
        .track_scroll(&self.scroll_handle)
        .size_full();

        div()
            .id("serial-log-shell")
            .flex_1()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(bg_data)
            // 对齐 LogView.svelte：仅在设置开启「显示日志工具条」时显示顶部紧凑筛选/跟随条
            .when(self.options.show_log_tools, |shell| {
                let pal = &NeoThemeState::global(cx).palette;
                let filtering = self.filtering_active();
                let count_label = if filtering {
                    format!("显示 {visible_len} / {total_retained} 条")
                } else {
                    format!("{total_retained} 条")
                };
                let follow = self.auto_follow;
                let dot_col = if follow { pal.rx } else { muted.alpha(0.45) };
                shell.child(
                    div()
                        .id("log-top-tools-bar")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2p5()
                        .px_4()
                        .py(px(5.0))
                        .border_b_1()
                        .border_color(border)
                        .bg(bg_elev)
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(crate::components::neo_ui::tool_btn(
                            "log-tools-toggle",
                            if tools_open { "收起工具" } else { "筛选 / 工具" },
                            Some("icons/funnel.svg"),
                            pal,
                            tools_open,
                            false,
                            false,
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.toggle_tools(cx);
                            }),
                        ))
                        .child(count_label)
                        .when(self.paused, |r| r.child("已暂停显示"))
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("log-follow-toggle")
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1p5()
                                .h(px(24.0))
                                .px(px(9.0))
                                .rounded(px(5.0))
                                .bg(pal.foreground.alpha(0.06))
                                .text_size(px(12.0))
                                .text_color(pal.foreground_secondary)
                                .cursor(CursorStyle::PointingHand)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        if this.auto_follow {
                                            this.auto_follow = false;
                                            cx.notify();
                                        } else {
                                            this.jump_to_latest(cx);
                                        }
                                    }),
                                )
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded(px(3.0))
                                        .bg(dot_col),
                                )
                                .child(if follow { "跟随中" } else { "已停止跟随" }),
                        ),
                )
            })
            // M04 顶部搜索栏 (Ctrl+F)
            .when(search_open, |shell| {
                let pal = NeoThemeState::global(cx).palette.clone();
                shell.child(
                    div()
                        .id("log-search-bar")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .px_4()
                        .py_1p5()
                        .border_b_1()
                        .border_color(border)
                        .bg(bg_elev)
                        .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                            if ev.keystroke.key == "escape" {
                                this.close_search(window, cx);
                                cx.stop_propagation();
                            } else if ev.keystroke.key.eq_ignore_ascii_case("f3") {
                                this.step_search(if ev.keystroke.modifiers.shift { -1 } else { 1 }, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child({
                            let st = self.search_input.clone();
                            div()
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                        let fh = st.read(cx).focus_handle(cx);
                                        window.focus(&fh, cx);
                                        this.context_menu_input = Some(st.clone());
                                        this.context_menu = Some(ContextMenuState {
                                            anchor: ev.position,
                                            items: input_edit_menu_items(&st, cx),
                                        });
                                        cx.stop_propagation();
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    Input::new(&self.search_input)
                                        .small()
                                        .h(px(28.0))
                                        .w(px(260.0))
                                        .text_size(px(12.0))
                                        .bg(bg_input)
                                        .border_color(border),
                                )
                        })
                        .child(crate::components::neo_ui::tool_btn(
                            "search-case",
                            "Aa",
                            None,
                            &pal,
                            self.search_case_sensitive,
                            false,
                            false,
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.search_case_sensitive = !this.search_case_sensitive;
                                this.reset_search(cx);
                                cx.notify();
                            }),
                        ))
                        .child(crate::components::neo_ui::tool_btn(
                            "search-word",
                            "W",
                            None,
                            &pal,
                            self.search_whole_word,
                            false,
                            false,
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.search_whole_word = !this.search_whole_word;
                                this.reset_search(cx);
                                cx.notify();
                            }),
                        ))
                        .child(
                            div()
                                .min_w(px(48.0))
                                .text_center()
                                .text_size(px(12.0))
                                .text_color(muted)
                                .child(hit_label),
                        )
                        .child(crate::components::neo_ui::tool_btn(
                            "search-prev",
                            "↑",
                            None,
                            &pal,
                            false,
                            false,
                            hit_count == 0,
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.step_search(-1, cx);
                            }),
                        ))
                        .child(crate::components::neo_ui::tool_btn(
                            "search-next",
                            "↓",
                            None,
                            &pal,
                            false,
                            false,
                            hit_count == 0,
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.step_search(1, cx);
                            }),
                        ))
                        .child(crate::components::neo_ui::tool_btn(
                            "search-close",
                            "×",
                            None,
                            &pal,
                            false,
                            false,
                            false,
                            false,
                            cx.listener(|this, _, window, cx| {
                                this.close_search(window, cx);
                            }),
                        )),
                )
            })
            // M04 日志筛选与诊断工具条（1:1 对齐 LogToolbar.svelte：四行清晰分组 + 28px 浅底胶囊 + 纸白 28px 输入框）
            .when(tools_open, |shell| {
                let pal = NeoThemeState::global(cx).palette.clone();
                let dir = self.filter.direction;
                let err_only = self.filter.errors_only;
                let sel_mode = self.selection_mode;
                let checked_cnt = self.checked_rows.len();
                let ctx_val = self.context_lines;
                let marker_has_text = !self.marker_input.read(cx).value().trim().is_empty();
                let wrap_input = |st: Entity<InputState>, input_el: Input, flex_fill: bool| {
                    let st_click = st.clone();
                    let d = div()
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                let fh = st_click.read(cx).focus_handle(cx);
                                window.focus(&fh, cx);
                                this.context_menu_input = Some(st_click.clone());
                                this.context_menu = Some(ContextMenuState {
                                    anchor: ev.position,
                                    items: input_edit_menu_items(&st_click, cx),
                                });
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .child(input_el);
                    if flex_fill {
                        d.flex_1().min_w(px(140.0))
                    } else {
                        d
                    }
                };

                shell.child(
                    div()
                        .id("log-diagnostics-toolbar")
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(border)
                        .bg(bg_elev)
                        .text_size(px(12.0))
                        .text_color(muted)
                        // 行 1：方向筛选 + 仅错误 + 包含/排除关键词 + 重置筛选
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(crate::components::neo_ui::tool_btn(
                                            "flt-all",
                                            "全部",
                                            None,
                                            &pal,
                                            dir == FilterDirection::All,
                                            false,
                                            false,
                                            false,
                                            cx.listener(|this, _, _, cx| {
                                                this.filter.direction = FilterDirection::All;
                                                this.rebuild_visible_and_sizes(cx);
                                                cx.notify();
                                            }),
                                        ))
                                        .child(crate::components::neo_ui::tool_btn(
                                            "flt-rx",
                                            "仅接收",
                                            None,
                                            &pal,
                                            dir == FilterDirection::Rx,
                                            false,
                                            false,
                                            false,
                                            cx.listener(|this, _, _, cx| {
                                                this.filter.direction = FilterDirection::Rx;
                                                this.rebuild_visible_and_sizes(cx);
                                                cx.notify();
                                            }),
                                        ))
                                        .child(crate::components::neo_ui::tool_btn(
                                            "flt-tx",
                                            "仅发送",
                                            None,
                                            &pal,
                                            dir == FilterDirection::Tx,
                                            false,
                                            false,
                                            false,
                                            cx.listener(|this, _, _, cx| {
                                                this.filter.direction = FilterDirection::Tx;
                                                this.rebuild_visible_and_sizes(cx);
                                                cx.notify();
                                            }),
                                        )),
                                )
                                .child(
                                    div()
                                        .id("flt-err")
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .flex_shrink_0()
                                        .cursor(CursorStyle::PointingHand)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.filter.errors_only = !this.filter.errors_only;
                                                this.rebuild_visible_and_sizes(cx);
                                                cx.notify();
                                            }),
                                        )
                                        .child(crate::components::neo_ui::neo_checkbox(
                                            "flt-err-cb",
                                            err_only,
                                            false,
                                            &pal,
                                            cx.listener(|this, _, _, cx| {
                                                this.filter.errors_only = !this.filter.errors_only;
                                                this.rebuild_visible_and_sizes(cx);
                                                cx.notify();
                                            }),
                                        ))
                                        .child(
                                            div()
                                                .text_color(if err_only { err_color } else { muted })
                                                .child("仅错误"),
                                        ),
                                )
                                .child(wrap_input(
                                    self.include_input.clone(),
                                    Input::new(&self.include_input)
                                        .small()
                                        .h(px(28.0))
                                        .w(px(172.0))
                                        .text_size(px(12.0))
                                        .bg(bg_input)
                                        .border_color(border),
                                    false,
                                ))
                                .child(wrap_input(
                                    self.exclude_input.clone(),
                                    Input::new(&self.exclude_input)
                                        .small()
                                        .h(px(28.0))
                                        .w(px(124.0))
                                        .text_size(px(12.0))
                                        .bg(bg_input)
                                        .border_color(border),
                                    false,
                                ))
                                .child(crate::components::neo_ui::tool_btn(
                                    "flt-reset",
                                    "重置筛选",
                                    None,
                                    &pal,
                                    false,
                                    false,
                                    false,
                                    false,
                                    cx.listener(|this, _, window, cx| {
                                        this.filter = LogFilter::default();
                                        this.include_input
                                            .update(cx, |s, cx| s.set_value("", window, cx));
                                        this.exclude_input
                                            .update(cx, |s, cx| s.set_value("", window, cx));
                                        this.rebuild_visible_and_sizes(cx);
                                        cx.notify();
                                    }),
                                )),
                        )
                        // 行 2：错误跳转 + 双行复选与时间差
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.0))
                                .child(crate::components::neo_ui::tool_btn(
                                    "diag-prev-err",
                                    "上个错误",
                                    None,
                                    &pal,
                                    false,
                                    false,
                                    !has_errors,
                                    false,
                                    cx.listener(|this, _, _, cx| {
                                        this.step_error(-1, cx);
                                    }),
                                ))
                                .child(crate::components::neo_ui::tool_btn(
                                    "diag-next-err",
                                    "下个错误",
                                    None,
                                    &pal,
                                    false,
                                    false,
                                    !has_errors,
                                    false,
                                    cx.listener(|this, _, _, cx| {
                                        this.step_error(1, cx);
                                    }),
                                ))
                                .child(
                                    div()
                                        .id("diag-sel-mode")
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .flex_shrink_0()
                                        .cursor(CursorStyle::PointingHand)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.selection_mode = !this.selection_mode;
                                                if !this.selection_mode {
                                                    this.checked_rows.clear();
                                                }
                                                this.selection = None;
                                                this.selecting = false;
                                                cx.notify();
                                            }),
                                        )
                                        .child(crate::components::neo_ui::neo_checkbox(
                                            "diag-sel-mode-cb",
                                            sel_mode,
                                            false,
                                            &pal,
                                            cx.listener(|this, _, _, cx| {
                                                this.selection_mode = !this.selection_mode;
                                                if !this.selection_mode {
                                                    this.checked_rows.clear();
                                                }
                                                this.selection = None;
                                                this.selecting = false;
                                                cx.notify();
                                            }),
                                        ))
                                        .child(
                                            div()
                                                .text_color(if sel_mode { fg } else { muted })
                                                .child("选择记录（最多两条）"),
                                        ),
                                )
                                .when(checked_cnt > 0, |row| {
                                    row.child(div().child(format!("已选 {checked_cnt} 条"))).child(
                                        crate::components::neo_ui::tool_btn(
                                            "diag-sel-clear",
                                            "取消选择",
                                            None,
                                            &pal,
                                            false,
                                            false,
                                            false,
                                            false,
                                            cx.listener(|this, _, _, cx| {
                                                this.checked_rows.clear();
                                                this.selection = None;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                })
                                .when_some(elapsed, |row, diff_opt| {
                                    let text = match diff_opt {
                                        Some(ms) => format!("时间差：{ms} ms"),
                                        None => "时间差：时间戳缺失".to_string(),
                                    };
                                    row.child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded(px(4.0))
                                            .bg(bg_deep)
                                            .text_size(px(11.5))
                                            .text_color(primary)
                                            .child(text),
                                    )
                                }),
                        )
                        // 行 3：人工标记
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(wrap_input(
                                    self.marker_input.clone(),
                                    Input::new(&self.marker_input)
                                        .small()
                                        .h(px(28.0))
                                        .w_full()
                                        .text_size(px(12.0))
                                        .bg(bg_input)
                                        .border_color(border),
                                    true,
                                ))
                                .child(crate::components::neo_ui::tool_btn(
                                    "diag-add-mark",
                                    "添加标记",
                                    None,
                                    &pal,
                                    false,
                                    false,
                                    total_retained == 0 || !marker_has_text,
                                    false,
                                    cx.listener(|this, _, window, cx| {
                                        this.add_marker_from_input(window, cx);
                                    }),
                                )),
                        )
                        // 行 4：上下文行数 + 片段导出
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.0))
                                .child("前后各")
                                .child(crate::components::neo_ui::tool_btn(
                                    "diag-ctx-cycle",
                                    format!("{ctx_val}"),
                                    None,
                                    &pal,
                                    false,
                                    false,
                                    false,
                                    false,
                                    cx.listener(|this, _, _, cx| {
                                        this.context_lines = match this.context_lines {
                                            0 => 10,
                                            10 => 50,
                                            50 => 200,
                                            200 => 1000,
                                            _ => 0,
                                        };
                                        cx.notify();
                                    }),
                                ))
                                .child("条上下文")
                                .child(crate::components::neo_ui::tool_btn(
                                    "diag-copy-snip",
                                    "复制片段",
                                    None,
                                    &pal,
                                    false,
                                    false,
                                    is_empty && checked_cnt == 0,
                                    false,
                                    cx.listener(|this, _, _, cx| {
                                        this.handle_copy_snippet(cx);
                                    }),
                                ))
                                .child(crate::components::neo_ui::tool_btn(
                                    "diag-save-snip",
                                    if self.snippet_busy { "处理中…" } else { "导出 TXT" },
                                    None,
                                    &pal,
                                    false,
                                    false,
                                    (is_empty && checked_cnt == 0) || self.snippet_busy,
                                    false,
                                    cx.listener(|this, _, _, cx| {
                                        this.handle_export_snippet(cx);
                                    }),
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(muted)
                                        .child(if checked_cnt > 0 {
                                            "选中范围含原始上下文（含被筛选隐藏的记录）"
                                        } else {
                                            "未选择时导出当前筛选结果"
                                        }),
                                ),
                        ),
                )
            })
            // 日志主画布区
            .child(
                div()
                    .id("serial-log-view")
                    .track_focus(&self.focus_handle)
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .overflow_hidden()
                    .cursor(CursorStyle::IBeam)
                    .on_scroll(cx.listener(|this, _ev, _window, cx| {
                        this.check_scroll_follow();
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            this.context_menu = None;
                            window.focus(&this.focus_handle, cx);
                            if let Some((pos, text)) = this.hit_test(ev.position) {
                                // 诊断选记录模式下，单击行首区域切换复选（最多 2 条）
                                let vp_left = this.scroll_handle.bounds().left();
                                if this.selection_mode
                                    && ev.click_count == 1
                                    && ev.position.x <= vp_left + px(34.0)
                                {
                                    if let Some(&buf_idx) = this.visible_indices.get(pos.row_idx) {
                                        if let Some(p) =
                                            this.checked_rows.iter().position(|&i| i == buf_idx)
                                        {
                                            this.checked_rows.remove(p);
                                        } else {
                                            if this.checked_rows.len() >= 2 {
                                                cx.emit(LogViewEvent::Error {
                                                    title: "最多选择两条记录".into(),
                                                    detail: "请先取消一条选择，再选择新的记录。".into(),
                                                });
                                                return;
                                            }
                                            this.checked_rows.push(buf_idx);
                                        }
                                        this.selection = None;
                                        this.selecting = false;
                                        cx.notify();
                                        return;
                                    }
                                }

                                if ev.click_count >= 3 {
                                    this.selection = Some(LogSelection {
                                        anchor: LogSelPos { byte_offset: 0, ..pos },
                                        head: LogSelPos {
                                            byte_offset: text.len(),
                                            ..pos
                                        },
                                    });
                                    this.selecting = false;
                                } else if ev.click_count == 2 {
                                    let r = word_bounds_at(&text, pos.byte_offset);
                                    this.selection = Some(LogSelection {
                                        anchor: LogSelPos {
                                            byte_offset: r.start,
                                            ..pos
                                        },
                                        head: LogSelPos {
                                            byte_offset: r.end,
                                            ..pos
                                        },
                                    });
                                    this.selecting = false;
                                } else if ev.modifiers.shift {
                                    let anchor = this.selection.map(|s| s.anchor).unwrap_or(pos);
                                    this.selection = Some(LogSelection { anchor, head: pos });
                                    this.selecting = true;
                                } else {
                                    this.selection = Some(LogSelection { anchor: pos, head: pos });
                                    this.selecting = true;
                                }
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                            // 右键打开瞬间快照 AI 引用坐标与定位器；不可用时直接置灰并给出原因
                            let ai_snap = this.snapshot_ai_ref_from_selection();
                            let (ai_label, ai_disabled) = match &ai_snap {
                                Ok(r) if r.history.whole_range => (
                                    format!(
                                        "复制整个区间的 AI 引用（已选 {}/{}）",
                                        r.history.selected_count, r.history.span
                                    ),
                                    false,
                                ),
                                Ok(_) => ("复制 AI 引用".to_string(), false),
                                Err(reason) => {
                                    let brief: String = reason.chars().take(18).collect();
                                    let suffix = if reason.chars().count() > 18 {
                                        "…"
                                    } else {
                                        ""
                                    };
                                    (format!("复制 AI 引用（{brief}{suffix}）"), true)
                                }
                            };
                            this.ai_ref_snapshot = Some(ai_snap);
                            let pause_label = if this.paused {
                                "继续显示"
                            } else {
                                "暂停显示"
                            };
                            let pause_disabled = !this.connected && !this.paused;

                            this.context_menu_input = None;
                            this.context_menu = Some(ContextMenuState {
                                anchor: ev.position,
                                items: vec![
                                    ContextMenuItem::action("copy", "复制")
                                        .with_shortcut("Ctrl+C")
                                        .disabled(!has_sel),
                                    ContextMenuItem::action("copy_ai_ref", ai_label)
                                        .disabled(ai_disabled),
                                    ContextMenuItem::action("search", "查找日志")
                                        .with_shortcut("Ctrl+F"),
                                    ContextMenuItem::action("toggle_pause", pause_label)
                                        .disabled(pause_disabled),
                                    ContextMenuItem::action("select_all", "全选日志")
                                        .with_shortcut("Ctrl+A")
                                        .disabled(is_empty),
                                    ContextMenuItem::action("jump_latest", "滚动到最新")
                                        .with_shortcut("End")
                                        .disabled(is_empty),
                                    ContextMenuItem::Separator,
                                    ContextMenuItem::action("clear", "清空日志")
                                        .danger()
                                        .disabled(total_retained == 0),
                                ],
                            });
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _window, cx| {
                        if !this.selecting || ev.pressed_button != Some(MouseButton::Left) {
                            return;
                        }
                        let vp = this.scroll_handle.bounds();
                        let step = px(this.options.row_height_px() * 2.0);
                        if ev.position.y < vp.top() + px(12.0) {
                            let mut off = this.scroll_handle.offset();
                            off.y = (off.y + step).min(px(0.0));
                            this.scroll_handle.set_offset(off);
                            this.auto_follow = false;
                        } else if ev.position.y > vp.bottom() - px(12.0) {
                            let max_y = (this.scroll_handle.content_size().height - vp.size.height)
                                .max(px(0.0));
                            let mut off = this.scroll_handle.offset();
                            off.y = (off.y - step).max(-max_y);
                            this.scroll_handle.set_offset(off);
                        }
                        if let Some((pos, _)) = this.hit_test(ev.position) {
                            if let Some(sel) = &mut this.selection {
                                sel.head = pos;
                                cx.notify();
                            }
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _ev: &MouseUpEvent, _window, cx| {
                            if this.selecting {
                                this.selecting = false;
                                cx.notify();
                            }
                        }),
                    )
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        if ev.keystroke.modifiers.control
                            && ev.keystroke.key.eq_ignore_ascii_case("f")
                        {
                            this.open_search(window, cx);
                            cx.stop_propagation();
                        } else if ev.keystroke.key.eq_ignore_ascii_case("f3") {
                            this.step_search(if ev.keystroke.modifiers.shift { -1 } else { 1 }, cx);
                            cx.stop_propagation();
                        } else if ev.keystroke.modifiers.control
                            && ev.keystroke.key.eq_ignore_ascii_case("c")
                        {
                            this.copy_selection(cx);
                            cx.stop_propagation();
                        } else if ev.keystroke.modifiers.control
                            && ev.keystroke.key.eq_ignore_ascii_case("a")
                        {
                            if let Some(&last_buf) = this.visible_indices.last() {
                                if let Some(last) = this.backfill.buffer.lines().get(last_buf) {
                                    let subrows = format_line_subrows(
                                        last,
                                        &this.options,
                                        this.hex_cols,
                                        this.ascii_wrap_cols,
                                        this.markers.get(&last_buf).map(String::as_str),
                                        this.selection_mode
                                            .then(|| this.checked_rows.contains(&last_buf)),
                                    );
                                    let last_sub = subrows.len().saturating_sub(1);
                                    let last_len =
                                        subrows.last().map(|(t, _, _)| t.len()).unwrap_or(0);
                                    this.selection = Some(LogSelection {
                                        anchor: LogSelPos {
                                            row_idx: 0,
                                            sub_row: 0,
                                            byte_offset: 0,
                                        },
                                        head: LogSelPos {
                                            row_idx: this.visible_indices.len() - 1,
                                            sub_row: last_sub,
                                            byte_offset: last_len,
                                        },
                                    });
                                    cx.notify();
                                }
                            }
                            cx.stop_propagation();
                        } else if ev.keystroke.key == "home" {
                            this.auto_follow = false;
                            this.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
                            cx.notify();
                        } else if ev.keystroke.key == "end" {
                            this.jump_to_latest(cx);
                        } else if matches!(ev.keystroke.key.as_str(), "up" | "pageup") {
                            let step = if ev.keystroke.key == "pageup" {
                                this.scroll_handle
                                    .bounds()
                                    .size
                                    .height
                                    .max(px(this.options.row_height_px() * 8.0))
                            } else {
                                px(this.options.row_height_px() * 3.0)
                            };
                            let mut off = this.scroll_handle.offset();
                            off.y = (off.y + step).min(px(0.0));
                            this.scroll_handle.set_offset(off);
                            if this.options.pause_follow_on_scroll {
                                this.auto_follow = false;
                            }
                            cx.notify();
                        } else if ev.keystroke.key == "escape" {
                            if this.context_menu.is_some() {
                                this.context_menu = None;
                                cx.notify();
                            } else if this.search_open {
                                this.close_search(window, cx);
                            }
                        }
                    }))
                    .when(is_empty, |el| {
                        let empty_msg = if total_retained > 0 && self.filtering_active() {
                            "没有符合筛选条件的记录，原始日志仍保留在缓存中"
                        } else if self.connected {
                            "等待数据…"
                        } else {
                            "连接串口后开始显示数据"
                        };
                        el.child(
                            div()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.0))
                                .text_color(muted)
                                .child(empty_msg),
                        )
                    })
                    .when(!is_empty, |el| el.child(div().size_full().pt_2().pb_2().child(list_elem)))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .w(px(12.0))
                            .child(Scrollbar::vertical(&self.scroll_handle)),
                    )
                    .when(show_eviction, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(6.0))
                                .left(px(12.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .px_2p5()
                                .py_1()
                                .rounded(radius_sm)
                                .border_1()
                                .border_color(border)
                                .bg(bg_deep)
                                .text_size(px(11.5))
                                .text_color(muted)
                                .child(format!(
                                    "已达界面缓存上限，自动淘汰较早的 {evicted_n} 行（存盘文件不受影响）"
                                ))
                                .child(
                                    div()
                                        .id("dismiss-eviction")
                                        .cursor(CursorStyle::PointingHand)
                                        .text_color(fg)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.eviction_baseline = this.evicted_since_clear;
                                                cx.notify();
                                            }),
                                        )
                                        .child("×"),
                                ),
                        )
                    })
                    .when(show_jump, |el| {
                        let text = if unseen > 0 {
                            format!("↓ 回到最新 (+{unseen})")
                        } else {
                            "↓ 回到最新".to_string()
                        };
                        el.child(
                            div().absolute().bottom(px(12.0)).right(px(20.0)).child(
                                Button::new("serial-jump-latest")
                                    .primary()
                                    .small()
                                    .label(text)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.jump_to_latest(cx);
                                    })),
                            ),
                        )
                    })
                    .when_some(menu_state, |el, state| {
                        let entity_sel = cx.entity().clone();
                        let entity_dis = cx.entity().clone();
                        el.child(render_context_menu(
                            &state,
                            window,
                            cx,
                            move |id, window, cx| {
                                entity_sel.update(cx, |this, cx| {
                                    this.context_menu = None;
                                    if let Some(input) = this.context_menu_input.take() {
                                        exec_input_edit_action(&input, &id, window, cx);
                                        cx.notify();
                                        return;
                                    }
                                    match id.as_str() {
                                        "copy" => {
                                            this.copy_selection(cx);
                                        }
                                        "copy_ai_ref" => {
                                            this.handle_copy_ai_ref(cx);
                                        }
                                        "search" => {
                                            this.open_search(window, cx);
                                        }
                                        "toggle_pause" => {
                                            let next = !this.paused;
                                            this.paused = next;
                                            cx.emit(LogViewEvent::TogglePaused(next));
                                        }
                                        "select_all" => {
                                            if let Some(&last_buf) = this.visible_indices.last() {
                                                if let Some(last) =
                                                    this.backfill.buffer.lines().get(last_buf)
                                                {
                                                    let subrows = format_line_subrows(
                                                        last,
                                                        &this.options,
                                                        this.hex_cols,
                                                        this.ascii_wrap_cols,
                                                        this.markers
                                                            .get(&last_buf)
                                                            .map(String::as_str),
                                                        this.selection_mode.then(|| {
                                                            this.checked_rows.contains(&last_buf)
                                                        }),
                                                    );
                                                    let last_sub = subrows.len().saturating_sub(1);
                                                    let last_len = subrows
                                                        .last()
                                                        .map(|(t, _, _)| t.len())
                                                        .unwrap_or(0);
                                                    this.selection = Some(LogSelection {
                                                        anchor: LogSelPos {
                                                            row_idx: 0,
                                                            sub_row: 0,
                                                            byte_offset: 0,
                                                        },
                                                        head: LogSelPos {
                                                            row_idx: this.visible_indices.len() - 1,
                                                            sub_row: last_sub,
                                                            byte_offset: last_len,
                                                        },
                                                    });
                                                }
                                            }
                                        }
                                        "jump_latest" => this.jump_to_latest(cx),
                                        "clear" => this.clear(cx),
                                        _ => {}
                                    }
                                    cx.notify();
                                });
                            },
                            move |_w, cx| {
                                entity_dis.update(cx, |this, cx| {
                                    this.context_menu = None;
                                    this.context_menu_input = None;
                                    cx.notify();
                                });
                            },
                        ))
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoserial_core::buffer::log_line::LogLine;
    use neoserial_core::config::settings::Settings;

    fn row(raw: Vec<u8>) -> RetainedLogLine {
        let mut line = LogLine::new("10:01:02.000".into(), Dir::Rx, raw, &[], 1);
        line.seq = 1;
        RetainedLogLine::from_arc(Arc::new(line))
    }

    #[test]
    fn partial_hex_selection_on_later_visual_row_maps_to_original_bytes() {
        let mut opts = LogRenderOptions::from_ui(&Settings::default_settings().ui);
        opts.display_mode = DisplayMode::Hex;
        let mut raw = vec![0; 800];
        raw.extend([0xde, 0xad, 0xfa, 0xce]);
        let line = row(raw);
        let rows = format_line_subrows(&line, &opts, 4, 80, Some("折行定位"), Some(true));
        let head = LogSelPos {
            row_idx: 2,
            sub_row: 200,
            byte_offset: rows[200].2,
        };
        let selection = LogSelection {
            anchor: LogSelPos {
                byte_offset: head.byte_offset + 11,
                ..head
            },
            head,
        };
        let partial = partial_selection(selection, 2, &rows, true).unwrap();
        assert_eq!(partial.start, 3600);
        assert_eq!(
            log_locator(&line, AiLogMode::Hex, &partial, 4)
                .unwrap()
                .query,
            "DE AD FA CE"
        );
    }

    #[test]
    fn markers_and_checkboxes_do_not_shift_utf16_locator() {
        let mut opts = LogRenderOptions::from_ui(&Settings::default_settings().ui);
        opts.display_mode = DisplayMode::Ascii;
        opts.text_encoding = TextEncoding::Utf8;
        let line = row(format!("😀目标{}", "a".repeat(800)).into_bytes());
        let rows = format_line_subrows(&line, &opts, 16, 40, Some("故障"), Some(true));
        assert!(rows.len() > 1, "超长 ASCII 应软折行成多条可视子行");
        let anchor = LogSelPos {
            row_idx: 0,
            sub_row: 0,
            byte_offset: rows[0].2 + "😀".len(),
        };
        let selection = LogSelection {
            anchor,
            head: LogSelPos {
                byte_offset: anchor.byte_offset + "目标".len(),
                ..anchor
            },
        };
        let partial = partial_selection(selection, 0, &rows, false).unwrap();
        assert_eq!(partial.start, 2);
        assert_eq!(
            log_locator(&line, AiLogMode::Utf8, &partial, 16)
                .unwrap()
                .query,
            "E7 9B AE E6 A0 87"
        );
    }

    #[test]
    fn wrapped_ascii_partial_selection_on_later_subrow_keeps_exact_utf16_offset() {
        let mut opts = LogRenderOptions::from_ui(&Settings::default_settings().ui);
        opts.display_mode = DisplayMode::Ascii;
        opts.text_encoding = TextEncoding::Utf8;
        let prefix = "A".repeat(50);
        let line = row(format!("{prefix}TARGET_END").into_bytes());
        let rows = format_line_subrows(&line, &opts, 16, 30, None, None);
        assert!(rows.len() >= 2);
        let (sub_text, _, body_start) = &rows[1];
        let pos_in_sub = sub_text[*body_start..].find("TARGET").unwrap();
        let start_off = body_start + pos_in_sub;
        let sel = LogSelection {
            anchor: LogSelPos {
                row_idx: 0,
                sub_row: 1,
                byte_offset: start_off,
            },
            head: LogSelPos {
                row_idx: 0,
                sub_row: 1,
                byte_offset: start_off + "TARGET".len(),
            },
        };
        let partial = partial_selection(sel, 0, &rows, false).unwrap();
        assert_eq!(partial.start, 50);
        assert_eq!(partial.text, "TARGET");
    }
}
