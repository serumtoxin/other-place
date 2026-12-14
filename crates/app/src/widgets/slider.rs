use std::rc::Rc;

use gpui::{
    App, Bounds, ElementId, Hsla, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, RenderOnce, SharedString, Styled, Window, canvas, div,
    point, prelude::*, px, quad, size,
};

use crate::theme;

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
    spans: Vec<(f32, f32, Hsla)>,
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
            spans: Vec::new(),
        }
    }

    pub fn marks(mut self, marks: Vec<(f32, Hsla)>) -> Self {
        self.marks = marks;
        self
    }

    pub fn spans(mut self, spans: Vec<(f32, f32, Hsla)>) -> Self {
        self.spans = spans;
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
        let last_bounds = window.use_keyed_state(
            ElementId::from(SharedString::from(format!("{:?}-bounds", self.id))),
            cx,
            |_, _| None::<Bounds<Pixels>>,
        );
        let (min, max, step) = (self.min, self.max.max(self.min), self.step);
        let scrubbing = self.scrub_label.is_some();
        let preview = drag.read(cx).filter(|_| scrubbing);
        let shown = preview.unwrap_or(self.value);
        let range = (max - min).max(f32::EPSILON);
        let frac = ((shown - min) / range).clamp(0.0, 1.0);
        let frac = if frac.is_finite() { frac } else { 0.0 };
        let on_change = self.on_change.clone();
        let marks: Vec<(f32, Hsla)> = self.marks.iter().map(|(v, c)| (((v - min) / range).clamp(0.0, 1.0), *c)).collect();
        let spans: Vec<(f32, f32, Hsla)> = self
            .spans
            .iter()
            .filter_map(|(a, b, c)| {
                let s = ((*a - min) / range).clamp(0.0, 1.0);
                let e = ((*b - min) / range).clamp(0.0, 1.0);
                (e > s && s.is_finite() && e.is_finite()).then_some((s, e, *c))
            })
            .collect();
        let base = div().id(self.id.clone()).relative().h(px(20.)).flex_none();
        let base = match self.width {
            Some(w) => base.w(w),
            None => base.w_full(),
        };
        let bubble = preview.zip(self.scrub_label.clone()).zip(*last_bounds.read(cx)).map(|((v, label), b)| {
            let knob = px(8.);
            let x = b.left() + knob + (b.size.width - knob * 2.) * frac;
            let text = label(v);
            let est_w = px((text.len() as f32 * 7. + 16.).max(64.));
            let left = (x - est_w / 2.).clamp(b.left(), (b.right() - est_w).max(b.left()));
            gpui::deferred(
                gpui::anchored().position(point(left, b.top() - px(30.))).child(
                    div()
                        .min_w(px(64.))
                        .px_2()
                        .py_0p5()
                        .flex()
                        .justify_center()
                        .whitespace_nowrap()
                        .rounded(theme::radius_sm())
                        .bg(theme::marker())
                        .border(theme::border_px())
                        .border_color(theme::border())
                        .font_family(theme::mono_font())
                        .text_size(px(11.))
                        .text_color(theme::on_marker())
                        .child(text),
                ),
            )
            .with_priority(theme::z::MODAL)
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
                        let bw = px(theme::border_w());
                        let span_h = (track_h - bw * 2.).max(px(2.));
                        for (s, e, color) in &spans {
                            let x0 = inner_left + inner_w * *s;
                            let x1 = inner_left + inner_w * *e;
                            let w = (x1 - x0).max(px(2.)).min(inner_w);
                            let x = x0.min(inner_left + inner_w - w).max(inner_left);
                            let seg = Bounds::new(point(x, cy - span_h / 2.), size(w, span_h));
                            window.paint_quad(quad(seg, px(0.), *color, px(0.), gpui::transparent_black(), Default::default()));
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
