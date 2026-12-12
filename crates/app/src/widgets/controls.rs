use std::rc::Rc;

use gpui::{
    App, ClickEvent, Div, ElementId, Hsla, MouseButton, ParentElement, SharedString, Stateful,
    Styled, Window, div, prelude::*, px,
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
        .rounded(theme::radius_sm())
        .border(theme::border_px())
        .border_color(if primary { theme::accent() } else { theme::border() })
        .bg(if primary { theme::accent() } else { gpui::transparent_black() })
        .text_color(if primary { theme::on_accent() } else { theme::text() })
        .when(hovered, |d| {
            if primary {
                d.bg(theme::accent_hover())
            } else {
                d.bg(theme::hover()).border_color(theme::text_dim())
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
    let b = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::spacing::CONTROL_H))
        .rounded(theme::radius_sm())
        .border(theme::border_px())
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(icon(icon_name).text_color(color))
        .on_click(on_click);
    b.hover(|s| s.border_color(theme::border()).bg(theme::surface_2()))
        .active(|s| s.bg(if theme::is_light() { theme::marker() } else { theme::accent_soft() }))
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
        .border(theme::border_px())
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .hover(|s| s.border_color(theme::border()).bg(theme::surface_2()))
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
        .rounded(theme::radius_sm())
        .border(theme::border_px())
        .border_color(theme::border())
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
        .w(px(44.))
        .h(px(24.))
        .p(px(2.))
        .rounded(theme::radius_sm())
        .border(theme::border_px())
        .border_color(theme::border())
        .cursor_pointer()
        .bg(if on { theme::accent() } else { theme::well() })
        .when(on, |d| d.justify_end())
        .child(
            div()
                .size(px(16.))
                .rounded(theme::inner_radius(theme::radius_sm(), theme::border_w() + 2.))
                .bg(if on { theme::surface_2() } else { theme::text_dim() })
                .border(px(if on { theme::border_w() } else { 0. }))
                .border_color(theme::border()),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_change(!on, window, cx))
}

pub fn tabs<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    items: Vec<(T, SharedString)>,
    selected: T,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let on_select = Rc::new(on_select);
    div().id(id).flex().flex_wrap().min_w_0().gap_x_4().children(items.into_iter().enumerate().map(|(i, (value, label))| {
        let active = value == selected;
        let on_select = on_select.clone();
        mono(12.)
            .id(("tab", i))
            .flex()
            .items_center()
            .h(px(28.))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| on_select(value.clone(), window, cx))
            .border_b(px(2.))
            .border_color(if active { theme::accent() } else { gpui::transparent_black() })
            .text_color(if active { theme::text() } else { theme::text_muted() })
            .when(!active, |d| d.hover(|s| s.text_color(theme::text()).border_color(theme::border())))
            .child(SharedString::from(label.to_lowercase()))
    }))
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
        .rounded(theme::radius_sm())
        .overflow_hidden()
        .border(theme::border_px())
        .border_color(theme::border());
    let preview = match mode {
        ColorMode::System => preview.child(swatch(Scheme::Light)).child(swatch(Scheme::Dark)),
        ColorMode::Light => preview.child(swatch(Scheme::Light)),
        ColorMode::Dark => preview.child(swatch(Scheme::Dark)),
        ColorMode::Oled => preview.child(swatch(Scheme::Oled)),
    };
    div()
        .id(SharedString::from(format!("mode-{}", mode.id())))
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .rounded(theme::radius_md())
        .border(theme::border_px())
        .border_color(if selected { theme::accent() } else { gpui::transparent_black() })
        .cursor_pointer()
        .when(!selected, |d| d.hover(|s| s.bg(theme::hover())))
        .child(preview)
        .child(
            mono(11.5)
                .flex()
                .items_center()
                .gap_1p5()
                .text_color(if selected { theme::text() } else { theme::text_muted() })
                .child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .when(selected, |d| d.bg(theme::accent()))
                        .when(!selected, |d| d.border(theme::border_px()).border_color(theme::text_dim())),
                )
                .child(mode.label().to_lowercase()),
        )
        .on_click(on_click)
}
