use std::rc::Rc;

use gpui::{
    App, ClickEvent, Div, ElementId, FocusHandle, Hsla, InteractiveElement, MouseButton,
    ParentElement, SharedString, Stateful, Styled, Window, div, prelude::*, px,
};

use crate::theme::{self, ColorMode, Scheme};

use super::{icon, mono};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonStyle {
    Primary,
    Secondary,
}

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    style: ButtonStyle,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    let primary = style == ButtonStyle::Primary;
    let id: ElementId = id.into();
    let hovered = crate::hover::is(&id);
    let base = crate::hover::track(div().id(id.clone()), id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap_1p5()
        .h(px(theme::spacing::CONTROL_H))
        .px_3()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(on_click);
    base.font_family(theme::mono_font())
        .text_size(px(12.))
        .rounded_full()
        .bg(if primary { theme::accent() } else { theme::well() })
        .text_color(if primary { theme::on_accent() } else { theme::text() })
        .when(hovered, |d| {
            if primary {
                d.bg(theme::accent_hover())
            } else {
                d.bg(theme::hover())
            }
        })
        .active(|d| {
            if primary {
                d.bg(theme::accent_hover()).opacity(0.9)
            } else {
                d.bg(theme::hover()).opacity(0.9)
            }
        })
        .child(SharedString::from(label.to_lowercase()))
}

pub fn icon_button(
    id: impl Into<ElementId>,
    icon_name: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    icon_button_tinted(id, icon_name, theme::text(), on_click)
}

pub fn icon_button_tinted(
    id: impl Into<ElementId>,
    icon_name: &str,
    color: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::spacing::CONTROL_H))
        .rounded(theme::radius_md())
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .hover(|s| s.bg(theme::hover()))
        .active(|s| s.bg(if theme::is_light() { theme::marker() } else { theme::accent_soft() }))
        .child(icon(icon_name).text_color(color))
        .on_click(on_click)
}

/// Compact 22×22px icon button for dense headers, toolbars, and banners.
pub fn icon_button_sm(
    id: impl Into<ElementId>,
    icon_name: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    icon_button_sm_tinted(id, icon_name, theme::text_muted(), on_click)
}

/// Compact 22×22px icon button with custom icon color.
pub fn icon_button_sm_tinted(
    id: impl Into<ElementId>,
    icon_name: &str,
    color: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::spacing::CONTROL_SM_H))
        .rounded(theme::radius_sm())
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .hover(|s| s.bg(theme::hover()))
        .active(|s| s.bg(if theme::is_light() { theme::marker() } else { theme::accent_soft() }))
        .child(icon(icon_name).size_3p5().text_color(color))
        .on_click(on_click)
}

pub fn orb_button(
    id: impl Into<ElementId>,
    icon_name: &str,
    size_px: f32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .rounded(theme::radius_md())
        .bg(theme::accent())
        .cursor_pointer()
        .hover(|s| s.bg(theme::accent_hover()))
        .child(icon(icon_name).size(px(size_px * 0.42)).text_color(theme::on_accent()))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(on_click)
}

pub fn toggle(
    id: impl Into<ElementId>,
    on: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .w(px(42.))
        .h(px(24.))
        .p(px(2.))
        .rounded_full()
        .bg(if on { theme::accent() } else { theme::text_dim() })
        .cursor_pointer()
        .hover(|s| s.bg(if on { theme::accent_hover() } else { theme::text_muted() }))
        .when(on, |d| d.justify_end())
        .child(div().size(px(20.)).rounded_full().bg(if on { theme::surface_3() } else { theme::surface_2() }))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_change(!on, window, cx))
}

pub fn tabs<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    items: Vec<(T, SharedString)>,
    selected: T,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let on_select = Rc::new(on_select);
    let id: ElementId = id.into();
    let handles: Vec<FocusHandle> = (0..items.len())
        .map(|i| {
            window
                .use_keyed_state((id.clone(), format!("focus-{i}")), cx, |_, cx| cx.focus_handle())
                .read(cx)
                .clone()
                .tab_stop(true)
        })
        .collect();
    div().id(id).flex().flex_wrap().min_w_0().gap_x_1().children(items.into_iter().enumerate().map(|(i, (value, label))| {
        let active = value == selected;
        let click_select = on_select.clone();
        let key_select = on_select.clone();
        let handle = handles[i].clone();
        let (click_handle, key_handle) = (handle.clone(), handle.clone());
        let (click_value, key_value) = (value.clone(), value);
        mono(12.)
            .id(("tab", i))
            .track_focus(&handle)
            .flex()
            .items_center()
            .justify_center()
            .h(px(28.))
            .px_2p5()
            .rounded_full()
            .border(px(2.))
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| {
                window.focus(&click_handle, cx);
                click_select(click_value.clone(), window, cx);
            })
            .on_key_down(move |ev, window, cx| {
                if ev.keystroke.key == "enter" || ev.keystroke.key == "space" {
                    cx.stop_propagation();
                    window.focus(&key_handle, cx);
                    key_select(key_value.clone(), window, cx);
                }
            })
            .focus_visible(|s| s.border_color(theme::accent()))
            .bg(if active { theme::accent_soft() } else { gpui::transparent_black() })
            .text_color(if active { theme::text() } else { theme::text_muted() })
            .when(active, |d| d.font_weight(gpui::FontWeight::BOLD))
            .when(!active, |d| d.hover(|s| s.bg(theme::hover()).text_color(theme::text())))
            .child(SharedString::from(label.to_lowercase()))
    }))
}

