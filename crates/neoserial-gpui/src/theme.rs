//! NeoSerial GPUI 主题引擎：将 `neoserial-core::ui_logic::theme` 映射到 GPUI `Hsla` 与 `gpui-component::Theme`。
//!
//! 支持：
//! - 4 套 WCAG AA 预设主题（暖白青 / 雾灰松 / 深海夜航 / 暖砂陶）+ 自定义 14 色主题实时无闪烁热切换；
//! - 主题编辑器内存级实时预览（不落盘即可预览，取消即回滚）；
//! - 主题编辑器悬停色项时主窗口对应区域高亮（零跨进程 IPC）。

use std::collections::HashMap;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::gpui::{App, Global, Hsla, Rgba, px};
use neoserial_core::ui_logic::theme::{
    CustomThemePalette, ResolvedNeoTheme, ThemePreset, ThemeRgba, derive_theme, resolve_theme,
};

#[inline]
pub fn to_hsla(c: ThemeRgba) -> Hsla {
    Hsla::from(Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    })
}

/// 主题编辑器悬停色项时，主窗口需要叠加高亮边框的目标区域。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemeHighlightZone {
    Background,
    Elevated,
    Input,
    Data,
    Deep,
    Foreground,
    Secondary,
    Muted,
    Primary,
    Rx,
    Tx,
    Error,
    Warning,
    Border,
}

/// 预转为 GPUI `Hsla` 的 NeoSerial 语义色板（render 期间 O(1) 读取）。
#[derive(Clone, Debug)]
pub struct NeoPalette {
    pub is_dark: bool,
    pub background: Hsla,
    pub background_elevated: Hsla,
    pub background_input: Hsla,
    pub background_data: Hsla,
    pub background_deep: Hsla,
    pub foreground: Hsla,
    pub foreground_secondary: Hsla,
    pub muted_foreground: Hsla,
    pub primary: Hsla,
    pub primary_hover: Hsla,
    pub primary_active: Hsla,
    pub primary_foreground: Hsla,
    pub rx: Hsla,
    pub tx: Hsla,
    pub error: Hsla,
    pub error_hover: Hsla,
    pub warning: Hsla,
    pub border: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub overlay_hover: Hsla,
    pub overlay_track: Hsla,
    pub overlay_scrollbar: Hsla,
    pub overlay_scrollbar_hover: Hsla,
    pub overlay_mask: Hsla,
    pub focus_ring: Hsla,
    pub danger_overlay: Hsla,
    pub danger_overlay_hover: Hsla,
    pub search_hit: Hsla,
    pub search_hit_active: Hsla,
    pub search_mark: Hsla,
    pub radius: f32,
    pub radius_sm: f32,
}

impl From<&ResolvedNeoTheme> for NeoPalette {
    fn from(t: &ResolvedNeoTheme) -> Self {
        Self {
            is_dark: t.is_dark,
            background: to_hsla(t.background),
            background_elevated: to_hsla(t.background_elevated),
            background_input: to_hsla(t.background_input),
            background_data: to_hsla(t.background_data),
            background_deep: to_hsla(t.background_deep),
            foreground: to_hsla(t.foreground),
            foreground_secondary: to_hsla(t.foreground_secondary),
            muted_foreground: to_hsla(t.muted_foreground),
            primary: to_hsla(t.primary),
            primary_hover: to_hsla(t.primary_hover),
            primary_active: to_hsla(t.primary_active),
            primary_foreground: to_hsla(t.primary_foreground),
            rx: to_hsla(t.rx),
            tx: to_hsla(t.tx),
            error: to_hsla(t.error),
            error_hover: to_hsla(t.error_hover),
            warning: to_hsla(t.warning),
            border: to_hsla(t.border),
            border_subtle: to_hsla(t.border_subtle),
            border_strong: to_hsla(t.border_strong),
            overlay_hover: to_hsla(t.overlay_hover),
            overlay_track: to_hsla(t.overlay_track),
            overlay_scrollbar: to_hsla(t.overlay_scrollbar),
            overlay_scrollbar_hover: to_hsla(t.overlay_scrollbar_hover),
            overlay_mask: to_hsla(t.overlay_mask),
            focus_ring: to_hsla(t.focus_ring),
            danger_overlay: to_hsla(t.danger_overlay),
            danger_overlay_hover: to_hsla(t.danger_overlay_hover),
            search_hit: to_hsla(t.search_hit),
            search_hit_active: to_hsla(t.search_hit_active),
            search_mark: to_hsla(t.search_mark),
            radius: t.radius,
            radius_sm: t.radius_sm,
        }
    }
}

