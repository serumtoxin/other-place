pub mod channel_search;
pub mod ink;
pub mod input;
mod text;

pub use text::{NAME_MAX, display_name, fit_name, fit_name_quiet, fit_quiet, fit_text, fit_text_as, shorten_name};

use std::rc::Rc;

use gpui::{
    Anchor, AnyView, App, Bounds, ClickEvent, Div, ElementId, FontWeight, Hsla, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render,
    RenderOnce, SharedString, Stateful, Styled, Svg, Window, anchored, canvas, deferred, div,
    point, prelude::*, px, quad, size, svg,
};

use crate::theme::{self, ColorMode, Scheme};

pub fn img_id(prefix: &'static str, url: &str) -> ElementId {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    ElementId::NamedInteger(prefix.into(), h.finish())
}

pub fn framed_img(url: impl Into<SharedString>, frame_radius: Pixels, border: f32) -> gpui::Img {
    let url: SharedString = url.into();
    crate::images::img(url).size_full().rounded(theme::inner_radius(frame_radius, border)).object_fit(gpui::ObjectFit::Cover)
}

pub fn icon(name: &str) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size_4()
        .flex_none()
        .text_color(theme::text_muted())
}

pub fn display_text(text: impl Into<SharedString>, size: f32) -> Div {
    let t: SharedString = text.into();
    let (t, size) = (SharedString::from(t.to_lowercase()), if size < 16. { size + 3. } else { size });
    let d = div()
        .font_family(theme::display_font())
        .font_weight(theme::display_weight())
        .text_size(px(size));
    d.child(t)
}

pub fn label_text(text: impl Into<SharedString>, size: f32) -> Div {
    let t: SharedString = text.into();
    div()
        .font_family(theme::mono_font())
        .font_weight(FontWeight::BOLD)
        .text_size(px(size))
        .child(SharedString::from(t.to_uppercase()))
}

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
        .h(px(30.))
        .px_3()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(on_click);
    base
            .font_family(theme::mono_font())
            .text_size(px(12.))
            .rounded(theme::radius_sm())
            .border_1()
            .border_color(if primary { theme::accent() } else { theme::border() })
            .bg(if primary { theme::accent() } else { gpui::transparent_black() })
            .text_color(if primary { theme::on_accent() } else { theme::text() })
            .when(hovered, |d| if primary { d.bg(theme::accent_hover()) } else { d.bg(theme::hover()).border_color(theme::text_dim()) })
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
        .size(px(30.))
        .rounded(theme::radius_sm())
        .border(px(theme::border_w()))
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(icon(icon_name).text_color(color))
        .on_click(on_click);
    b.hover(|s| s.border_color(theme::border()).bg(theme::surface_2())).active(|s| s.bg(if theme::is_light() { theme::marker() } else { theme::accent_soft() }))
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
        .border(px(theme::border_w()))
        .border_color(theme::border())
        .bg(theme::accent())
        .cursor_pointer()
        .hover(|s| s.bg(theme::accent_hover()))
        .child(icon(icon_name).size(px(size_px * 0.42)).text_color(theme::on_accent()))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(on_click)
}

pub fn panel() -> Div {
    div()
        .relative()
        .rounded(theme::radius_md())
        .bg(theme::surface())
        .border(px(theme::border_w()))
        .border_color(theme::border())
}

pub fn lcd(text: impl Into<SharedString>) -> Div {
    div().flex().items_center().h(px(22.)).font_family(theme::mono_font()).text_size(px(12.)).text_color(theme::text_muted()).child(text.into())
}

pub fn media_label(text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .px_1p5()
        .h(px(20.))
        .rounded(theme::radius_sm())
        .bg(gpui::black().opacity(0.78))
        .font_family(theme::mono_font())
        .font_weight(FontWeight::BOLD)
        .text_size(px(11.))
        .text_color(gpui::white())
        .child(text.into())
}

pub fn chip(text: impl Into<SharedString>) -> Div {
    let d = div().flex().items_center().px_1p5().h(px(20.)).text_xs().text_color(theme::text_muted());
    let text: SharedString = text.into();
    d.rounded(theme::radius_sm())
        .border_1()
        .border_color(theme::border())
        .font_family(theme::mono_font())
        .text_size(px(11.))
        .child(SharedString::from(text.to_lowercase()))
}

pub fn link_chip(text: impl Into<SharedString>) -> Div {
    chip(text).text_color(theme::readable_on(theme::accent_hover(), theme::surface(), 4.5))
}

