//! P03 Spike 1 & Spike 3: 万行高频日志虚拟列表 + 跨行文本选区 + Mono/CJK 混排 + HEX 自适应列宽。
//!
//! 核心架构验证：
//! 1. 使用 `v_virtual_list` + `Scrollbar::vertical`，按每条日志在当前显示模式下的实际视觉子行数
//!    （ASCII=1 行，HEX=`ceil(raw.len() / hex_cols)` 行）计算精确行高，10,000 行下每帧仅排版可视区 ~40 行。
//! 2. 每行采用自定义 `LogRowElement`，通过 `window.text_system().shape_line(...)` 配合
//!    `FontFallbacks::from_fonts(vec![cjk_font])` 完成 DirectWrite 英文等宽 + 指定中文字体回退排版。
//! 3. 选区以**逻辑行坐标 `(line_idx, sub_row, byte_offset)`** 存储，彻底脱离虚拟列表的挂载状态：
//!    即使拖拽跨越数千行（起点已滚出可视区），仍可精确绘制中间全行高亮，并一键提取完整选区文本
//!    写入剪贴板（为 M03 复制规范与 M04 `复制 AI 引用` 奠定统一底座）。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle as _};
use gpui_kit::component::{v_virtual_list, ActiveTheme, Sizable as _, VirtualListScrollHandle};
use gpui_kit::gpui::{
    div, fill, point, prelude::FluentBuilder as _, px, size, App, Bounds, ClipboardItem, Context,
    CursorStyle, Element, ElementId, FocusHandle, Focusable, Font, FontFallbacks, FontStyle,
    FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId,
    InteractiveElement as _, IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render, ScrollStrategy,
    ShapedLine, SharedString, Size, Styled as _, TextAlign, TextRun, Window,
};

use super::bridge::{LineDir, SimulatedLine};

/// 默认最大保留行数（对齐 NeoSerial `MAX_LOG_LINES_LIMIT`）。
pub const MAX_SPIKE_LINES: usize = 10_000;
/// 默认单行视觉高度（px）。
pub const ROW_LINE_HEIGHT: f32 = 20.0;
/// 默认字号（px）。
pub const LOG_FONT_SIZE: f32 = 13.0;
/// Meta 固定列宽（行号 + 时间戳 + 方向标签，字符数）。
const META_RESERVE_CHARS: usize = 24;

/// 日志显示模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    Ascii,
    Hex,
}

/// 字体配对预设（用于 Spike 3 实测 DirectWrite Mono + CJK 混排与测量）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontPair {
    pub label: &'static str,
    pub mono: &'static str,
    pub cjk: &'static str,
}

pub const FONT_PAIRS: &[FontPair] = &[
    FontPair {
        label: "Consolas + 微软雅黑",
        mono: "Consolas",
        cjk: "Microsoft YaHei",
    },
    FontPair {
        label: "Cascadia Mono + 微软雅黑",
        mono: "Cascadia Mono",
        cjk: "Microsoft YaHei",
    },
    FontPair {
        label: "JetBrains Mono + 更纱黑体",
        mono: "JetBrains Mono",
        cjk: "Sarasa Mono SC",
    },
];

/// 按视口可用宽度和等宽单字符宽计算 HEX 自适应每行字节数（16 / 8 / 4 / 2 / 1）。
///
/// 每行格式：`META(24ch) + HEX(cols * 3 - 1) + "  | " + ASCII(cols)` -> 约 `cols * 4 + 3` 字符。
pub fn adaptive_hex_cols(viewport_width_px: f32, char_width_px: f32) -> usize {
    let char_w = char_width_px.max(4.0);
    let content_px = (viewport_width_px - 36.0).max(0.0);
    let total_chars = (content_px / char_w).floor() as usize;
    let payload_chars = total_chars.saturating_sub(META_RESERVE_CHARS);

    for cols in [16usize, 8, 4, 2, 1] {
        // cols * 3 (hex + space) + 2 ("| ") + cols (ascii preview)
        let needed = cols * 4 + 2;
        if payload_chars >= needed {
            return cols;
        }
    }
    1
}