/// 进程级 NeoSerial 主题状态（挂载于 GPUI `Global`）。
#[derive(Clone, Debug)]
pub struct NeoThemeState {
    pub active_key: String,
    pub custom_vars: HashMap<String, String>,
    pub palette: NeoPalette,
    pub highlight_zone: Option<ThemeHighlightZone>,
}

impl Global for NeoThemeState {}

impl NeoThemeState {
    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }
}

/// 初始化并应用指定主题（`preset-1`..`preset-4` 或 `custom`），同步更新 `gpui-component::Theme` 并刷新全部窗口。
pub fn apply_neo_theme(
    theme_key: &str,
    custom_vars: Option<&HashMap<String, String>>,
    cx: &mut App,
) {
    let resolved = resolve_theme(theme_key, custom_vars);
    let palette = NeoPalette::from(&resolved);
    sync_gpui_component_theme(&palette, cx);

    let state = NeoThemeState {
        active_key: theme_key.to_string(),
        custom_vars: custom_vars.cloned().unwrap_or_default(),
        palette,
        highlight_zone: cx
            .try_global::<NeoThemeState>()
            .and_then(|s| s.highlight_zone),
    };
    cx.set_global(state);
    cx.refresh_windows();
}

/// 快捷切换到 4 套内置预设之一。
pub fn apply_preset(preset: ThemePreset, cx: &mut App) {
    let custom = cx
        .try_global::<NeoThemeState>()
        .map(|s| s.custom_vars.clone());
    apply_neo_theme(preset.key(), custom.as_ref(), cx);
}

/// 主题编辑器实时预览（只改内存渲染态，不改持久化 `active_key`）。
pub fn preview_custom_palette(palette_cfg: &CustomThemePalette, cx: &mut App) {
    let resolved = derive_theme(palette_cfg);
    let palette = NeoPalette::from(&resolved);
    sync_gpui_component_theme(&palette, cx);
    if cx.has_global::<NeoThemeState>() {
        cx.global_mut::<NeoThemeState>().palette = palette;
    }
    cx.refresh_windows();
}

/// 设置主题编辑器悬停高亮区域（零 IPC，直接重绘所有窗口）。
pub fn set_highlight_zone(zone: Option<ThemeHighlightZone>, cx: &mut App) {
    if cx.has_global::<NeoThemeState>() {
        let state = cx.global_mut::<NeoThemeState>();
        if state.highlight_zone != zone {
            state.highlight_zone = zone;
            cx.refresh_windows();
        }
    }
}