pub fn backdrop() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds: Bounds<Pixels>, _, window, cx| {
            let pal = theme::p();
            let dot = pal.dots;
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let at = |x: f32, y: f32, bw: f32, bh: f32| Bounds::new(point(bounds.left() + px(x), bounds.top() + px(y)), size(px(bw), px(bh)));
            let screen = window.display(cx).map(|d| d.bounds().size).unwrap_or(bounds.size);
            let side = (f32::from(screen.width.max(screen.height)) * 0.8).max(640.);
            let field = at(w - side * 0.62, h - side * 0.66, side, side);
            let sf = window.scale_factor();
            let k = sf * 2.;
            let small = Bounds::new(field.origin, size(field.size.width / k, field.size.height / k));
            let o = field.origin.scale(sf);
            let up = gpui::TransformationMatrix::unit().translate(o).scale(size(k, k)).translate(field.origin.scale(-sf));
            window.paint_svg(small, "ax/art/topo.svg".into(), None, up, dot.opacity(if theme::is_light() { 0.16 } else { 0.11 }), cx).ok();
            let unit = side / 118.;
            let r = 8.8 * unit;
            let dot_at = at(w - side * 0.62 + (89.2 + 6.) * unit - r, h - side * 0.66 + (56.9 - 0.3) * unit - r, r * 2., r * 2.);
            window.paint_quad(quad(dot_at, px(r), theme::accent().opacity(0.22), px(0.), gpui::transparent_black(), Default::default()));
        },
    )
    .absolute()
    .inset_0()
}

pub struct Tooltip {
    text: SharedString,
    subtitle: Option<SharedString>,
}

impl Tooltip {
    pub fn view(text: impl Into<SharedString>, cx: &mut App) -> AnyView {
        let text = text.into();
        cx.new(|_| Tooltip { text, subtitle: None }).into()
    }

    pub fn with_subtitle(text: impl Into<SharedString>, subtitle: impl Into<SharedString>, cx: &mut App) -> AnyView {
        let text = text.into();
        let subtitle = Some(subtitle.into());
        cx.new(|_| Tooltip { text, subtitle }).into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(TOOLTIP_W))
            .flex()
            .rounded(theme::radius_sm())
            .bg(theme::bg())
            .border_1()
            .border_color(theme::border())
            .overflow_hidden()
            .child(div().w(px(2.)).flex_none().bg(theme::accent()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px_2()
                    .py_1()
                    .font_family(theme::mono_font())
                    .text_size(px(11.))
                    .text_color(theme::text())
                    .child(text::wrapped(self.text.clone(), px(TOOLTIP_TEXT_W)))
                    .when_some(self.subtitle.clone(), |d, s| d.child(div().text_color(theme::text_dim()).child(text::wrapped(s, px(TOOLTIP_TEXT_W))))),
            )
    }
}

const TOOLTIP_W: f32 = 320.;
const TOOLTIP_TEXT_W: f32 = TOOLTIP_W - 2. - 2. - 16.;

pub struct ImageTooltip {
    pub url: SharedString,
    pub title: SharedString,
    pub subtitle: SharedString,
    pub height: Pixels,
}

impl ImageTooltip {
    pub fn view(url: impl Into<SharedString>, title: impl Into<SharedString>, subtitle: impl Into<SharedString>, height: Pixels, cx: &mut App) -> AnyView {
        let (url, title, subtitle) = (url.into(), title.into(), subtitle.into());
        cx.new(|_| ImageTooltip { url, title, subtitle, height }).into()
    }
}

impl Render for ImageTooltip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        tooltip_card(Some(self.url.to_string()), self.title.to_string(), self.subtitle.to_string(), self.height)
    }
}

const CARD_TEXT_W: f32 = 280. - 16. - 2.;

pub fn tooltip_card(image: Option<String>, title: String, subtitle: String, height: Pixels) -> gpui::AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .p_2()
        .max_w(px(280.))
        .rounded(theme::radius_sm())
        .bg(theme::surface_2())
        .border(px(theme::border_w()))
        .border_color(theme::border())
        .when_some(image, |d, url| {
            let id = img_id("tooltip-image", &url);
            d.child(crate::images::img(url).id(id).h(height))
        })
        .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(theme::text()).text_center().child(text::wrapped(title, px(CARD_TEXT_W))))
        .child(div().text_xs().text_color(theme::text_muted()).text_center().child(text::wrapped(subtitle, px(CARD_TEXT_W))))
        .into_any_element()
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
        .border(px(theme::border_w()))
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

