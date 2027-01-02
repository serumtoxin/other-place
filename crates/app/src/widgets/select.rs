use std::rc::Rc;

use gpui::{
    Anchor, App, ElementId, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, RenderOnce, SharedString, Styled, Window, anchored, deferred, div, prelude::*, px,
};

use crate::theme;

use super::{icon, popover_surface};

#[derive(IntoElement)]
pub struct Select {
    id: ElementId,
    options: Vec<(SharedString, SharedString)>,
    selected: SharedString,
    width: Pixels,
    on_change: Rc<dyn Fn(SharedString, &mut Window, &mut App)>,
    preview_fonts: bool,
    upwards: bool,
    compact: bool,
    quiet: bool,
    over_video: bool,
    trigger_label: Option<SharedString>,
}

impl Select {
    pub fn new(
        id: impl Into<ElementId>,
        options: Vec<(SharedString, SharedString)>,
        selected: impl Into<SharedString>,
        on_change: impl Fn(SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            options,
            selected: selected.into(),
            width: px(200.),
            on_change: Rc::new(on_change),
            preview_fonts: false,
            upwards: false,
            compact: false,
            quiet: false,
            over_video: false,
            trigger_label: None,
        }
    }

    pub fn width(mut self, w: Pixels) -> Self {
        self.width = w;
        self
    }

    pub fn preview_fonts(mut self) -> Self {
        self.preview_fonts = true;
        self
    }

    pub fn upwards(mut self) -> Self {
        self.upwards = true;
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self.upwards = true;
        self
    }

    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    pub fn over_video(mut self) -> Self {
        self.over_video = true;
        self
    }