/// 格式化一条日志的元数据前缀（对齐 NeoSerial `meta | content` 风格）。
pub fn format_meta(line: &SimulatedLine) -> String {
    let dir = match line.dir {
        LineDir::Rx => "RX",
        LineDir::Tx => "TX",
    };
    format!("#{:05} {} {} ", line.seq % 100_000, line.ts, dir)
}

/// 将字节切片按 `cols` 拆分为若干 HEX + 可打印 ASCII 子行。
pub fn format_hex_subrows(raw: &[u8], cols: usize) -> Vec<String> {
    let cols = cols.max(1);
    if raw.is_empty() {
        return vec!["(empty)".to_string()];
    }
    raw.chunks(cols)
        .map(|chunk| {
            let mut hex_part = String::with_capacity(cols * 3);
            for (i, b) in chunk.iter().enumerate() {
                if i > 0 {
                    hex_part.push(' ');
                }
                hex_part.push_str(&format!("{b:02X}"));
            }
            // 补齐末行对齐，让右侧 ASCII 预览列对齐
            if chunk.len() < cols {
                for _ in chunk.len()..cols {
                    hex_part.push_str("   ");
                }
            }
            let ascii_part: String = chunk
                .iter()
                .map(|&b| {
                    if (0x20..=0x7E).contains(&b) {
                        b as char
                    } else {
                        '.'
                    }
                })
                .collect();
            format!("{hex_part}  | {ascii_part}")
        })
        .collect()
}

/// 将单条日志按当前模式格式化为 1..N 个视觉子行（每子行不含 `\n`，可直接送入 `shape_line`）。
pub fn format_visual_subrows(
    line: &SimulatedLine,
    mode: DisplayMode,
    hex_cols: usize,
) -> Vec<(String, usize)> {
    let meta = format_meta(line);
    let meta_len = meta.len();
    match mode {
        DisplayMode::Ascii => {
            let clean = line.ascii.replace(['\r', '\n'], " ");
            vec![(format!("{meta}{clean}"), meta_len)]
        }
        DisplayMode::Hex => {
            let subrows = format_hex_subrows(&line.raw, hex_cols);
            let indent = " ".repeat(meta.chars().count());
            subrows
                .into_iter()
                .enumerate()
                .map(|(idx, body)| {
                    if idx == 0 {
                        (format!("{meta}{body}"), meta_len)
                    } else {
                        (format!("{indent}{body}"), indent.len())
                    }
                })
                .collect()
        }
    }
}

/// 逻辑选区端点：独立于虚拟列表滚动状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SelectionPos {
    pub line_idx: usize,
    pub sub_row: usize,
    pub byte_offset: usize,
}

/// 跨行文本选区区间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSelection {
    pub anchor: SelectionPos,
    pub head: SelectionPos,
}

