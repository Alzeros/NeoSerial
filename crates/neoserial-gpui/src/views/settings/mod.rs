//! 设置窗口由进程管理。复用同一个窗口和草稿，重复打开只更新导航目标。
use crate::app_hub::{AppHub, GlobalAppHub, HubNotification};
use crate::components::NeoTitleBar;
use crate::theme::NeoThemeState;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, relative, size, AnimationExt as _, AnyWindowHandle, App,
    AppContext as _, Bounds, ClipboardItem, Context, Div, Entity, Global, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, WindowBounds,
    WindowOptions,
};
use neoserial_core::{
    services::{command_index, config},
    ui_logic::{
        mcp_setup::{McpClient, McpScope},
        settings_draft::SettingsDraft,
        theme::{CustomThemePalette, ThemePreset},
    },
    GlobalEvent,
};
use serde_json::{json, Value};
use std::collections::HashMap;

mod dialog;
mod extensions;
#[cfg(all(test, windows))]
mod native_test;
mod pages;
mod ui;
use dialog::SettingsDialog;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    About,
    General,
    Baud,
    Logs,
    Appearance,
    Quick,
    Data,
    Manual,
    Mcp,
}

impl Target {
    fn group(self) -> Self {
        match self {
            Self::Baud => Self::General,
            Self::Data | Self::Manual | Self::Mcp => Self::Quick,
            t => t,
        }
    }
}

#[derive(Default)]
struct Panels {
    settings: Option<(AnyWindowHandle, WeakEntity<SettingsDialog>)>,
    pending: Option<Target>,
    #[cfg(test)]
    hidden: bool,
}
impl Global for Panels {}

pub(crate) fn install(cx: &mut App) {
    cx.set_global(Panels::default());
    cx.on_window_closed(|cx, id| {
        let panels = cx.global_mut::<Panels>();
        if panels
            .settings
            .as_ref()
            .is_some_and(|(w, _)| w.window_id() == id)
        {
            panels.settings = None;
            let hub = cx.global::<GlobalAppHub>().0.clone();
            hub.update(cx, |hub, cx| hub.preview_settings(json!({}), cx));
        }
    })
    .detach();
}

pub(super) fn unsaved(cx: &App) -> bool {
    let panels = cx.global::<Panels>();
    panels
        .settings
        .as_ref()
        .and_then(|(_, s)| s.upgrade())
        .is_some_and(|s| s.read(cx).dirty())
}

pub(super) fn saving(cx: &App) -> bool {
    let panels = cx.global::<Panels>();
    panels
        .settings
        .as_ref()
        .and_then(|(_, s)| s.upgrade())
        .is_some_and(|s| s.read(cx).saving)
}

pub(super) fn close_auxiliary(cx: &mut App) {
    if let Some((handle, _)) = cx.global::<Panels>().settings.clone() {
        let _ = handle.update(cx, |_, w, _| w.remove_window());
    }
}

fn options(
    title: &'static str,
    width: f32,
    height: f32,
    min_w: f32,
    min_h: f32,
    cx: &App,
) -> WindowOptions {
    #[cfg(test)]
    let visible = !cx.global::<Panels>().hidden;
    #[cfg(not(test))]
    let visible = true;
    let mut titlebar = NeoTitleBar::title_bar_options();
    titlebar.title = Some(title.into());
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(width), px(height)),
            cx,
        ))),
        window_min_size: Some(size(px(min_w), px(min_h))),
        titlebar: Some(titlebar),
        show: visible,
        focus: visible,
        ..NeoTitleBar::window_options()
    }
}

pub fn open(target: Target, cx: &mut App) {
    if let Some((handle, weak)) = cx.global::<Panels>().settings.clone() {
        if handle
            .update(cx, |_, w, cx| {
                #[cfg(test)]
                let activate = !cx.global::<Panels>().hidden;
                #[cfg(not(test))]
                let activate = true;
                if activate {
                    w.activate_window();
                }
                weak.update(cx, |s, cx| s.navigate(target, w, cx)).is_ok()
            })
            .unwrap_or(false)
        {
            return;
        }
    }
    if cx.global_mut::<Panels>().pending.replace(target).is_some() {
        return;
    }
    let job = gpui_kit::open_window(
        options("设置", 700., 540., 680., 500., cx),
        cx,
        |w, cx| {
            let target = cx
                .global_mut::<Panels>()
                .pending
                .take()
                .unwrap_or(Target::General);
            let view = cx.new(|cx| SettingsDialog::new(target, w, cx));
            cx.global_mut::<Panels>().settings = Some((w.window_handle(), view.downgrade()));
            view
        },
    );
    cx.spawn(async move |cx| {
        if let Err(e) = job.await {
            cx.update(|cx| cx.global_mut::<Panels>().pending = None);
            eprintln!("无法打开设置窗口：{e}");
        }
    })
    .detach();
}

fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(px(12.))
        .text_color(NeoThemeState::global(cx).palette.muted_foreground)
        .child(text.into())
}
