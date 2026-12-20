//! 4 套内置主题预设 + 自定义 14 色/圆角派生引擎 + JSON 主题文件导入导出。
//!
//! 统一采用原 `src/app.css` 中通过 WCAG AA（对比度 >= 4.5）验收的色板作为唯一真相，
//! 同步修复原 `customTheme.ts` 中 `preset-2`/`preset-4` 与 `app.css` 的轻微色值及圆角偏差。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// 通用 RGBA 颜色（0.0..=1.0，与 GPUI `Rgba` / `Hsla` 无损转换）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeRgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl ThemeRgba {
    pub const fn from_u8(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a,
        }
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        let (r, g, b) = parse_hex_rgb(hex)?;
        Some(Self::from_u8(r, g, b, 1.0))
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }
}

/// 4 套内置主题预设标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemePreset {
    Preset1,
    Preset2,
    Preset3,
    Preset4,
}

impl ThemePreset {
    pub const ALL: [ThemePreset; 4] = [
        ThemePreset::Preset1,
        ThemePreset::Preset2,
        ThemePreset::Preset3,
        ThemePreset::Preset4,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Preset1 => "preset-1",
            Self::Preset2 => "preset-2",
            Self::Preset3 => "preset-3",
            Self::Preset4 => "preset-4",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Preset1 => "暖白青",
            Self::Preset2 => "雾灰松",
            Self::Preset3 => "深海夜航",
            Self::Preset4 => "暖砂陶",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "preset-1" => Some(Self::Preset1),
            "preset-2" => Some(Self::Preset2),
            "preset-3" => Some(Self::Preset3),
            "preset-4" => Some(Self::Preset4),
            _ => None,
        }
    }
}

/// 用户可编辑的 14 项颜色字段元信息（key 与 `settings.json` / 导出 JSON 完全一致）。
pub const CUSTOM_THEME_FIELDS: &[(&str, &str)] = &[
    ("background", "主背景"),
    ("background-elevated", "卡片背景"),
    ("background-input", "输入框背景"),
    ("background-data", "日志区背景"),
    ("background-deep", "深层背景"),
    ("foreground", "正文文字"),
    ("foreground-secondary", "次要文字"),
    ("muted-foreground", "弱化文字"),
    ("primary", "主色调"),
    ("rx", "接收 Rx"),
    ("tx", "发送 Tx"),
    ("error", "错误色"),
    ("warning", "警告色"),
    ("border", "边框"),
];

pub const DEFAULT_RADIUS: u8 = 8;

/// 规范化后的 14 色 + 圆角输入模型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomThemePalette {
    pub background: String,
    pub background_elevated: String,
    pub background_input: String,
    pub background_data: String,
    pub background_deep: String,
    pub foreground: String,
    pub foreground_secondary: String,
    pub muted_foreground: String,
    pub primary: String,
    pub rx: String,
    pub tx: String,
    pub error: String,
    pub warning: String,
    pub border: String,
    pub radius: u8,
}