    pub fn trigger_label(mut self, label: impl Into<SharedString>) -> Self {
        self.trigger_label = Some(label.into());
        self
    }
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = window.use_keyed_state(self.id.clone(), cx, |_, _| false);
        let is_open = *open.read(cx);
        let label = self
            .trigger_label
            .clone()
            .or_else(|| self.options.iter().find(|(v, _)| *v == self.selected).map(|(_, l)| l.clone()))
            .unwrap_or_else(|| self.selected.clone());
        let width = self.width;
        let upwards = self.upwards;
        let compact = self.compact;
        let quiet = self.quiet;
        let over_video = self.over_video;
        let open_toggle = open.clone();
        let open_escape = open.clone();
        let open_close = open.clone();
        let dismiss_key = format!("select:{:?}", self.id);
        let focus_handle = window
            .use_keyed_state((self.id.clone(), "focus"), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone()
            .tab_stop(true);
        let (click_focus, key_focus) = (focus_handle.clone(), focus_handle.clone());
        let key_open = open.clone();
        let key_dismiss = dismiss_key.clone();
        let ink = if is_open {
            theme::on_marker()
        } else if quiet && !over_video {
            theme::text_muted()
        } else {
            theme::text()
        };
        div()
            .id(self.id.clone())
            .relative()
            .flex_none()
            .when(!compact, |d| d.w(width))
            .child(
                div()
                    .id("select-trigger")
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2p5()
                    .h(px(theme::spacing::CONTROL_H))
                    .rounded_full()
                    .cursor_pointer()
                    .text_color(ink)
                    .when(!compact, |d| {
                        d.bg(if is_open { theme::marker() } else { theme::well() })
                            .when(!is_open, |d| d.hover(|s| s.bg(theme::hover())))
                            .text_sm()
                    })
                    .when(compact, |d| {
                        d.gap_1()
                            .font_family(theme::mono_font())
                            .font_weight(if quiet { FontWeight::NORMAL } else { FontWeight::BOLD })
                            .text_size(px(if quiet { 12. } else { 11. }))
                            .bg(if is_open { theme::marker() } else { gpui::transparent_black() })
                            .when(!is_open, |d| d.hover(|s| s.bg(theme::hover())))
                    })
                    .child(div().when(!compact, |d| d.truncate()).child(if compact { SharedString::from(label.to_lowercase()) } else { label }))
                    .child(icon(if compact { "chevron-up" } else { "chevron-down" }).size_3p5().text_color(ink))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        window.focus(&click_focus, cx);
                        if !crate::clicks::just_dismissed(&dismiss_key) {
                            open_toggle.update(cx, |o, _| *o = !*o)
                        }
                    })
                    .on_key_down(move |ev, window, cx| {
                        if ev.keystroke.key == "enter" || ev.keystroke.key == "space" {
                            cx.stop_propagation();
                            window.focus(&key_focus, cx);
                            if !crate::clicks::just_dismissed(&key_dismiss) {
                                key_open.update(cx, |o, _| *o = !*o)
                            }
                        }
                    })
                    .track_focus(&focus_handle)
                    .on_action(move |_: &crate::player_view::ExitFullscreen, _, cx| {
                        if *open_escape.read(cx) {
                            open_escape.update(cx, |o, _| *o = false);
                            cx.stop_propagation();
                        } else {
                            cx.propagate();
                        }
                    })
                    .on_action(move |_: &crate::root::CloseSettings, _, cx| {
                        if *open_close.read(cx) {
                            open_close.update(cx, |o, _| *o = false);
                            cx.stop_propagation();
                        } else {
                            cx.propagate();
                        }
                    })
                    .focus_visible(|s| s.shadow(theme::focus_ring())),
            )
            .when(is_open, |d| {
                let on_change = self.on_change.clone();
                let open_close = open.clone();
                let fonts = self.preview_fonts;
                let selected = self.selected.clone();
                let menu = popover_surface("select-menu")
                    .when(!compact, |d| d.w(width))
                    .when(compact, |d| {
                        d.min_w(px(120.))
                            .font_family(theme::mono_font())
                            .font_weight(if quiet { FontWeight::NORMAL } else { FontWeight::BOLD })
                    })
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .p(px(theme::spacing::POPOVER_MENU_PAD))
                    .on_mouse_down_out({
                        let open = open_close.clone();
                        let key = format!("select:{:?}", self.id);
                        move |_, _, cx| {
                            crate::clicks::dismissed(key.clone());
                            open.update(cx, |o, _| *o = false)
                        }
                    })
                    .children(self.options.into_iter().enumerate().map(|(i, (value, label))| {
                        let on_change = on_change.clone();
                        let open = open_close.clone();
                        let is_sel = value == selected;
                        div()
                            .id(("opt", i))
                            .px_2()
                            .py_1()
                            .rounded(theme::radius_sm())
                            .when(!compact, |d| d.text_sm())
                            .when(compact, |d| d.text_size(px(if quiet { 12. } else { 11. })).whitespace_nowrap())
                            .text_color(if is_sel { theme::on_accent() } else { theme::text() })
                            .when(is_sel, |d| d.bg(theme::accent()))
                            .cursor_pointer()
                            .when(!is_sel, |d| d.hover(|s| s.bg(theme::hover())))
                            .when(fonts && !value.is_empty(), |d| d.font_family(value.clone()))
                            .child(if compact { SharedString::from(label.to_lowercase()) } else { label })
                            .on_click(move |_, window, cx| {
                                open.update(cx, |o, _| *o = false);
                                on_change(value.clone(), window, cx);
                            })
                    }));
                let anchor = anchored()
                    .anchor(if compact {
                        Anchor::BottomRight
                    } else if upwards {
                        Anchor::BottomLeft
                    } else {
                        Anchor::TopLeft
                    })
                    .snap_to_window_with_margin(px(theme::spacing::POPOVER_MARGIN));
                let popup = deferred(if upwards {
                    anchor.child(div().mb(px(theme::spacing::POPOVER_OFFSET)).child(menu))
                } else {
                    anchor.child(div().mt(px(theme::spacing::POPOVER_OFFSET)).child(menu))
                })
                .with_priority(theme::z::POPOVER);
                if compact {
                    d.child(div().absolute().top_0().right_0().child(popup))
                } else {
                    d.child(popup)
                }
            })
    }
}
