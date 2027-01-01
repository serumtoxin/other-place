use gpui::{
    AnyElement, AnyView, Context, Focusable, InteractiveElement, IntoElement, MouseButton, MouseMoveEvent,
    ParentElement, StatefulInteractiveElement, StyleRefinement, Styled, Window, div, prelude::*,
    px,
};

use super::{OVERLAY_HIDE_DELAY, OverlayDrag, OverlayDragKind, WatchEvent, WatchPage};
use crate::chat::dock::ChatDock;
use crate::components;
use crate::pages::pip;
use crate::theme;
use crate::userdata::HistoryKind;
use crate::widgets;

impl WatchPage {
    pub(super) fn toggle_overlay_chat(&mut self, cx: &mut Context<Self>) {
        if self.fullscreen {
            self.overlay_fullscreen = !self.overlay_fullscreen;
        } else if self.theater {
            self.overlay_theater = !self.overlay_theater;
        } else {
            return;
        }
        self.sync_players(cx);
        cx.notify();
    }

    pub fn hides_chat_panel(&self, cx: &gpui::App) -> bool {
        let chat_visible = self.app_state.read(cx).settings.layout.chat_visible;
        self.fullscreen || (self.theater && self.overlay_theater && chat_visible)
    }

    pub fn poke_window_buttons(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.buttons_hidden {
            crate::mac::set_window_buttons_hidden(window, false);
            self.buttons_hidden = false;
        }
        self.hide_buttons = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
            this.update_in(cx, |this, window, _| {
                if this.theater && !this.fullscreen {
                    crate::mac::set_window_buttons_hidden(window, true);
                    this.buttons_hidden = true;
                }
            })
            .ok();
        }));
    }

    pub fn toggle_theater(&mut self, cx: &mut Context<Self>) {
        self.theater = !self.theater;
        if self.theater {
            self.overlay_theater = self.app_state.read(cx).settings.layout.overlay_chat_theater;
        }
        self.sync_players(cx);
        cx.emit(WatchEvent::TheaterChanged(self.theater));
        cx.notify();
    }

    pub fn set_fullscreen(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.fullscreen == on {
            return;
        }
        self.fullscreen = on;
        if on {
            self.overlay_fullscreen = self.app_state.read(cx).settings.layout.overlay_chat_fullscreen;
        }
        self.sync_players(cx);
        if self.fullscreen_sync.requested(on, window.is_fullscreen(), std::time::Instant::now()) {
            window.toggle_fullscreen();
        }
        cx.emit(WatchEvent::FullscreenChanged(on));
        cx.notify();
        self.wake_fullscreen(window, cx);
    }

    pub(super) fn sync_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = self.fullscreen_sync.sync(self.fullscreen, window.is_fullscreen(), std::time::Instant::now());
        if step.toggle {
            window.toggle_fullscreen();
        }
        if let Some(on) = step.adopted {
            self.fullscreen = on;
            if on {
                self.overlay_fullscreen = self.app_state.read(cx).settings.layout.overlay_chat_fullscreen;
            }
            self.sync_players(cx);
            cx.emit(WatchEvent::FullscreenChanged(on));
            cx.notify();
        }
    }

    fn wake_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.fullscreen_sync.is_pending() {
            return;
        }
        self.fullscreen_wake = Some(cx.spawn_in(window, async move |this: gpui::WeakEntity<WatchPage>, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
            let pending = this
                .update_in(cx, |this, window, cx| {
                    this.sync_fullscreen(window, cx);
                    this.fullscreen_sync.is_pending()
                })
                .unwrap_or(false);
            if !pending {
                break;
            }
        }));
    }

    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.tab_menu.take().is_some() {
            cx.notify();
            return true;
        }
        if self.fullscreen {
            self.set_fullscreen(false, window, cx);
            true
        } else if self.theater {
            self.toggle_theater(cx);
            true
        } else {
            false
        }
    }

    pub fn in_pip(&self) -> bool {
        self.pip.is_some()
    }

    pub fn focus_active_player(&self, window: &mut Window, cx: &mut gpui::App) {
        let player = &self.slots[self.active.min(self.slots.len().saturating_sub(1))].player;
        let focus = player.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    pub fn pip_player_focus(&self, cx: &gpui::App) -> Option<gpui::FocusHandle> {
        self.pip.as_ref().map(|(_, player)| player.read(cx).focus_handle(cx))
    }

    pub(super) fn toggle_pip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pip.is_some() {
            self.exit_pip(cx);
            return;
        }
        if self.fullscreen {
            self.set_fullscreen(false, window, cx);
        }
        let player = self.slots[self.active.min(self.slots.len() - 1)].player.clone();
        if player.read(cx).info().is_none() {
            return;
        }
        let opening = pip::open(player.clone(), pip::PipOwner::Watch(cx.entity().downgrade()), window, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(handle) = opening.await {
                let _ = this.update(cx, |this, cx| {
                    this.pip = Some((handle, player));
                    this.sync_players(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn exit_pip(&mut self, cx: &mut Context<Self>) {
        if let Some((handle, _)) = self.pip.take() {
            cx.defer(move |cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            });
            self.sync_players(cx);
            cx.emit(WatchEvent::ReturnFromPip);
            cx.notify();
        }
    }

    pub fn pip_closed(&mut self, cx: &mut Context<Self>) {
        if self.pip.take().is_some() {
            self.sync_players(cx);
            cx.emit(WatchEvent::PipClosed);
            cx.notify();
        }
    }

    pub(super) fn update_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let c = &self.app_state.read(cx).settings.chat;
        let (follow, combine) = (c.follow_focused_stream, c.combine_multistream_chat);
        self.chat_mode = (follow, combine);
        if combine && self.slots.len() > 1 {
            let (logins, names): (Vec<String>, Vec<String>) = self
                .slots
                .iter()
                .filter_map(|s| s.player.read(cx).info().filter(|i| i.kind == HistoryKind::Stream))
                .map(|i| {
                    (
                        i.channel_login.to_lowercase(),
                        if i.channel_name.is_empty() { i.channel_login.clone() } else { i.channel_name.clone() },
                    )
                })
                .unzip();
            if logins.len() > 1 {
                let label = names.join(" + ");
                ChatDock::global(cx).update(cx, |d, cx| d.set_watching_combined(&logins, label, window, cx));
                return;
            }
        }
        let slot = &self.slots[if follow { self.active.min(self.slots.len() - 1) } else { 0 }];
        let info = slot.player.read(cx).info().cloned();
        let player = slot.player.read(cx).player();
        ChatDock::global(cx).update(cx, |d, cx| d.set_watching(info.as_ref(), Some(player), window, cx));
    }

    pub(super) fn toggle_combined_chat(&mut self, cx: &mut Context<Self>) {
        self.app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.chat.combine_multistream_chat = !st.chat.combine_multistream_chat));
    }

    pub(super) fn handle_overlay_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(drag) = self.overlay_drag {
            if !e.dragging() {
                self.overlay_drag = None;
                return;
            }
            let b = self.video_bounds.get();
            let (bw, bh) = (f32::from(b.size.width).max(1.), f32::from(b.size.height).max(1.));
            let dx = f32::from(e.position.x - drag.start.x) / bw;
            let dy = f32::from(e.position.y - drag.start.y) / bh;
            let rect = drag_overlay_rect(drag.rect, dx, dy, drag.kind);
            self.app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.layout.overlay_rect = rect));
        }
    }

    pub(super) fn render_overlay_chat(&self, settings: &crate::settings::Settings, bare: bool, cx: &mut Context<Self>) -> AnyElement {
        let [x, y, w, h] = settings.layout.overlay_rect;
        let rect = settings.layout.overlay_rect;
        let dock = ChatDock::global(cx);
        let app_state = self.app_state.clone();
        div()
            .id("overlay-chat")
            .absolute()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .left(gpui::relative(x))
            .top(gpui::relative(y))
            .w(gpui::relative(w))
            .h(gpui::relative(h))
            .flex()
            .flex_col()
            .when(!bare, |d| d.rounded(theme::radius_md()).shadow(theme::popover_shadow()))
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                this.overlay_hovered = *hovered;
                if *hovered {
                    this.overlay_left_at = None;
                    this.overlay_hide = None;
                } else {
                    this.overlay_left_at = Some(std::time::Instant::now());
                    this.overlay_hide = Some(cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(OVERLAY_HIDE_DELAY).await;
                        this.update(cx, |_, cx| cx.notify()).ok();
                    }));
                }
                cx.notify();
            }))
            .when(!bare, |d| {
                d.child(
                    div()
                        .id("overlay-chat-handle")
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .h(px(24.))
                        .px_2()
                        .bg(theme::marker())
                        .cursor(gpui::CursorStyle::OpenHand)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.overlay_drag = Some(OverlayDrag { kind: OverlayDragKind::Move, start: e.position, rect });
                        }))
                        .child(widgets::label_text("Chat", 9.).text_color(theme::on_marker()))
                        .child(div().flex_1())
                        .child(widgets::mono(9.).text_color(theme::on_marker()).child("BG"))
                        .child(
                            div()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    widgets::Slider::new("overlay-opacity", settings.layout.overlay_opacity, 0.05, 1.0, move |v, _, cx| {
                                        app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.layout.overlay_opacity = v));
                                    })
                                    .width(px(72.)),
                                ),
                        ),
                )
            })
            .child(div().flex_1().min_h_0().child(AnyView::from(dock).cached(StyleRefinement::default().size_full())))
            .when(!bare, |d| {
                d.child(self.overlay_resize_grip("overlay-chat-resize", OverlayDragKind::Right, rect, cx))
                    .child(self.overlay_resize_grip("overlay-chat-resize-left", OverlayDragKind::Left, rect, cx))
            })
            .into_any_element()
    }

    fn overlay_resize_grip(&self, id: &'static str, kind: OverlayDragKind, rect: [f32; 4], cx: &mut Context<Self>) -> AnyElement {
        let left = kind == OverlayDragKind::Left;
        div()
            .id(id)
            .absolute()
            .bottom_0()
            .size(px(14.))
            .bg(theme::marker())
            .when(left, |d| d.left_0().rounded_tr(theme::radius_sm()).cursor(gpui::CursorStyle::ResizeUpRightDownLeft))
            .when(!left, |d| d.right_0().rounded_tl(theme::radius_sm()).cursor(gpui::CursorStyle::ResizeUpLeftDownRight))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.overlay_drag = Some(OverlayDrag { kind, start: e.position, rect });
            }))
            .into_any_element()
    }

    pub(super) fn pip_placeholder(&self, cx: &mut Context<Self>) -> AnyElement {
        components::pip_placeholder(
            "pip-back",
            widgets::ButtonStyle::Secondary,
            cx.listener(|this, _, _, cx| this.exit_pip(cx)),
        )
        .into_any_element()
    }
}