pub fn palette_card(
    theme_id: &str,
    name: &'static str,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let strip = |scheme: Scheme| {
        let (_, pal, _) = theme::resolve(theme_id, scheme);
        div()
            .flex_1()
            .h_full()
            .bg(pal.bg)
            .p_1p5()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().w(px(26.)).h(px(7.)).bg(pal.text))
            .child(div().w(px(34.)).h(px(4.)).bg(pal.text_dim))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .mt_1()
                    .child(div().w(px(16.)).h(px(10.)).bg(pal.accent).border(theme::border_px()).border_color(pal.border))
                    .child(div().w(px(10.)).h(px(10.)).bg(pal.marker).border(theme::border_px()).border_color(pal.border)),
            )
    };
    let preview = div()
        .flex()
        .w(px(180.))
        .h(px(50.))
        .rounded(theme::radius_md())
        .overflow_hidden()
        .border(theme::border_px())
        .border_color(theme::border())
        .child(strip(Scheme::Light))
        .child(strip(Scheme::Dark))
        .child(strip(Scheme::Oled));
    let preview = if selected { preview.shadow(theme::focus_ring()) } else { preview };
    div()
        .id(SharedString::from(format!("palette-{}", theme_id)))
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .rounded(theme::radius_md())
        .cursor_pointer()
        .when(!selected, |d| d.hover(|s| s.bg(theme::hover())))
        .child(preview)
        .child(
            mono(11.)
                .flex()
                .items_center()
                .gap_1p5()
                .font_weight(if selected { gpui::FontWeight::BOLD } else { gpui::FontWeight::NORMAL })
                .text_color(if selected { theme::text() } else { theme::text_muted() })
                .child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .when(selected, |d| d.bg(theme::accent()))
                        .when(!selected, |d| d.bg(theme::text_dim().opacity(0.5))),
                )
                .child(name.to_lowercase()),
        )
        .on_click(on_click)
}

pub fn color_mode_card(
    theme_id: &str,
    mode: ColorMode,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let swatch = |scheme: Scheme| {
        let (_, pal, _) = theme::resolve(theme_id, scheme);
        div()
            .flex_1()
            .h_full()
            .bg(pal.bg)
            .p_2()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(div().w(px(46.)).h(px(8.)).bg(pal.text))
            .child(div().w(px(64.)).h(px(5.)).bg(pal.text_dim))
            .child(
                div()
                    .flex()
                    .gap_1p5()
                    .mt_1()
                    .child(div().w(px(34.)).h(px(12.)).bg(pal.accent).border(theme::border_px()).border_color(pal.border))
                    .child(div().w(px(22.)).h(px(12.)).bg(pal.marker).border(theme::border_px()).border_color(pal.border)),
            )
    };
    let preview = div()
        .flex()
        .w(px(180.))
        .h(px(84.))
        .rounded(theme::radius_md())
        .overflow_hidden()
        .border(theme::border_px())
        .border_color(theme::border());
    let preview = match mode {
        ColorMode::System => preview.child(swatch(Scheme::Light)).child(swatch(Scheme::Dark)),
        ColorMode::Light => preview.child(swatch(Scheme::Light)),
        ColorMode::Dark => preview.child(swatch(Scheme::Dark)),
        ColorMode::Oled => preview.child(swatch(Scheme::Oled)),
    };
    let preview = if selected { preview.shadow(theme::focus_ring()) } else { preview };
    div()
        .id(SharedString::from(format!("mode-{}", mode.id())))
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .rounded(theme::radius_md())
        .cursor_pointer()
        .when(!selected, |d| d.hover(|s| s.bg(theme::hover())))
        .child(preview)
        .child(
            mono(11.)
                .flex()
                .items_center()
                .gap_1p5()
                .font_weight(if selected { gpui::FontWeight::BOLD } else { gpui::FontWeight::NORMAL })
                .text_color(if selected { theme::text() } else { theme::text_muted() })
                .child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .when(selected, |d| d.bg(theme::accent()))
                        .when(!selected, |d| d.bg(theme::text_dim().opacity(0.5))),
                )
                .child(mode.label().to_lowercase()),
        )
        .on_click(on_click)
}
