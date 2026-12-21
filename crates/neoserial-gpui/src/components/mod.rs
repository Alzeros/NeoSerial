//! NeoSerial 可复用基础业务控件库（M02 地基，供 M03–M07 全面复用）。
//!
//! 对应原 Svelte `src/components/ui/` 中在用的 6 个核心定制控件：
//! - `neo_select`: 支持悬停设备名提示、越界自动翻转与页脚动作的下拉框（对应 `CustomSelect`）
//! - `connection_button`: 连接/断开 + 自动重连分裂按钮（对应 `ConnectionButton`）
//! - `collapsible`: 折叠区块与设置分组卡片（对应 `Collapsible` / `SettingsGroup`）
//! - `help_popover`: `?` 帮助气泡（点击钉选、外点/Esc 关闭，对应 `SettingsHelp`）
//! - `copy_button`: 定宽不抖动的复制反馈按钮（对应 `CopyFeedback`）
//! - `context_menu`: 视口防裁切浮动右键菜单

pub mod collapsible;
pub mod connection_button;
pub mod context_menu;
pub mod copy_button;
pub mod help_popover;
pub mod motion;
pub mod neo_select;
pub mod neo_ui;
pub mod title_bar;

pub use collapsible::{CollapsibleSection, SettingsGroup};
pub use connection_button::{ConnectionButton, ConnectionButtonAction, ConnectionVisualState};
pub use context_menu::{
    clamp_popup_position, edit_menu_items, exec_edit_menu_action, exec_input_edit_action,
    input_edit_menu_items, render_context_menu, ContextMenuItem, ContextMenuState, EditMenuTarget,
};
pub use copy_button::CopyButton;
pub use help_popover::HelpPopover;
pub use motion::{
    animated_chevron, child_motion_id, ease_out_cubic, ease_out_quad, lerp_f32, lerp_hsla,
    state_spring, with_menu_enter, with_page_enter, with_popover_enter, with_tab_fade,
    with_toast_enter, CollapseReveal, PopoverAnchor, DUR_COLLAPSE, DUR_FAST, DUR_PAGE, DUR_POPOVER,
    DUR_STATUS_PULSE, DUR_TAB_FADE, DUR_TOAST, SPRING_CHEVRON, SPRING_COLLAPSE, SPRING_SMOOTH,
    SPRING_STATE, SPRING_SWITCH,
};
pub use neo_select::{NeoSelect, NeoSelectEvent, NeoSelectOption};
pub use neo_ui::{
    danger_solid_btn, neo_checkbox, neo_icon, neo_switch_track, primary_soft_btn,
    primary_solid_btn, send_mode_chip, tab_chip, tool_btn, tool_sep,
};
pub use title_bar::NeoTitleBar;