const OVERLAY_MIN_W: f32 = 0.12;
const OVERLAY_MIN_H: f32 = 0.15;

fn drag_overlay_rect(rect: [f32; 4], dx: f32, dy: f32, kind: OverlayDragKind) -> [f32; 4] {
    let [x, y, w, h] = rect;
    match kind {
        OverlayDragKind::Move => [(x + dx).clamp(0.0, 1.0 - w), (y + dy).clamp(0.0, 1.0 - h), w, h],
        OverlayDragKind::Right => [x, y, (w + dx).clamp(OVERLAY_MIN_W, 1.0 - x), (h + dy).clamp(OVERLAY_MIN_H, 1.0 - y)],
        OverlayDragKind::Left => {
            let right = x + w;
            let left = (x + dx).clamp(0.0, (right - OVERLAY_MIN_W).max(0.0));
            [left, y, right - left, (h + dy).clamp(OVERLAY_MIN_H, 1.0 - y)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OVERLAY_MIN_H, OVERLAY_MIN_W, OverlayDragKind, drag_overlay_rect};

    fn assert_rect(got: [f32; 4], want: [f32; 4]) {
        for (g, w) in got.into_iter().zip(want) {
            assert!((g - w).abs() < 1e-5, "got {got:?}, want {want:?}");
        }
    }

    #[test]
    fn drags_both_corners_and_keeps_the_opposite_edges() {
        let rect = [0.72, 0.06, 0.26, 0.6];
        assert_rect(drag_overlay_rect(rect, -0.1, 0.2, OverlayDragKind::Right), [0.72, 0.06, 0.16, 0.8]);
        assert_rect(drag_overlay_rect(rect, -0.1, 0.2, OverlayDragKind::Left), [0.62, 0.06, 0.36, 0.8]);
        assert_rect(drag_overlay_rect(rect, 0.1, -0.05, OverlayDragKind::Left), [0.82, 0.06, 0.16, 0.55]);
    }

    #[test]
    fn both_corners_stop_at_the_minimum_size() {
        let rect = [0.72, 0.06, 0.26, 0.6];
        assert_rect(drag_overlay_rect(rect, -5.0, -5.0, OverlayDragKind::Right), [0.72, 0.06, OVERLAY_MIN_W, OVERLAY_MIN_H]);
        assert_rect(drag_overlay_rect(rect, 5.0, -5.0, OverlayDragKind::Left), [0.86, 0.06, OVERLAY_MIN_W, OVERLAY_MIN_H]);
    }

    #[test]
    fn left_drag_keeps_the_right_edge_fixed() {
        let rect = [0.72, 0.06, 0.26, 0.6];
        let right = rect[0] + rect[2];
        for dx in [-0.5, -0.1, 0.0, 0.1, 0.5] {
            let [x, y, w, h] = drag_overlay_rect(rect, dx, 0.1, OverlayDragKind::Left);
            assert!((x + w - right).abs() < 1e-5, "dx {dx}: {x} + {w} != {right}");
            assert!(w >= OVERLAY_MIN_W - 1e-5);
            assert_eq!(y, 0.06);
            assert!((h - 0.7).abs() < 1e-5, "h {h}");
        }
    }

    #[test]
    fn resizes_stop_at_the_video_edges() {
        let rect = [0.72, 0.06, 0.26, 0.6];
        assert_rect(drag_overlay_rect(rect, 5.0, 5.0, OverlayDragKind::Right), [0.72, 0.06, 1.0 - 0.72, 1.0 - 0.06]);
        assert_rect(drag_overlay_rect(rect, -5.0, 0.0, OverlayDragKind::Left), [0.0, 0.06, 0.98, 0.6]);
        assert_rect(drag_overlay_rect(rect, 0.0, 5.0, OverlayDragKind::Left), [0.72, 0.06, 0.26, 1.0 - 0.06]);
    }

    #[test]
    fn moving_the_panel_stays_in_the_video_and_keeps_its_size() {
        let rect = [0.72, 0.06, 0.26, 0.6];
        assert_rect(drag_overlay_rect(rect, -0.5, 0.2, OverlayDragKind::Move), [0.22, 0.26, 0.26, 0.6]);
        assert_rect(drag_overlay_rect(rect, -5.0, 5.0, OverlayDragKind::Move), [0.0, 0.4, 0.26, 0.6]);
        assert_rect(drag_overlay_rect(rect, 5.0, 5.0, OverlayDragKind::Move), [1.0 - 0.26, 1.0 - 0.6, 0.26, 0.6]);
    }
}