impl CustomThemePalette {
    pub fn preset(preset: ThemePreset) -> Self {
        match preset {
            ThemePreset::Preset1 => Self {
                background: "#F4F1E9".into(),
                background_elevated: "#FBFAF6".into(),
                background_input: "#FFFFFF".into(),
                background_data: "#FBFAF6".into(),
                background_deep: "#EFEBE0".into(),
                foreground: "#3A3A32".into(),
                foreground_secondary: "#605C51".into(),
                muted_foreground: "#6E6A5F".into(),
                primary: "#0F6E56".into(),
                rx: "#3F8F5C".into(),
                tx: "#3B5B8A".into(),
                error: "#B5473A".into(),
                warning: "#C48A2E".into(),
                border: "#E4E0D4".into(),
                radius: DEFAULT_RADIUS,
            },
            ThemePreset::Preset2 => Self {
                background: "#EFEFEC".into(),
                background_elevated: "#FFFFFF".into(),
                background_input: "#FFFFFF".into(),
                background_data: "#FFFFFF".into(),
                background_deep: "#E8E8E4".into(),
                foreground: "#4A4A46".into(),
                foreground_secondary: "#5E5E58".into(),
                muted_foreground: "#686862".into(),
                primary: "#3A5A50".into(),
                rx: "#3F8F5C".into(),
                tx: "#4A5A6A".into(),
                error: "#A8483C".into(),
                warning: "#B8862E".into(),
                border: "#DCDCD7".into(),
                radius: DEFAULT_RADIUS,
            },
            ThemePreset::Preset3 => Self {
                background: "#1B2430".into(),
                background_elevated: "#232E3C".into(),
                background_input: "#283445".into(),
                background_data: "#232E3C".into(),
                background_deep: "#161E2A".into(),
                foreground: "#E5EAEE".into(),
                foreground_secondary: "#D0D8E0".into(),
                muted_foreground: "#B8C2CC".into(),
                primary: "#1D9E75".into(),
                rx: "#3FB37A".into(),
                tx: "#6B9FD9".into(),
                error: "#E0655A".into(),
                warning: "#E0A83E".into(),
                border: "#344150".into(),
                radius: DEFAULT_RADIUS,
            },
            ThemePreset::Preset4 => Self {
                background: "#F2E9DD".into(),
                background_elevated: "#FBF6EE".into(),
                background_input: "#FFFFFF".into(),
                background_data: "#FBF6EE".into(),
                background_deep: "#EDE3D3".into(),
                foreground: "#5C5142".into(),
                foreground_secondary: "#655A4B".into(),
                muted_foreground: "#71644F".into(),
                primary: "#B4653F".into(),
                rx: "#5C9A5E".into(),
                tx: "#5A6B8A".into(),
                error: "#B5473A".into(),
                warning: "#C99A3E".into(),
                border: "#E0D2BC".into(),
                radius: DEFAULT_RADIUS,
            },
        }
    }

    pub fn to_vars_map(&self) -> HashMap<String, String> {
        let mut m = HashMap::with_capacity(15);
        m.insert("background".into(), self.background.clone());
        m.insert("background-elevated".into(), self.background_elevated.clone());
        m.insert("background-input".into(), self.background_input.clone());
        m.insert("background-data".into(), self.background_data.clone());
        m.insert("background-deep".into(), self.background_deep.clone());
        m.insert("foreground".into(), self.foreground.clone());
        m.insert("foreground-secondary".into(), self.foreground_secondary.clone());
        m.insert("muted-foreground".into(), self.muted_foreground.clone());
        m.insert("primary".into(), self.primary.clone());
        m.insert("rx".into(), self.rx.clone());
        m.insert("tx".into(), self.tx.clone());
        m.insert("error".into(), self.error.clone());
        m.insert("warning".into(), self.warning.clone());
        m.insert("border".into(), self.border.clone());
        m.insert("radius".into(), self.radius.to_string());
        m
    }
}

/// 完整解析后的 NeoSerial 语义色板（供 GPUI 直接消费与映射到 `gpui-component::Theme`）。
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedNeoTheme {
    pub is_dark: bool,
    pub background: ThemeRgba,
    pub background_elevated: ThemeRgba,
    pub background_input: ThemeRgba,
    pub background_data: ThemeRgba,
    pub background_deep: ThemeRgba,

    pub foreground: ThemeRgba,
    pub foreground_secondary: ThemeRgba,
    pub muted_foreground: ThemeRgba,

    pub primary: ThemeRgba,
    pub primary_hover: ThemeRgba,
    pub primary_active: ThemeRgba,
    pub primary_foreground: ThemeRgba,

    pub rx: ThemeRgba,
    pub tx: ThemeRgba,
    pub error: ThemeRgba,
    pub error_hover: ThemeRgba,
    pub warning: ThemeRgba,

    pub border: ThemeRgba,
    pub border_subtle: ThemeRgba,
    pub border_strong: ThemeRgba,

    pub overlay_hover: ThemeRgba,
    pub overlay_track: ThemeRgba,
    pub overlay_scrollbar: ThemeRgba,
    pub overlay_scrollbar_hover: ThemeRgba,
    pub overlay_mask: ThemeRgba,

    pub focus_ring: ThemeRgba,
    pub danger_overlay: ThemeRgba,
    pub danger_overlay_hover: ThemeRgba,

    pub search_hit: ThemeRgba,
    pub search_hit_active: ThemeRgba,
    pub search_mark: ThemeRgba,

    pub radius: f32,
    pub radius_sm: f32,
}

