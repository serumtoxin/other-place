use gpui::{
    AnyElement, AppContext, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Render, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use super::{DraggedTile, TileKind, WatchPage};
use crate::settings::MultistreamLayout;
use crate::theme;
use crate::widgets::{self, Tooltip};

impl Render for DraggedTile {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        const W: f32 = 208.;
        const H: f32 = W * 9. / 16.;
        let card = div()
            .relative()
            .left(self.offset.x - px(W / 2.))
            .top(self.offset.y - px(H / 2.))
            .w(px(W))
            .h(px(H))
            .overflow_hidden()
            .rounded(theme::radius_sm())
            .border_2()
            .border_color(theme::accent())
            .bg(theme::video_bg())
            .shadow_lg()
            .opacity(0.94)
            .when(!self.thumb.is_empty(), |d| {
                d.child(crate::images::img(self.thumb.clone()).absolute().inset_0().size_full().object_fit(gpui::ObjectFit::Cover))
            })
            .child(
                widgets::mono(theme::text::SM)
                    .absolute()
                    .left_1p5()
                    .bottom_1p5()
                    .max_w(gpui::relative(0.85))
                    .px_1p5()
                    .py_0p5()
                    .rounded(theme::radius_sm())
                    .bg(theme::accent())
                    .text_color(theme::on_accent())
                    .child(widgets::fit_quiet(self.name.clone())),
            );
        div().child(card)
    }
}

impl WatchPage {
    pub(super) fn render_grid(&self, strip: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let n = self.slots.len();
        if n == 1 {
            if self.is_pip(&self.slots[0].player) {
                return self.pip_placeholder(cx);
            }
            return self.slots[0].player.clone().into_any_element();
        }
        let tiles = div().size_full().flex().flex_col().gap(px(2.)).bg(theme::bg());
        if self.spotlight {
            return tiles
                .child(div().flex_1().min_h_0().flex().child(self.render_tile(self.active, TileKind::Front, strip, window, cx)))
                .child(
                    div()
                        .h(gpui::relative(0.22))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .gap(px(2.))
                        .bg(theme::bg())
                        .children((0..n).filter(|&i| i != self.active).map(|i| {
                            let mut small = div().h_full().flex_initial().min_w_0().flex();
                            small.style().aspect_ratio = Some(16. / 9.);
                            small.child(self.render_tile(i, TileKind::Small, 0., window, cx))
                        })),
                )
                .into_any_element();
        }
        let cols = grid_columns(self.split, n);
        let rows: Vec<Vec<usize>> = (0..n).collect::<Vec<_>>().chunks(cols).map(|c| c.to_vec()).collect();
        tiles
            .children(rows.into_iter().map(|row| {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(2.))
                    .children(row.into_iter().map(|i| self.render_tile(i, TileKind::Grid, if i < cols { strip } else { 0. }, window, cx)))
            }))
            .into_any_element()
    }

    fn render_tile(&self, i: usize, kind: TileKind, top: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let slot = &self.slots[i];
        let focused = i == self.active;
        let info = slot.player.read(cx).info().cloned();
        let name = info.as_ref().map(|i| i.channel_name.clone()).unwrap_or_default();
        let thumb = slot
            .stream
            .as_ref()
            .map(|s| s.thumbnail.clone())
            .filter(|t| !t.is_empty())
            .or_else(|| info.as_ref().map(|i| i.thumbnail.clone()))
            .unwrap_or_default();
        let muted = slot.player.read(cx).player().status().muted;
        let ink = if focused { theme::on_accent() } else { theme::text() };
        let dragged = cx.has_active_drag().then(|| self.dragged_tile.get()).flatten().filter(|&d| d < self.slots.len());
        let group = gpui::SharedString::from(format!("tile-{i}"));
        let to_front = self.spotlight && (i == self.active || dragged == Some(self.active));
        let dragged_cell = self.dragged_tile.clone();
        let close_focus = window
            .use_keyed_state(("picture-tile-close", i), cx, |_, cx| cx.focus_handle().tab_stop(true))
            .read(cx)
            .clone();
        let front_focus = (kind == TileKind::Grid)
            .then(|| window.use_keyed_state(("picture-tile-front", i), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone());
        let grid_focus = (kind == TileKind::Front)
            .then(|| window.use_keyed_state(("picture-tile-grid", i), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone());
        div()
            .id(("tile", slot.player.entity_id().as_u64() as usize))
            .group(group.clone())
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(theme::video_bg())
            .on_click(cx.listener(move |this, _, window, cx| this.focus_stream(i, window, cx)))
            .on_drag(
                DraggedTile { ix: i, name: name.to_uppercase(), thumb, offset: Default::default() },
                move |d, offset, _, cx| {
                    dragged_cell.set(Some(d.ix));
                    cx.new(|_| DraggedTile { offset, ..d.clone() })
                },
            )
            .on_drop(cx.listener(move |this, d: &DraggedTile, window, cx| this.drop_tile(d.ix, i, window, cx)))
            .child(if self.is_pip(&slot.player) { self.pip_placeholder(cx) } else { slot.player.clone().into_any_element() })
            .when(kind == TileKind::Grid && focused, |d| d.child(div().absolute().inset_0().border(px(3.)).border_color(theme::accent())))
            .child(
                widgets::mono(theme::text::SM)
                    .absolute()
                    .top(px(8. + top))
                    .left_2()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .bg(if focused { theme::accent() } else { theme::overlay() })
                    .text_color(ink)
                    .child(widgets::icon(if muted { "volume-x" } else { "volume" }).size_3p5().text_color(ink))
                    .max_w(gpui::relative(0.75))
                    .child(widgets::fit_name("tile-name", name.to_uppercase()).min_w_0()),
            )
            .child(
                div()
                    .absolute()
                    .top(px(8. + top))
                    .right_2()
                    .flex()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .map(|d| match kind {
                        TileKind::Grid => d.child(
                            widgets::icon_button_on_picture(
                                ("tile-front", i),
                                "spotlight",
                                front_focus.clone().expect("grid tile focus"),
                                cx.listener(move |this, _, window, cx| this.set_spotlight(Some(i), window, cx)),
                            )
                            .tooltip(|_, cx| Tooltip::view("Bring to the front", cx)),
                        ),
                        TileKind::Front => d.child(
                            widgets::icon_button_on_picture(
                                "tile-grid",
                                "grid",
                                grid_focus.clone().expect("front tile focus"),
                                cx.listener(|this, _, window, cx| this.set_spotlight(None, window, cx)),
                            )
                            .tooltip(|_, cx| Tooltip::view("Back to the grid", cx)),
                        ),
                        TileKind::Small => d,
                    })
                    .child(
                        widgets::icon_button_on_picture(
                            ("close-tile", i),
                            "x",
                            close_focus,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.remove_stream(i, window, cx);
                            }),
                        )
                        .tooltip(|_, cx| Tooltip::view("Close stream", cx)),
                    ),
            )
            .when(dragged == Some(i), |d| {
                d.child(div().absolute().inset_0().bg(theme::bg().opacity(0.78)).border_2().border_color(theme::border()))
            })
            .when(dragged.is_some_and(|d| d != i), |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .border(theme::border_px())
                        .border_color(theme::accent().opacity(0.45))
                        .group_drag_over::<DraggedTile>(group.clone(), |s| s.border(px(3.)).border_color(theme::accent()).bg(theme::accent().opacity(0.18)))
                        .child(
                            div()
                                .invisible()
                                .group_drag_over::<DraggedTile>(group, |s| s.visible())
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .px_3()
                                .py_1p5()
                                .rounded(theme::radius_sm())
                                .bg(theme::accent())
                                .shadow_md()
                                .text_size(px(theme::text::LG))
                                .text_color(theme::on_accent())
                                .child(widgets::icon(if to_front { "spotlight" } else { "swap" }).size_4().text_color(theme::on_accent()))
                                .child(if to_front { "bring to the front" } else { "swap places" }),
                        ),
                )
            })
            .into_any_element()
    }
}