/// 将 `NeoPalette` 映射到 `gpui-component::Theme::global_mut(cx)`，确保所有内置控件颜色统一。
fn sync_gpui_component_theme(p: &NeoPalette, cx: &mut App) {
    let theme = Theme::global_mut(cx);
    theme.mode = if p.is_dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    theme.radius = px(p.radius_sm);
    theme.radius_lg = px(p.radius);

    let c = &mut theme.colors;
    c.background = p.background;
    c.foreground = p.foreground;
    c.border = p.border;
    c.input = p.border;
    c.ring = p.primary;
    c.caret = p.primary;
    c.selection = p.primary.alpha(if p.is_dark { 0.34 } else { 0.22 });

    c.primary = p.primary;
    c.primary_hover = p.primary_hover;
    c.primary_active = p.primary_active;
    c.primary_foreground = p.primary_foreground;
    c.button_primary = p.primary;
    c.button_primary_hover = p.primary_hover;
    c.button_primary_active = p.primary_active;
    c.button_primary_foreground = p.primary_foreground;

    c.secondary = p.background_elevated;
    c.secondary_hover = p.background_deep;
    c.secondary_active = p.background_deep;
    c.secondary_foreground = p.foreground;
    c.button = p.background_elevated;
    c.button_hover = p.background_deep;
    c.button_active = p.background_deep;
    c.button_foreground = p.foreground;
    c.button_secondary = p.background_elevated;
    c.button_secondary_hover = p.background_deep;
    c.button_secondary_active = p.background_deep;
    c.button_secondary_foreground = p.foreground;

    c.accent = p.primary.alpha(if p.is_dark { 0.22 } else { 0.14 });
    c.accent_foreground = p.foreground;

    c.muted = p.background_deep;
    c.muted_foreground = p.muted_foreground;

    c.popover = p.background_elevated;
    c.popover_foreground = p.foreground;

    c.danger = p.error;
    c.danger_hover = p.error_hover;
    c.danger_active = p.error_hover;
    c.danger_foreground = p.primary_foreground;
    c.button_danger = p.error;
    c.button_danger_hover = p.error_hover;
    c.button_danger_active = p.error_hover;
    c.button_danger_foreground = p.primary_foreground;

    c.warning = p.warning;
    c.warning_hover = p.warning;
    c.warning_active = p.warning;
    c.warning_foreground = p.primary_foreground;

    c.success = p.rx;
    c.success_hover = p.rx;
    c.success_active = p.rx;
    c.success_foreground = p.primary_foreground;

    c.title_bar = p.background_deep;
    c.title_bar_border = p.border;
    c.status_bar = p.background_deep;
    c.status_bar_border = p.border;

    c.sidebar = p.background_elevated;
    c.sidebar_foreground = p.foreground;
    c.sidebar_border = p.border;
    c.sidebar_primary = p.primary;
    c.sidebar_primary_foreground = p.primary_foreground;
    c.sidebar_accent = c.accent;
    c.sidebar_accent_foreground = p.foreground;

    c.tab_bar = p.background_deep;
    c.tab_bar_segmented = p.background_deep;
    c.tab = p.background_deep;
    c.tab_foreground = p.foreground_secondary;
    c.tab_active = p.background_elevated;
    c.tab_active_foreground = p.foreground;

    c.list = p.background_data;
    c.list_even = p.background_data;
    c.list_head = p.background_deep;
    c.list_hover = p.overlay_hover;
    c.list_active = c.accent;
    c.list_active_border = p.primary;

    c.table = p.background_elevated;
    c.table_even = p.background_elevated;
    c.table_head = p.background_deep;
    c.table_head_foreground = p.foreground_secondary;
    c.table_hover = p.overlay_hover;
    c.table_active = c.accent;
    c.table_active_border = p.primary;
    c.table_row_border = p.border_subtle;

    c.scrollbar = p.background_data.alpha(0.0);
    c.scrollbar_thumb = p.overlay_scrollbar;
    c.scrollbar_thumb_hover = p.overlay_scrollbar_hover;
    c.overlay = p.overlay_mask;
    c.progress_bar = p.primary;
    c.slider_bar = p.primary;
    c.slider_thumb = p.background_input;
    c.switch = p.border_strong;
    c.switch_thumb = p.background_input;

    // 关键：gpui-component 1.0 渲染 Button/Input/Switch 等控件时优先读取 `theme.tokens` 而非 `theme.colors`。
    // 之前未同步 tokens，导致 Button::primary() 等始终绘制默认纯黑 #171717 而非主题主色。
    theme.tokens = gpui_kit::component::ThemeTokens::from(&theme.colors);
}