/// 校验严格的 `#RRGGBB` 十六进制颜色格式。
pub fn is_hex_color(v: &str) -> bool {
    let bytes = v.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
}

pub fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    if !is_hex_color(hex) {
        return None;
    }
    let r = u8::from_str_radix(&hex[1..3], 16).ok()?;
    let g = u8::from_str_radix(&hex[3..5], 16).ok()?;
    let b = u8::from_str_radix(&hex[5..7], 16).ok()?;
    Some((r, g, b))
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let r = r as f32 / 255.0;
    let g = g as f32 / 255.0;
    let b = b as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, l * 100.0);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if (max - r).abs() < f32::EPSILON {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) / 6.0
    } else if (max - g).abs() < f32::EPSILON {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h * 360.0, s * 100.0, l * 100.0)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let s = s / 100.0;
    let l = l / 100.0;
    let a = s * l.min(1.0 - l);
    let f = |n: f32| -> u8 {
        let k = (n + h / 30.0) % 12.0;
        let val = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (val * 255.0).round().clamp(0.0, 255.0) as u8
    };
    (f(0.0), f(8.0), f(4.0))
}

fn shift_lightness(hex: &str, delta: f32) -> ThemeRgba {
    let (r, g, b) = parse_hex_rgb(hex).unwrap_or((15, 110, 86));
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let (nr, ng, nb) = hsl_to_rgb(h, s, (l + delta).clamp(0.0, 100.0));
    ThemeRgba::from_u8(nr, ng, nb, 1.0)
}

pub fn yiq(hex: &str) -> f32 {
    let (r, g, b) = parse_hex_rgb(hex).unwrap_or((255, 255, 255));
    (r as f32 * 299.0 + g as f32 * 587.0 + b as f32 * 114.0) / 1000.0
}