/// Number of tiles per row. Side by side prefers more columns, stacked prefers more rows,
/// so the two layouts are transposes of each other and only diverge when it helps.
fn grid_columns(split: MultistreamLayout, n: usize) -> usize {
    if n < 2 {
        return 1;
    }
    let preferred = if n <= 4 { 2 } else { 3 };
    match split {
        MultistreamLayout::SideBySide => preferred.min(n),
        MultistreamLayout::Stacked => n.div_ceil(preferred.min(n)),
    }
}

#[cfg(test)]
mod layout_tests {
    use super::grid_columns;
    use crate::settings::MultistreamLayout;

    #[test]
    fn stacked_is_the_transpose_of_side_by_side() {
        // Two streams: side by side, or one above the other.
        assert_eq!(grid_columns(MultistreamLayout::SideBySide, 2), 2);
        assert_eq!(grid_columns(MultistreamLayout::Stacked, 2), 1);
        // Three and four streams land on the same 2x2 grid either way.
        for n in [3, 4] {
            assert_eq!(grid_columns(MultistreamLayout::SideBySide, n), 2);
            assert_eq!(grid_columns(MultistreamLayout::Stacked, n), 2);
        }
        // Five and six streams swap between three columns and two (three stacked rows).
        for n in [5, 6] {
            assert_eq!(grid_columns(MultistreamLayout::SideBySide, n), 3);
            assert_eq!(grid_columns(MultistreamLayout::Stacked, n), 2);
        }
    }
}