#[derive(IntoElement)]
pub struct Slider {
    id: ElementId,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    width: Option<Pixels>,
    on_change: Rc<dyn Fn(f32, &mut Window, &mut App)>,
    scrub_label: Option<Rc<dyn Fn(f32) -> String>>,
    marks: Vec<(f32, Hsla)>,
}

impl Slider {
    pub fn new(
        id: impl Into<ElementId>,
        value: f32,
        min: f32,
        max: f32,
        on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            value,
            min,
            max,
            step: 0.0,
            width: None,
            on_change: Rc::new(on_change),
            scrub_label: None,
            marks: Vec::new(),
        }
    }

    pub fn marks(mut self, marks: Vec<(f32, Hsla)>) -> Self {
        self.marks = marks;
        self
    }

    pub fn scrub(mut self, label: impl Fn(f32) -> String + 'static) -> Self {
        self.scrub_label = Some(Rc::new(label));
        self
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    pub fn width(mut self, w: Pixels) -> Self {
        self.width = Some(w);
        self
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let drag = window.use_keyed_state(self.id.clone(), cx, |_, _| None::<f32>);
        let last_bounds = window.use_keyed_state(ElementId::from(SharedString::from(format!("{:?}-bounds", self.id))), cx, |_, _| None::<Bounds<Pixels>>);
        let (min, max, step) = (self.min, self.max.max(self.min), self.step);
        let scrubbing = self.scrub_label.is_some();
        let preview = drag.read(cx).filter(|_| scrubbing);
        let shown = preview.unwrap_or(self.value);
        let range = (max - min).max(f32::EPSILON);
        let frac = ((shown - min) / range).clamp(0.0, 1.0);
        let frac = if frac.is_finite() { frac } else { 0.0 };
        let on_change = self.on_change.clone();
        let marks: Vec<(f32, Hsla)> = self.marks.iter().map(|(v, c)| (((v - min) / range).clamp(0.0, 1.0), *c)).collect();
        let base = div().id(self.id.clone()).relative().h(px(20.)).flex_none();
        let base = match self.width {
            Some(w) => base.w(w),
            None => base.w_full(),
        };
        let bubble = preview.zip(self.scrub_label.clone()).zip(*last_bounds.read(cx)).map(|((v, label), b)| {
            let knob = px(8.);
            let x = b.left() + knob + (b.size.width - knob * 2.) * frac;
            gpui::deferred(
                gpui::anchored().position(point(x - px(32.), b.top() - px(30.))).child(
                    div()
                        .w(px(64.))
                        .py_0p5()
                        .flex()
                        .justify_center()
                        .rounded(theme::radius_sm())
                        .bg(theme::marker())
                        .border_1()
                        .border_color(theme::border())
                        .font_family(theme::mono_font())
                        .text_size(px(11.))
                        .text_color(theme::on_marker())
                        .child(label(v)),
                ),
            )
            .with_priority(4)
        });
        base.cursor_pointer()
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |bounds: Bounds<Pixels>, _, window, cx| {
                        if *last_bounds.read(cx) != Some(bounds) {
                            last_bounds.update(cx, |b, _| *b = Some(bounds));
                        }
                        let pal = theme::p();
                        let track_h = px(8.);
                        let cy = bounds.center().y;
                        let knob = px(8.);
                        let inner_left = bounds.left() + knob;
                        let inner_w = (bounds.size.width - knob * 2.).max(px(1.));
                        let track = Bounds::new(point(bounds.left(), cy - track_h / 2.), size(bounds.size.width, track_h));
                        window.paint_quad(quad(track, px(1.), pal.well, px(theme::border_w()), pal.border, Default::default()));
                        if frac > 0.0 {
                            let filled = Bounds::new(track.origin, size(knob + inner_w * frac, track_h));
                            window.paint_quad(quad(filled, px(1.), pal.accent, px(theme::border_w()), pal.border, Default::default()));
                        }
                        for (f, color) in &marks {
                            let x = inner_left + inner_w * *f;
                            let tick = Bounds::new(point(x - px(1.5), cy - px(8.)), size(px(3.), px(16.)));
                            window.paint_quad(quad(tick, px(1.), *color, px(1.), pal.border, Default::default()));
                        }
                        let kx = inner_left + inner_w * frac;
                        let thumb = Bounds::new(point(kx - knob, cy - knob), size(knob * 2., knob * 2.));
                        let shadow = Bounds::new(point(kx - knob + px(2.), cy - knob + px(2.)), size(knob * 2., knob * 2.));
                        window.paint_quad(quad(shadow, px(1.), pal.shadow, px(0.), gpui::transparent_black(), Default::default()));
                        window.paint_quad(quad(thumb, px(1.), pal.surface_2, px(theme::border_w()), pal.border, Default::default()));

                        let value_at = move |x: Pixels| -> f32 {
                            let f = ((x - inner_left) / inner_w).clamp(0.0, 1.0);
                            let f = if f.is_finite() { f } else { 0.0 };
                            let mut v = min + f * (max - min);
                            if step > 0.0 {
                                v = (v / step).round() * step;
                            }
                            v.max(min).min(max)
                        };
                        {
                            let drag = drag.clone();
                            let on_change = on_change.clone();
                            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                                if phase.bubble() && e.button == MouseButton::Left && bounds.contains(&e.position) {
                                    cx.stop_propagation();
                                    let v = value_at(e.position.x);
                                    drag.update(cx, |d, cx| {
                                        *d = Some(v);
                                        cx.notify();
                                    });
                                    if !scrubbing {
                                        on_change(v, window, cx);
                                    }
                                }
                            });
                        }
                        {
                            let drag = drag.clone();
                            let on_change = on_change.clone();
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                                if phase.bubble() && drag.read(cx).is_some() && e.dragging() {
                                    let v = value_at(e.position.x);
                                    if drag.read(cx) == &Some(v) {
                                        return;
                                    }
                                    drag.update(cx, |d, cx| {
                                        *d = Some(v);
                                        cx.notify();
                                    });
                                    if !scrubbing {
                                        on_change(v, window, cx);
                                    }
                                }
                            });
                        }
                        {
                            let drag = drag.clone();
                            window.on_mouse_event(move |_: &MouseUpEvent, _, window, cx| {
                                let Some(v) = *drag.read(cx) else { return };
                                drag.update(cx, |d, cx| {
                                    *d = None;
                                    cx.notify();
                                });
                                if scrubbing {
                                    on_change(v, window, cx);
                                }
                            });
                        }
                    },
                )
                .size_full(),
            )
            .children(bubble)
    }
}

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
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = window.use_keyed_state(self.id.clone(), cx, |_, _| false);
        let is_open = *open.read(cx);
        let label = self
            .options
            .iter()
            .find(|(v, _)| *v == self.selected)
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| self.selected.clone());
        let width = self.width;
        let upwards = self.upwards;
        let compact = self.compact;
        let open_toggle = open.clone();
        let dismiss_key = format!("select:{:?}", self.id);
        let ink = if is_open { theme::on_marker() } else { theme::text() };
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
                    .px_2()
                    .h(px(30.))
                    .rounded(theme::radius_sm())
                    .border(px(theme::border_w()))
                    .cursor_pointer()
                    .text_color(ink)
                    .when(!compact, |d| {
                        d.bg(if is_open { theme::marker() } else { theme::surface_2() })
                            .border_color(theme::border())
                            .text_sm()
                    })
                    .when(compact, |d| {
                        d.gap_1()
                            .font_family(theme::mono_font())
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(11.))
                            .bg(if is_open { theme::marker() } else { gpui::transparent_black() })
                            .border_color(if is_open { theme::border() } else { gpui::transparent_black() })
                            .when(!is_open, |d| d.hover(|s| s.border_color(theme::border()).bg(theme::surface_2())))
                    })
                    .child(div().when(!compact, |d| d.truncate()).child(if compact { SharedString::from(label.to_lowercase()) } else { label }))
                    .child(icon(if compact { "chevron-up" } else { "chevron-down" }).size_3p5().text_color(ink))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        if !crate::clicks::just_dismissed(&dismiss_key) {
                            open_toggle.update(cx, |o, _| *o = !*o)
                        }
                    }),
            )
            .when(is_open, |d| {
                let on_change = self.on_change.clone();
                let open_close = open.clone();
                let fonts = self.preview_fonts;
                let selected = self.selected.clone();
                let menu = div()
                    .id("select-menu")
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(!compact, |d| d.w(width))
                    .when(compact, |d| d.min_w(px(120.)).font_family(theme::mono_font()).font_weight(FontWeight::BOLD))
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .p_1()
                    .rounded(theme::radius_sm())
                    .bg(theme::surface_2())
                    .border(px(theme::border_w()))
                    .border_color(theme::border())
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
                            .when(compact, |d| d.text_size(px(11.)).whitespace_nowrap())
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
                    .snap_to_window_with_margin(px(8.));
                let popup = deferred(if upwards {
                    anchor.child(div().mb_1p5().child(menu))
                } else {
                    anchor.child(div().mt_1p5().child(menu))
                })
                .with_priority(1);
                if compact {
                    d.child(div().absolute().top_0().right_0().child(popup))
                } else {
                    d.child(popup)
                }
            })
    }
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
        div()
            .id(("tab", i))
            .flex()
            .items_center()
            .h(px(28.))
            .font_family(theme::mono_font())
            .text_size(px(12.))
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