pub fn relative_luminance(hex: &str) -> f64 {
    let (r, g, b) = parse_hex_rgb(hex).unwrap_or((0, 0, 0));
    let lin = |v: u8| {
        let c = v as f64 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// WCAG 2.1 对比度（1.0..=21.0）。
pub fn contrast_ratio(hex_a: &str, hex_b: &str) -> f64 {
    let a = relative_luminance(hex_a);
    let b = relative_luminance(hex_b);
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    (hi + 0.05) / (lo + 0.05)
}

/// 把用户保存或导入的残缺自定义色表合并到默认底稿上，不改写用户已保存的合法颜色。
pub fn normalize_custom_theme(raw: Option<&HashMap<String, String>>) -> CustomThemePalette {
    let mut base = CustomThemePalette::preset(ThemePreset::Preset1);
    let Some(map) = raw else {
        return base;
    };
    let take = |k: &str, slot: &mut String| {
        if let Some(v) = map.get(k) {
            if is_hex_color(v) {
                *slot = v.to_ascii_uppercase();
            }
        }
    };
    take("background", &mut base.background);
    take("background-elevated", &mut base.background_elevated);
    take("background-input", &mut base.background_input);
    take("background-data", &mut base.background_data);
    take("background-deep", &mut base.background_deep);
    take("foreground", &mut base.foreground);
    take("foreground-secondary", &mut base.foreground_secondary);
    take("muted-foreground", &mut base.muted_foreground);
    take("primary", &mut base.primary);
    take("rx", &mut base.rx);
    take("tx", &mut base.tx);
    take("error", &mut base.error);
    take("warning", &mut base.warning);
    take("border", &mut base.border);
    if let Some(r_str) = map.get("radius") {
        if let Ok(parsed) = r_str.trim().parse::<i32>() {
            base.radius = parsed.clamp(0, 24) as u8;
        }
    }
    base
}

/// 根据主题键（`preset-1..4` 或 `custom`）及自定义色表派生完整语义色板。
pub fn resolve_theme(
    theme_key: &str,
    custom_vars: Option<&HashMap<String, String>>,
) -> ResolvedNeoTheme {
    let palette = if theme_key == "custom" {
        normalize_custom_theme(custom_vars)
    } else {
        CustomThemePalette::preset(ThemePreset::from_key(theme_key).unwrap_or(ThemePreset::Preset1))
    };
    derive_theme(&palette)
}

pub fn derive_theme(p: &CustomThemePalette) -> ResolvedNeoTheme {
    let is_dark = yiq(&p.background) < 128.0;
    let must_hex = |h: &str| ThemeRgba::from_hex(h).unwrap_or(ThemeRgba::from_u8(0, 0, 0, 1.0));
    let primary = must_hex(&p.primary);
    let error = must_hex(&p.error);
    let warning = must_hex(&p.warning);
    let ov = if is_dark {
        ThemeRgba::from_u8(255, 255, 255, 1.0)
    } else {
        ThemeRgba::from_u8(0, 0, 0, 1.0)
    };
    let primary_fg = if yiq(&p.primary) > 160.0 {
        must_hex("#1F2328")
    } else {
        must_hex("#FFFFFF")
    };
    let r = p.radius as f32;
    let r_sm = ((r * 0.6).round() as f32).max(3.0);

    ResolvedNeoTheme {
        is_dark,
        background: must_hex(&p.background),
        background_elevated: must_hex(&p.background_elevated),
        background_input: must_hex(&p.background_input),
        background_data: must_hex(&p.background_data),
        background_deep: must_hex(&p.background_deep),
        foreground: must_hex(&p.foreground),
        foreground_secondary: must_hex(&p.foreground_secondary),
        muted_foreground: must_hex(&p.muted_foreground),
        primary,
        primary_hover: shift_lightness(&p.primary, -6.0),
        primary_active: shift_lightness(&p.primary, -11.0),
        primary_foreground: primary_fg,
        rx: must_hex(&p.rx),
        tx: must_hex(&p.tx),
        error,
        error_hover: shift_lightness(&p.error, -6.0),
        warning,
        border: must_hex(&p.border),
        border_subtle: ov.with_alpha(0.05),
        border_strong: ov.with_alpha(0.14),
        overlay_hover: ov.with_alpha(if is_dark { 0.06 } else { 0.04 }),
        overlay_track: ov.with_alpha(0.16),
        overlay_scrollbar: ov.with_alpha(0.14),
        overlay_scrollbar_hover: ov.with_alpha(0.24),
        overlay_mask: ThemeRgba::from_u8(0, 0, 0, 0.35),
        focus_ring: primary.with_alpha(if is_dark { 0.20 } else { 0.15 }),
        danger_overlay: error.with_alpha(if is_dark { 0.10 } else { 0.08 }),
        danger_overlay_hover: error.with_alpha(if is_dark { 0.18 } else { 0.15 }),
        search_hit: warning.with_alpha(0.06),
        search_hit_active: warning.with_alpha(0.18),
        search_mark: warning.with_alpha(0.35),
        radius: r,
        radius_sm: r_sm,
    }
}

/// 导出主题 JSON 结构（与旧版 `buildThemeFile` 100% 兼容）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThemeFile {
    #[serde(rename = "neoserialTheme")]
    pub neoserial_theme: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub vars: HashMap<String, String>,
}

pub fn build_theme_file(palette: &CustomThemePalette, name: Option<&str>) -> ThemeFile {
    ThemeFile {
        neoserial_theme: 1,
        name: Some(
            name.filter(|s| !s.trim().is_empty())
                .unwrap_or("自定义主题")
                .to_string(),
        ),
        vars: palette.to_vars_map(),
    }
}

/// 解析导入的主题 JSON（兼容完整 `ThemeFile` 与裸 `vars` 对象；至少需包含 1 个合法颜色字段）。
pub fn parse_theme_file(raw: &serde_json::Value) -> Option<CustomThemePalette> {
    let obj = raw.as_object()?;
    let vars_obj = obj
        .get("vars")
        .and_then(|v| v.as_object())
        .unwrap_or(obj);

    let mut map = HashMap::new();
    for (k, v) in vars_obj {
        if let Some(s) = v.as_str() {
            map.insert(k.clone(), s.to_string());
        } else if let Some(n) = v.as_i64() {
            if k == "radius" {
                map.insert(k.clone(), n.to_string());
            }
        }
    }

    let has_any = CUSTOM_THEME_FIELDS
        .iter()
        .any(|(k, _)| map.get(*k).is_some_and(|v| is_hex_color(v)));
    if !has_any {
        return None;
    }
    Some(normalize_custom_theme(Some(&map)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_four_presets_pass_wcag_aa_contrast_on_every_surface() {
        for preset in ThemePreset::ALL {
            let p = CustomThemePalette::preset(preset);
            let surfaces = [
                ("background", p.background.as_str()),
                ("background-elevated", p.background_elevated.as_str()),
                ("background-data", p.background_data.as_str()),
                ("background-input", p.background_input.as_str()),
                ("background-deep", p.background_deep.as_str()),
            ];
            let texts = [
                ("foreground-secondary", p.foreground_secondary.as_str()),
                ("muted-foreground", p.muted_foreground.as_str()),
            ];
            for (t_name, t_hex) in texts {
                for (s_name, s_hex) in surfaces {
                    let ratio = contrast_ratio(t_hex, s_hex);
                    assert!(
                        ratio >= 4.5,
                        "{}: {} ({}) on {} ({}) contrast {:.2} < 4.5",
                        preset.key(),
                        t_name,
                        t_hex,
                        s_name,
                        s_hex,
                        ratio
                    );
                }
            }
        }
    }

    #[test]
    fn normalize_preserves_saved_user_colors_and_clamps_radius() {
        let mut raw = HashMap::new();
        raw.insert("muted-foreground".into(), "#8a8676".into());
        raw.insert("primary".into(), "invalid".into());
        raw.insert("radius".into(), "99".into());

        let normalized = normalize_custom_theme(Some(&raw));
        assert_eq!(normalized.muted_foreground, "#8A8676");
        assert_eq!(normalized.primary, "#0F6E56");
        assert_eq!(normalized.radius, 24);
    }

    #[test]
    fn theme_file_roundtrip_and_raw_vars_import() {
        let p3 = CustomThemePalette::preset(ThemePreset::Preset3);
        let file = build_theme_file(&p3, Some("夜间主题"));
        let val = serde_json::to_value(&file).unwrap();
        let parsed = parse_theme_file(&val).unwrap();
        assert_eq!(parsed, p3);
        assert!(derive_theme(&parsed).is_dark);

        // 兼容裸 vars 对象
        let bare = serde_json::json!({ "background": "#112233", "radius": 12 });
        let bare_parsed = parse_theme_file(&bare).unwrap();
        assert_eq!(bare_parsed.background, "#112233");
        assert_eq!(bare_parsed.radius, 12);

        // 无合法颜色字段应拒绝
        assert!(parse_theme_file(&serde_json::json!({ "foo": "bar" })).is_none());
    }
}
