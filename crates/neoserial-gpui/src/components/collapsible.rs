//! 对应原 `Collapsible.svelte` 与 `SettingsGroup.svelte`：折叠区块与设置分组容器。

use gpui_kit::gpui::{
    div, prelude::FluentBuilder as _, px, AnyElement, App, CursorStyle, ElementId,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, RenderOnce,
    SharedString, Styled as _, Window,
};

use crate::theme::NeoThemeState;

/// 受控折叠区块（标题栏 + 箭头 + 徽章 + 可折叠内容）。
#[derive(IntoElement)]
#[allow(clippy::type_complexity)]
pub struct CollapsibleSection {
    id: ElementId,
    title: SharedString,
    badge: Option<SharedString>,
    open: bool,
    on_toggle: Option<Box<dyn Fn(bool, &mut Window, &mut App) + 'static>>,
    children: Vec<AnyElement>,
}

impl CollapsibleSection {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>, open: bool) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            badge: None,
            open,
            on_toggle: None,
            children: Vec::new(),
        }
    }

    pub fn badge(mut self, badge: impl Into<SharedString>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    pub fn on_toggle(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Box::new(f));
        self
    }

    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }
}

impl RenderOnce for CollapsibleSection {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        let open = self.open;
        let on_toggle = self.on_toggle;

        div()
            .id(self.id)
            .flex()
            .flex_col()
            .rounded(px(p.radius))
            .border_1()
            .border_color(p.border)
            .bg(p.background_elevated)
            .child(
                div()
                    .id("collapsible-header")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_1p5()
                    .cursor(CursorStyle::PointingHand)
                    .when(open, |el| el.border_b_1().border_color(p.border_subtle))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        if let Some(cb) = &on_toggle {
                            cb(!open, window, cx);
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(p.muted_foreground)
                                    .child(if open { "▼" } else { "▶" }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(p.foreground)
                                    .child(self.title),
                            ),
                    )
                    .when_some(self.badge, |el, badge| {
                        el.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(p.background_deep)
                                .text_size(px(11.0))
                                .text_color(p.muted_foreground)
                                .child(badge),
                        )
                    }),
            )
            .when(open, |el| {
                el.child(
                    div()
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children(self.children),
                )
            })
    }
}

/// 对应原 `SettingsGroup.svelte`：设置页卡片分组容器（标题 + 说明 + 子项）。
#[derive(IntoElement)]
pub struct SettingsGroup {
    title: SharedString,
    description: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl SettingsGroup {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            description: None,
            children: Vec::new(),
        }
    }

    pub fn description(mut self, desc: impl Into<SharedString>) -> Self {
        self.description = Some(desc.into());
        self
    }

    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }
}

impl RenderOnce for SettingsGroup {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = &NeoThemeState::global(cx).palette;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(p.radius))
            .border_1()
            .border_color(p.border)
            .bg(p.background_elevated)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(p.foreground)
                            .child(self.title),
                    )
                    .when_some(self.description, |el, desc| {
                        el.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.muted_foreground)
                                .child(desc),
                        )
                    }),
            )
            .child(div().flex().flex_col().gap_2().children(self.children))
    }
}