fn avatar_inner(url: SharedString, size: Pixels) -> Div {
    div()
        .size_full()
        .rounded_full()
        .overflow_hidden()
        .bg(theme::well())
        .when(!url.is_empty(), |d| {
            d.child(crate::images::img(sized_picture(&url, size)).size_full().rounded_full().object_fit(gpui::ObjectFit::Cover))
        })
}

fn sized_picture(url: &SharedString, size: Pixels) -> SharedString {
    if !url.contains("static-cdn.jtvnw.net/") || !url.contains("profile_image") {
        return url.clone();
    }
    let want = match f32::from(size) {
        s if s <= 35. => "70x70",
        s if s <= 75. => "150x150",
        _ => "300x300",
    };
    let Some(dot) = url.rfind('.') else { return url.clone() };
    let Some(dash) = url[..dot].rfind('-') else { return url.clone() };
    let dims = &url[dash + 1..dot];
    if !matches!(dims, "28x28" | "50x50" | "70x70" | "150x150" | "300x300" | "600x600") || dims == want {
        return url.clone();
    }
    format!("{}{want}{}", &url[..dash + 1], &url[dot..]).into()
}

pub fn avatar(url: impl Into<SharedString>, size: Pixels) -> Div {
    div()
        .size(size)
        .flex_none()
        .rounded_full()
        .border(px(theme::border_w()))
        .border_color(theme::border())
        .child(avatar_inner(url.into(), size))
}

