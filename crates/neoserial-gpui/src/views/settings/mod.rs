//! 设置和主题窗口由进程管理。复用同一个窗口和草稿，重复打开只更新导航目标。
use crate::app_hub::{AppHub, GlobalAppHub, HubNotification};
use crate::components::NeoTitleBar;
use crate::theme::{set_highlight_zone, NeoThemeState};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    Disableable as _, Sizable as _,
};
use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, relative, size, AnyWindowHandle, App, AppContext as _,
    Bounds, ClipboardItem, Context, Div, Entity, Global, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, WeakEntity, Window, WindowBounds, WindowOptions,
};
use neoserial_core::{
    services::{command_index, config},
    ui_logic::{
        mcp_setup::{McpClient, McpScope},
        settings_draft::SettingsDraft,
        theme::{normalize_custom_theme, CustomThemePalette, ThemePreset},
    },
    GlobalEvent,
};
use serde_json::{json, Value};
use std::collections::HashMap;

mod dialog;
mod editor;
mod extensions;
#[cfg(all(test, windows))]
mod native_test;
mod pages;
use dialog::SettingsDialog;
use editor::ThemeEditor;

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

type Managed<T> = (AnyWindowHandle, WeakEntity<T>);
#[derive(Default)]
struct Panels {
    settings: Option<Managed<SettingsDialog>>,
    editor: Option<Managed<ThemeEditor>>,
    pending: Option<Target>,
    opening_editor: bool,
    #[cfg(test)]
    hidden: bool,
}
impl Global for Panels {}

pub(crate) fn install(cx: &mut App) {
    cx.set_global(Panels::default());
    cx.on_window_closed(|cx, id| {
        let panels = cx.global_mut::<Panels>();
        let dialog = panels
            .settings
            .as_ref()
            .is_some_and(|(w, _)| w.window_id() == id);
        let editor = panels
            .editor
            .as_ref()
            .is_some_and(|(w, _)| w.window_id() == id);
        if dialog {
            panels.settings = None;
        }
        if editor {
            panels.editor = None;
        }
        if !dialog && !editor {
            return;
        }
        let hub = cx.global::<GlobalAppHub>().0.clone();
        if editor {
            set_highlight_zone(None, cx);
        }
        hub.update(cx, |hub, cx| {
            if dialog {
                hub.preview_settings(json!({}), cx);
            }
            if editor {
                hub.preview_palette(None, cx);
            }
        });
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
        || panels
            .editor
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
        || panels
            .editor
            .as_ref()
            .and_then(|(_, s)| s.upgrade())
            .is_some_and(|s| s.read(cx).saving)
}

pub(super) fn close_auxiliary(cx: &mut App) {
    let panels = cx.global::<Panels>();
    for handle in [
        panels.editor.as_ref().map(|p| p.0),
        panels.settings.as_ref().map(|p| p.0),
    ]
    .into_iter()
    .flatten()
    {
        let _ = handle.update(cx, |_, w, _| w.remove_window());
    }
}

fn options(title: &'static str, width: f32, cx: &App) -> WindowOptions {
    #[cfg(test)]
    let visible = !cx.global::<Panels>().hidden;
    #[cfg(not(test))]
    let visible = true;
    let mut titlebar = NeoTitleBar::title_bar_options();
    titlebar.title = Some(title.into());
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(width), px(682.)),
            cx,
        ))),
        window_min_size: Some(size(px(width.min(760.)), px(530.))),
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
    let job = gpui_kit::open_window(options("NeoSerial · 设置", 924., cx), cx, |w, cx| {
        let target = cx
            .global_mut::<Panels>()
            .pending
            .take()
            .unwrap_or(Target::General);
        let view = cx.new(|cx| SettingsDialog::new(target, w, cx));
        cx.global_mut::<Panels>().settings = Some((w.window_handle(), view.downgrade()));
        view
    });
    cx.spawn(async move |cx| {
        if let Err(e) = job.await {
            cx.update(|cx| cx.global_mut::<Panels>().pending = None);
            eprintln!("无法打开设置窗口：{e}");
        }
    })
    .detach();
}

fn open_editor(cx: &mut App) {
    if let Some((handle, _)) = cx.global::<Panels>().editor.as_ref() {
        let handle = *handle;
        if handle
            .update(cx, |_, w, cx| {
                #[cfg(test)]
                if cx.global::<Panels>().hidden {
                    return;
                }
                let _ = cx;
                w.activate_window();
            })
            .is_ok()
        {
            return;
        }
    }
    if std::mem::replace(&mut cx.global_mut::<Panels>().opening_editor, true) {
        return;
    }
    let job = gpui_kit::open_window(
        options("NeoSerial · 主题编辑器", 820., cx),
        cx,
        |w, cx| {
            let view = cx.new(|cx| ThemeEditor::new(w, cx));
            let state = cx.global_mut::<Panels>();
            state.opening_editor = false;
            state.editor = Some((w.window_handle(), view.downgrade()));
            view
        },
    );
    cx.spawn(async move |cx| {
        if let Err(e) = job.await {
            cx.update(|cx| cx.global_mut::<Panels>().opening_editor = false);
            eprintln!("无法打开主题编辑器：{e}");
        }
    })
    .detach();
}

fn row() -> Div {
    div().flex().items_center().flex_wrap().gap_2()
}
fn stack() -> Div {
    div().flex().flex_col().gap_2().min_w_0()
}
fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(px(12.))
        .text_color(NeoThemeState::global(cx).palette.muted_foreground)
        .child(text.into())
}
fn card(title: impl Into<SharedString>, cx: &App) -> Div {
    let p = &NeoThemeState::global(cx).palette;
    stack()
        .flex_shrink_0()
        .bg(p.background_elevated)
        .rounded(px(p.radius))
        .p_3()
        .border_1()
        .border_color(p.border_subtle)
        .child(
            div()
                .text_size(px(14.))
                .text_color(p.primary)
                .child(title.into()),
        )
}
fn feedback(message: &Option<Result<String, String>>, cx: &App) -> Div {
    let p = &NeoThemeState::global(cx).palette;
    let el = div().flex_1().min_w_0().text_size(px(12.));
    match message {
        Some(Ok(t)) => el.text_color(p.rx).child(t.clone()),
        Some(Err(e)) => el.text_color(p.error).child(e.clone()),
        None => el,
    }
}