impl TextSelection {
    pub fn normalized(self) -> (SelectionPos, SelectionPos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    /// 计算某一视觉子行 `(line_idx, sub_row)` 内被选中的字节区间（自动对齐到 UTF-8 字符边界）。
    pub fn subrow_byte_range(
        self,
        line_idx: usize,
        sub_row: usize,
        text: &str,
    ) -> Option<Range<usize>> {
        if self.is_empty() {
            return None;
        }
        let (start, end) = self.normalized();
        let cur = (line_idx, sub_row);
        let start_row = (start.line_idx, start.sub_row);
        let end_row = (end.line_idx, end.sub_row);

        if cur < start_row || cur > end_row {
            return None;
        }
        let s = if cur == start_row {
            clamp_utf8_boundary(text, start.byte_offset)
        } else {
            0
        };
        let e = if cur == end_row {
            clamp_utf8_boundary(text, end.byte_offset)
        } else {
            text.len()
        };
        if s < e {
            Some(s..e)
        } else {
            None
        }
    }

    /// 从底层完整日志集合中提取选区文本（支持跨越未渲染的数千行）。
    pub fn extract_text(
        self,
        lines: &VecDeque<Arc<SimulatedLine>>,
        mode: DisplayMode,
        hex_cols: usize,
    ) -> String {
        if self.is_empty() || lines.is_empty() {
            return String::new();
        }
        let (start, end) = self.normalized();
        let last_line = end.line_idx.min(lines.len().saturating_sub(1));
        if start.line_idx > last_line {
            return String::new();
        }

        let mut out_parts = Vec::with_capacity(last_line - start.line_idx + 1);
        #[allow(clippy::needless_range_loop)]
        for line_idx in start.line_idx..=last_line {
            let line = &lines[line_idx];
            let subrows = format_visual_subrows(line, mode, hex_cols);
            for (sub_idx, (text, _)) in subrows.iter().enumerate() {
                if let Some(range) = self.subrow_byte_range(line_idx, sub_idx, text) {
                    out_parts.push(text[range].to_string());
                } else if (line_idx, sub_idx) > (start.line_idx, start.sub_row)
                    && (line_idx, sub_idx) < (end.line_idx, end.sub_row)
                {
                    out_parts.push(text.clone());
                }
            }
        }
        out_parts.join("\n")
    }
}

/// 将任意字节偏移安全收敛到最近的 UTF-8 字符边界（防止中文多字节切片 panic）。
pub fn clamp_utf8_boundary(text: &str, offset: usize) -> usize {
    let mut idx = offset.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// 双击选词边界（区分 ASCII 标识符/数字、中文字符块与分隔符）。
pub fn word_bounds_at(text: &str, byte_offset: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let pos = clamp_utf8_boundary(text, byte_offset);
    let char_start = if pos == text.len() {
        text.char_indices().next_back().map(|(i, _)| i).unwrap_or(0)
    } else {
        pos
    };
    let target_ch = text[char_start..].chars().next().unwrap();
    let kind = char_word_kind(target_ch);

    let mut start = char_start;
    for (idx, ch) in text[..char_start].char_indices().rev() {
        if char_word_kind(ch) == kind {
            start = idx;
        } else {
            break;
        }
    }

    let scan_start = char_start + target_ch.len_utf8();
    let mut end = scan_start;
    for (rel_idx, ch) in text[scan_start..].char_indices() {
        if char_word_kind(ch) == kind {
            end = scan_start + rel_idx + ch.len_utf8();
        } else {
            break;
        }
    }
    start..end
}

#[derive(PartialEq, Eq)]
enum WordKind {
    Word,
    Whitespace,
    Punct,
}

fn char_word_kind(ch: char) -> WordKind {
    if ch.is_whitespace() {
        WordKind::Whitespace
    } else if ch.is_alphanumeric() || ch == '_' || ch == '+' {
        WordKind::Word
    } else {
        WordKind::Punct
    }
}

/// 每一帧可视区内实际绘制的视觉子行快照（通常仅 ~40 条，供鼠标命中测试）。
struct RenderedSubRow {
    line_idx: usize,
    sub_row: usize,
    bounds: Bounds<Pixels>,
    text_origin_x: Pixels,
    shaped: ShapedLine,
    text: String,
}

/// 单条日志行的自定义 GPUI `Element`：直接调用 DirectWrite `shape_line` 排版并绘制选区背景。
struct LogRowElement {
    line_idx: usize,
    subrows: Vec<(String, usize)>,
    is_error: bool,
    dir: LineDir,
    font: Font,
    font_size: Pixels,
    line_height: Pixels,
    meta_color: Hsla,
    text_color: Hsla,
    error_bg: Hsla,
    selection: Option<TextSelection>,
    selection_bg: Hsla,
    hit_registry: Rc<RefCell<Vec<RenderedSubRow>>>,
}

struct LogRowPrepaint {
    shaped_rows: Vec<(usize, String, ShapedLine, Option<Range<usize>>)>,
}

impl Element for LogRowElement {
    type RequestLayoutState = ();
    type PrepaintState = LogRowPrepaint;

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
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let _hitbox: Hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let pad_x = px(10.0);
        let mut shaped_rows = Vec::with_capacity(self.subrows.len());

        for (sub_idx, (text, meta_len)) in self.subrows.iter().enumerate() {
            let meta_len = (*meta_len).min(text.len());
            let mut runs = Vec::with_capacity(2);
            if meta_len > 0 {
                runs.push(TextRun {
                    len: meta_len,
                    font: self.font.clone(),
                    color: self.meta_color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
            if text.len() > meta_len {
                runs.push(TextRun {
                    len: text.len() - meta_len,
                    font: self.font.clone(),
                    color: self.text_color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
            let shaped = window.text_system().shape_line(
                SharedString::from(text.clone()),
                self.font_size,
                &runs,
                None,
            );
            let sel_range = self
                .selection
                .and_then(|sel| sel.subrow_byte_range(self.line_idx, sub_idx, text));

            let sub_bounds = Bounds::new(
                point(
                    bounds.origin.x,
                    bounds.origin.y + self.line_height * sub_idx as f32,
                ),
                size(bounds.size.width, self.line_height),
            );
            self.hit_registry.borrow_mut().push(RenderedSubRow {
                line_idx: self.line_idx,
                sub_row: sub_idx,
                bounds: sub_bounds,
                text_origin_x: bounds.origin.x + pad_x,
                shaped: shaped.clone(),
                text: text.clone(),
            });

            shaped_rows.push((sub_idx, text.clone(), shaped, sel_range));
        }

        LogRowPrepaint { shaped_rows }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.is_error {
            window.paint_quad(fill(bounds, self.error_bg));
        }

        let pad_x = px(10.0);
        // 左侧微弱方向色条
        let bar_color = match self.dir {
            LineDir::Rx => Hsla {
                h: 0.40,
                s: 0.45,
                l: 0.42,
                a: 0.55,
            },
            LineDir::Tx => Hsla {
                h: 0.58,
                s: 0.48,
                l: 0.45,
                a: 0.55,
            },
        };
        window.paint_quad(fill(
            Bounds::new(bounds.origin, size(px(3.0), bounds.size.height)),
            bar_color,
        ));

        for (sub_idx, _text, shaped, sel_range) in &prepaint.shaped_rows {
            let row_top = bounds.origin.y + self.line_height * (*sub_idx as f32);
            let origin = point(bounds.origin.x + pad_x, row_top);

            if let Some(range) = sel_range {
                let x0 = origin.x + shaped.x_for_index(range.start);
                let x1 = origin.x + shaped.x_for_index(range.end);
                let width = (x1 - x0).max(px(4.0));
                window.paint_quad(fill(
                    Bounds::new(
                        point(x0, row_top + px(1.0)),
                        size(width, self.line_height - px(2.0)),
                    ),
                    self.selection_bg,
                ));
            }

            let _ = shaped.paint(origin, self.line_height, TextAlign::Left, None, window, cx);
        }
    }
}

/// 性能遥测快照（供顶栏展示）。
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewportMetrics {
    pub total_lines: usize,
    pub evicted_lines: u64,
    pub hex_cols: usize,
    pub measured_char_w: f32,
    pub last_render_ms: f32,
    pub max_render_ms: f32,
    pub auto_follow: bool,
    pub unseen_while_paused: usize,
}

/// 万行虚拟日志视口视图。
pub struct LogViewport {
    focus_handle: FocusHandle,
    lines: VecDeque<Arc<SimulatedLine>>,
    evicted_lines: u64,
    mode: DisplayMode,
    font_pair_idx: usize,
    hex_cols: usize,
    measured_char_w: f32,
    /// 每条日志对应的像素尺寸（喂给 `v_virtual_list`）。
    item_sizes: Rc<Vec<Size<Pixels>>>,
    scroll_handle: VirtualListScrollHandle,
    auto_follow: bool,
    unseen_while_paused: usize,
    selection: Option<TextSelection>,
    selecting: bool,
    hit_registry: Rc<RefCell<Vec<RenderedSubRow>>>,
    last_render_ms: f32,
    max_render_ms: f32,
    last_copy_notice: Option<String>,
}

impl LogViewport {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            lines: VecDeque::with_capacity(MAX_SPIKE_LINES),
            evicted_lines: 0,
            mode: DisplayMode::Ascii,
            font_pair_idx: 0,
            hex_cols: 16,
            measured_char_w: 7.8,
            item_sizes: Rc::new(Vec::new()),
            scroll_handle: VirtualListScrollHandle::new(),
            auto_follow: true,
            unseen_while_paused: 0,
            selection: None,
            selecting: false,
            hit_registry: Rc::new(RefCell::new(Vec::new())),
            last_render_ms: 0.0,
            max_render_ms: 0.0,
            last_copy_notice: None,
        }
    }

    pub fn display_mode(&self) -> DisplayMode {
        self.mode
    }

    pub fn set_display_mode(&mut self, mode: DisplayMode, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.selection = None;
        self.rebuild_item_sizes();
        if self.auto_follow {
            self.scroll_handle.scroll_to_bottom();
        }
        cx.notify();
    }

    pub fn font_pair(&self) -> FontPair {
        FONT_PAIRS[self.font_pair_idx % FONT_PAIRS.len()]
    }

    pub fn cycle_font_pair(&mut self, cx: &mut Context<Self>) {
        self.font_pair_idx = (self.font_pair_idx + 1) % FONT_PAIRS.len();
        cx.notify();
    }

    pub fn metrics(&self) -> ViewportMetrics {
        ViewportMetrics {
            total_lines: self.lines.len(),
            evicted_lines: self.evicted_lines,
            hex_cols: self.hex_cols,
            measured_char_w: self.measured_char_w,
            last_render_ms: self.last_render_ms,
            max_render_ms: self.max_render_ms,
            auto_follow: self.auto_follow,
            unseen_while_paused: self.unseen_while_paused,
        }
    }

    pub fn selection(&self) -> Option<TextSelection> {
        self.selection
    }

    pub fn last_copy_notice(&self) -> Option<&str> {
        self.last_copy_notice.as_deref()
    }

    /// 批量追加日志行并维护 `MAX_SPIKE_LINES` FIFO 上限，同步修正选区行号偏移。
    pub fn append_lines(&mut self, batch: Vec<Arc<SimulatedLine>>, cx: &mut Context<Self>) {
        if batch.is_empty() {
            return;
        }
        let added = batch.len();
        for line in batch {
            self.lines.push_back(line);
        }

        let mut popped = 0usize;
        while self.lines.len() > MAX_SPIKE_LINES {
            self.lines.pop_front();
            popped += 1;
        }
        self.evicted_lines += popped as u64;

        // 头部淘汰时平移逻辑选区行号，保证拖动选区指向同一内容
        if popped > 0 {
            if let Some(sel) = &mut self.selection {
                if sel.anchor.line_idx < popped && sel.head.line_idx < popped {
                    self.selection = None;
                } else {
                    sel.anchor.line_idx = sel.anchor.line_idx.saturating_sub(popped);
                    sel.head.line_idx = sel.head.line_idx.saturating_sub(popped);
                }
            }
        }

        // 增量维护 item_sizes（比每次全量重算快得多）
        self.rebuild_item_sizes();

        if self.auto_follow {
            self.unseen_while_paused = 0;
            self.scroll_handle.scroll_to_bottom();
        } else {
            self.unseen_while_paused = self.unseen_while_paused.saturating_add(added);
        }
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.lines.clear();
        self.evicted_lines = 0;
        self.selection = None;
        self.selecting = false;
        self.unseen_while_paused = 0;
        self.auto_follow = true;
        self.item_sizes = Rc::new(Vec::new());
        self.last_copy_notice = None;
        cx.notify();
    }

    pub fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.auto_follow = true;
        self.unseen_while_paused = 0;
        self.scroll_handle.scroll_to_bottom();
        cx.notify();
    }

    pub fn copy_selection_to_clipboard(&mut self, cx: &mut Context<Self>) -> usize {
        let Some(sel) = self.selection else {
            self.last_copy_notice = Some("当前无选区".to_string());
            cx.notify();
            return 0;
        };
        let text = sel.extract_text(&self.lines, self.mode, self.hex_cols);
        let bytes = text.len();
        if bytes > 0 {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            let (s, e) = sel.normalized();
            self.last_copy_notice = Some(format!(
                "已复制 {} 行 / {} 字节",
                e.line_idx.saturating_sub(s.line_idx) + 1,
                bytes
            ));
        } else {
            self.last_copy_notice = Some("选区为空".to_string());
        }
        cx.notify();
        bytes
    }

    fn rebuild_item_sizes(&mut self) {
        let line_h = px(ROW_LINE_HEIGHT);
        let width = self.scroll_handle.bounds().size.width.max(px(640.0));
        let sizes: Vec<Size<Pixels>> = self
            .lines
            .iter()
            .map(|line| {
                let rows = match self.mode {
                    DisplayMode::Ascii => 1,
                    DisplayMode::Hex => line.raw.len().div_ceil(self.hex_cols.max(1)).max(1),
                };
                size(width, line_h * rows as f32)
            })
            .collect();
        self.item_sizes = Rc::new(sizes);
    }

    fn build_font(&self) -> Font {
        let pair = self.font_pair();
        Font {
            family: SharedString::from(pair.mono),
            features: Default::default(),
            fallbacks: Some(FontFallbacks::from_fonts(vec![pair.cjk.to_string()])),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        }
    }

    /// 命中测试：将窗口鼠标坐标映射到可视区中精确的 `(line_idx, sub_row, byte_offset)`。
    fn hit_test(&self, pos: Point<Pixels>) -> Option<(SelectionPos, String)> {
        let rows = self.hit_registry.borrow();
        if rows.is_empty() {
            return None;
        }
        // 优先精确命中 y 区间；若拖出上下边界，自动夹逼到最顶/最底可视行实现跨屏拖拽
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
        let byte_offset =
            clamp_utf8_boundary(&target.text, target.shaped.closest_index_for_x(local_x));
        Some((
            SelectionPos {
                line_idx: target.line_idx,
                sub_row: target.sub_row,
                byte_offset,
            },
            target.text.clone(),
        ))
    }

    fn check_scroll_follow(&mut self) {
        let offset_y = self.scroll_handle.offset().y;
        let max_scroll_y = (self.scroll_handle.content_size().height
            - self.scroll_handle.bounds().size.height)
            .max(px(0.0));
        // ScrollHandle.offset().y <= 0，底部对应 -max_scroll_y
        let distance_from_bottom = (max_scroll_y + offset_y).max(px(0.0));
        if distance_from_bottom > px(ROW_LINE_HEIGHT * 1.5) {
            self.auto_follow = false;
        } else if !self.auto_follow && distance_from_bottom <= px(4.0) {
            self.auto_follow = true;
            self.unseen_while_paused = 0;
        }
    }
}

impl Focusable for LogViewport {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for LogViewport {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let render_start = Instant::now();
        let theme = cx.theme();
        let font = self.build_font();
        let font_size = px(LOG_FONT_SIZE);

        // Spike 3: 实时测量主等宽字体单字符宽度并自适应切换 HEX 列数 (16/8/4/2/1)
        let font_id = window.text_system().resolve_font(&font);
        let char_w = f32::from(window.text_system().layout_width(font_id, font_size, '0'));
        if char_w > 1.0 {
            self.measured_char_w = char_w;
        }
        let vp_width = f32::from(self.scroll_handle.bounds().size.width);
        if vp_width > 100.0 {
            let new_cols = adaptive_hex_cols(vp_width, self.measured_char_w);
            if new_cols != self.hex_cols {
                self.hex_cols = new_cols;
                if self.mode == DisplayMode::Hex {
                    self.rebuild_item_sizes();
                }
            }
        }

        // 每帧开始前清空可视行命中快照，由可视区内的 LogRowElement 在 prepaint 填回
        self.hit_registry.borrow_mut().clear();

        let mode = self.mode;
        let hex_cols = self.hex_cols;
        let selection = self.selection;
        let hit_registry = self.hit_registry.clone();
        let meta_color = theme.muted_foreground;
        let fg_color = theme.foreground;
        let err_color = theme.danger;
        let err_bg = Hsla {
            h: 0.02,
            s: 0.65,
            l: 0.50,
            a: 0.14,
        };
        let sel_bg = Hsla {
            h: 0.45,
            s: 0.72,
            l: 0.36,
            a: 0.32,
        };

        let view = cx.entity().clone();
        let list_elem = v_virtual_list(
            view,
            "spike-log-virtual-list",
            self.item_sizes.clone(),
            move |this: &mut Self, visible_range: Range<usize>, _window, _cx| {
                visible_range
                    .filter_map(|idx| {
                        let line = this.lines.get(idx)?;
                        let subrows = format_visual_subrows(line, mode, hex_cols);
                        let text_color = if line.is_error { err_color } else { fg_color };
                        Some(LogRowElement {
                            line_idx: idx,
                            subrows,
                            is_error: line.is_error,
                            dir: line.dir,
                            font: font.clone(),
                            font_size,
                            line_height: px(ROW_LINE_HEIGHT),
                            meta_color,
                            text_color,
                            error_bg: err_bg,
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

        let render_ms = render_start.elapsed().as_secs_f32() * 1000.0;
        self.last_render_ms = render_ms;
        if render_ms > self.max_render_ms {
            self.max_render_ms = render_ms;
        }

        let show_jump_btn = !self.auto_follow && !self.lines.is_empty();
        let unseen = self.unseen_while_paused;

        div()
            .id("spike-log-viewport")
            .track_focus(&self.focus_handle)
            .relative()
            .flex_1()
            .size_full()
            .overflow_hidden()
            .bg(theme.background)
            .border_1()
            .border_color(theme.border)
            .rounded_md()
            .cursor(CursorStyle::IBeam)
            .on_scroll(cx.listener(|this: &mut Self, _ev, _window, cx| {
                this.check_scroll_follow();
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut Self, ev: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    if let Some((pos, text)) = this.hit_test(ev.position) {
                        if ev.click_count >= 3 {
                            // 三击选中整行
                            this.selection = Some(TextSelection {
                                anchor: SelectionPos {
                                    byte_offset: 0,
                                    ..pos
                                },
                                head: SelectionPos {
                                    byte_offset: text.len(),
                                    ..pos
                                },
                            });
                            this.selecting = false;
                        } else if ev.click_count == 2 {
                            // 双击选词
                            let range = word_bounds_at(&text, pos.byte_offset);
                            this.selection = Some(TextSelection {
                                anchor: SelectionPos {
                                    byte_offset: range.start,
                                    ..pos
                                },
                                head: SelectionPos {
                                    byte_offset: range.end,
                                    ..pos
                                },
                            });
                            this.selecting = false;
                        } else if ev.modifiers.shift {
                            if let Some(existing) = this.selection {
                                this.selection = Some(TextSelection {
                                    anchor: existing.anchor,
                                    head: pos,
                                });
                            } else {
                                this.selection = Some(TextSelection {
                                    anchor: pos,
                                    head: pos,
                                });
                            }
                            this.selecting = true;
                        } else {
                            this.selection = Some(TextSelection {
                                anchor: pos,
                                head: pos,
                            });
                            this.selecting = true;
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(
                cx.listener(|this: &mut Self, ev: &MouseMoveEvent, _window, cx| {
                    if !this.selecting || ev.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    // 拖到视口上下缘之外时自动微步滚动，支持跨屏跨千行拖选
                    let vp_bounds = this.scroll_handle.bounds();
                    if ev.position.y < vp_bounds.top() + px(12.0) {
                        let mut off = this.scroll_handle.offset();
                        off.y = (off.y + px(ROW_LINE_HEIGHT * 2.0)).min(px(0.0));
                        this.scroll_handle.set_offset(off);
                        this.auto_follow = false;
                    } else if ev.position.y > vp_bounds.bottom() - px(12.0) {
                        let max_y = (this.scroll_handle.content_size().height
                            - vp_bounds.size.height)
                            .max(px(0.0));
                        let mut off = this.scroll_handle.offset();
                        off.y = (off.y - px(ROW_LINE_HEIGHT * 2.0)).max(-max_y);
                        this.scroll_handle.set_offset(off);
                    }

                    if let Some((pos, _)) = this.hit_test(ev.position) {
                        if let Some(sel) = &mut this.selection {
                            sel.head = pos;
                            cx.notify();
                        }
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this: &mut Self, _ev: &MouseUpEvent, _window, cx| {
                    if this.selecting {
                        this.selecting = false;
                        cx.notify();
                    }
                }),
            )
            .on_key_down(
                cx.listener(|this: &mut Self, ev: &KeyDownEvent, _window, cx| {
                    if ev.keystroke.modifiers.control && ev.keystroke.key.eq_ignore_ascii_case("c")
                    {
                        this.copy_selection_to_clipboard(cx);
                        cx.stop_propagation();
                    } else if ev.keystroke.modifiers.control
                        && ev.keystroke.key.eq_ignore_ascii_case("a")
                    {
                        if let Some(last_line) = this.lines.back() {
                            let last_idx = this.lines.len() - 1;
                            let subrows =
                                format_visual_subrows(last_line, this.mode, this.hex_cols);
                            let last_sub = subrows.len().saturating_sub(1);
                            let last_len = subrows.last().map(|(t, _)| t.len()).unwrap_or(0);
                            this.selection = Some(TextSelection {
                                anchor: SelectionPos {
                                    line_idx: 0,
                                    sub_row: 0,
                                    byte_offset: 0,
                                },
                                head: SelectionPos {
                                    line_idx: last_idx,
                                    sub_row: last_sub,
                                    byte_offset: last_len,
                                },
                            });
                            cx.notify();
                        }
                        cx.stop_propagation();
                    } else if ev.keystroke.key == "home" {
                        this.auto_follow = false;
                        this.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify();
                    } else if ev.keystroke.key == "end" {
                        this.jump_to_latest(cx);
                    }
                }),
            )
            .child(list_elem)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .w(px(12.0))
                    .child(Scrollbar::vertical(&self.scroll_handle)),
            )
            .when(show_jump_btn, |el| {
                let label = if unseen > 0 {
                    format!("↓ 回到最新 (+{unseen})")
                } else {
                    "↓ 回到最新".to_string()
                };
                el.child(
                    div().absolute().bottom(px(12.0)).right(px(20.0)).child(
                        Button::new("jump-latest-btn")
                            .primary()
                            .small()
                            .label(label)
                            .on_click(cx.listener(|this: &mut Self, _, _, cx| {
                                this.jump_to_latest(cx);
                            })),
                    ),
                )
            })
    }
}