pub fn portrait(url: impl Into<SharedString>, size: Pixels, live: bool) -> Div {
    let ring = if live { theme::live() } else { theme::border() };
    div()
        .relative()
        .size(size)
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(ring)
        .bg(theme::bg())
        .p(px(5.))
        .child(avatar_inner(url.into(), size))
        .when(live, |d| {
            d.child(
                div().absolute().left_0().right_0().bottom(px(-8.)).flex().justify_center().child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(16.))
                        .px(px(6.))
                        .bg(theme::live())
                        .font_family(theme::mono_font())
                        .text_size(px(9.5))
                        .text_color(gpui::white())
                        .child("live"),
                ),
            )
        })
}

pub fn live_avatar(url: impl Into<SharedString>, size: Pixels, live: bool) -> Div {
    let url: SharedString = url.into();
    if !live {
        return avatar(url, size);
    }
    div()
        .size(size)
        .flex_none()
        .rounded_full()
        .border(px(theme::border_w() + 0.5))
        .border_color(theme::live())
        .p(px(1.))
        .child(avatar_inner(url, size))
}

pub fn section_title(text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().flex_none().font_family(theme::mono_font()).text_size(px(11.)).text_color(theme::text_muted()).child(SharedString::from(text.to_uppercase())))
        .child(div().flex_1().h(px(1.)).bg(theme::border()))
}

pub fn page_title(text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().font_family(theme::mono_font()).text_size(px(11.)).text_color(theme::text_dim()).child(SharedString::from(format!("other.place / {}", text.to_lowercase()))))
        .child(display_text(text, crate::pages::cards::heading_size(38.)).text_color(theme::text()))
}

pub fn empty_state(text: impl Into<SharedString>) -> Div {
    empty_state_with(ink::searching(210.), text.into())
}

pub fn empty_state_with(art: impl IntoElement, text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_4()
        .py_10()
        .child(art)
        .map(|d| {
            let lower = text.to_lowercase();
            match lower.split_once(". ") {
                Some((head, rest)) => d
                    .child(display_text(format!("{head}."), 20.).text_center().text_color(theme::text_muted()))
                    .child(div().max_w(px(280.)).font_family(theme::mono_font()).text_size(px(11.5)).line_height(px(18.)).text_center().text_color(theme::text_dim()).child(rest.to_string())),
                None => d.child(display_text(lower, 20.).text_center().text_color(theme::text_muted())),
            }
        })
}

pub fn pill(text: impl Into<SharedString>, bg: impl Into<Hsla>, _fg: impl Into<Hsla>) -> Div {
    let bg: Hsla = bg.into();
    let tint = if bg.s < 0.15 { theme::text_muted() } else { theme::readable_on(bg, theme::bg(), 4.5) };
    div()
        .flex()
        .flex_none()
        .items_center()
        .px(px(5.))
        .h(px(16.))
        .rounded(theme::radius_sm())
        .border_1()
        .border_color(tint.opacity(0.6))
        .text_color(tint)
        .font_family(theme::mono_font())
        .text_size(px(10.))
        .child(SharedString::from(text.into().to_lowercase()))
}

pub fn figure(label: &'static str, value: String, tint: Option<Hsla>, divider: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .justify_center()
        .gap_0p5()
        .w(px(88.))
        .flex_none()
        .px_3()
        .h_full()
        .when(divider, |d| d.border_l_1().border_color(theme::border()))
        .child(display_text(label, 8.).text_color(theme::text_dim()))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .font_family(theme::mono_font())
                .text_size(px(16.))
                .line_height(px(18.))
                .text_color(theme::text())
                .when_some(tint, |d, c| d.child(div().size(px(6.)).rounded_full().bg(c)))
                .child(value),
        )
}

pub fn following_badge() -> Div {
    let ink = theme::readable_on(theme::accent(), theme::bg(), 4.5);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .px(px(5.))
        .h(px(16.))
        .rounded(theme::radius_sm())
        .border_1()
        .border_color(ink.opacity(0.6))
        .text_color(ink)
        .font_family(theme::mono_font())
        .text_size(px(10.))
        .child(icon("heart-filled").size(px(8.)).text_color(ink))
        .child("following")
}

pub fn verified(size: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(theme::accent())
        .child(icon("check").size(px(size * 0.66)).text_color(theme::on_accent()))
}

pub fn live_badge() -> Div {
    let red = theme::readable_on(theme::live(), theme::bg(), 4.5);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .px(px(5.))
        .h(px(16.))
        .rounded(theme::radius_sm())
        .border_1()
        .border_color(red.opacity(0.6))
        .text_color(red)
        .font_family(theme::mono_font())
        .text_size(px(10.))
        .child(div().size(px(5.)).rounded_full().bg(theme::live()))
        .child("live")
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
                    .child(div().w(px(34.)).h(px(12.)).bg(pal.accent).border_1().border_color(pal.border))
                    .child(div().w(px(22.)).h(px(12.)).bg(pal.marker).border_1().border_color(pal.border)),
            )
    };
    let preview = div()
        .flex()
        .w(px(180.))
        .h(px(84.))
        .rounded(theme::radius_sm())
        .overflow_hidden()
        .border(px(theme::border_w()))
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
        .border_1()
        .border_color(if selected { theme::accent() } else { gpui::transparent_black() })
        .cursor_pointer()
        .when(!selected, |d| d.hover(|s| s.bg(theme::hover())))
        .child(preview)
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .font_family(theme::mono_font())
                .text_size(px(11.5))
                .text_color(if selected { theme::text() } else { theme::text_muted() })
                .child(div().size(px(6.)).rounded_full().when(selected, |d| d.bg(theme::accent())).when(!selected, |d| d.border_1().border_color(theme::text_dim())))
                .child(mode.label().to_lowercase()),
        )
        .on_click(on_click)
}

pub fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn format_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

pub fn relative_time(rfc3339: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(rfc3339) else { return String::new() };
    relative_from_unix(t.timestamp())
}

pub fn relative_from_unix(ts: i64) -> String {
    let secs = (chrono::Utc::now().timestamp() - ts).max(0);
    let (n, unit) = match secs {
        0..=59 => return "just now".into(),
        60..=3599 => (secs / 60, "minute"),
        3600..=86399 => (secs / 3600, "hour"),
        86400..=2_591_999 => (secs / 86400, "day"),
        2_592_000..=31_535_999 => (secs / 2_592_000, "month"),
        _ => (secs / 31_536_000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

pub fn uptime(started_at: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(started_at) else { return String::new() };
    let secs = (chrono::Utc::now().timestamp() - t.timestamp()).max(0);
    format!("{}:{:02}", secs / 3600, (secs / 60) % 60)
}
