use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext, AsyncApp, Context, Focusable, InteractiveElement, IntoElement,
    ListAlignment, ListState, ParentElement, StatefulInteractiveElement, Styled, WeakEntity, Window, div,
    prelude::*, px,
};

use super::{ChatView, Search};
use crate::chat::hub::ChatHub;
use crate::chat::line_element::{Hit, MessageElement};
use crate::chat::live::{LiveState, LiveTracker};
use crate::theme;
use crate::widgets::input::{InputEvent, TextInput, text_field};
use crate::widgets::{Tooltip, icon, icon_button, icon_button_sm, icon_button_sm_tinted, mono};

const DISCONNECT_BLINK: Duration = Duration::from_millis(500);

impl ChatView {
    fn spawn_disconnect_blink(&mut self, cx: &mut Context<Self>) {
        if self.disconnect_blink.is_some() {
            return;
        }
        self.disconnect_bright = true;
        self.disconnect_blink = Some(cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| loop {
            cx.background_executor().timer(DISCONNECT_BLINK).await;
            let alive = this.update(cx, |this, cx| {
                if cx.reduce_motion() {
                    if !this.disconnect_bright {
                        this.disconnect_bright = true;
                        cx.notify();
                    }
                } else {
                    this.disconnect_bright = !this.disconnect_bright;
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        }));
    }

    pub(super) fn start_disconnect_blink(&mut self, cx: &mut Context<Self>) {
        self.disconnect_grace = None;
        self.spawn_disconnect_blink(cx);
    }

    pub(super) fn wait_out_connect_grace(&mut self, left: Duration, cx: &mut Context<Self>) {
        if self.disconnect_blink.is_some() || self.disconnect_grace.is_some() {
            return;
        }
        self.disconnect_grace = Some(cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
            cx.background_executor().timer(left).await;
            this.update(cx, |this, cx| {
                if this.replay.is_none() && !ChatHub::global(cx).read(cx).connected && this.disconnect_blink.is_none() {
                    this.spawn_disconnect_blink(cx);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub(super) fn stop_disconnect_blink(&mut self) {
        self.disconnect_blink = None;
        self.disconnect_grace = None;
        self.disconnect_bright = true;
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = &self.search {
            let fh = s.input.focus_handle(cx);
            window.focus(&fh, cx);
            return;
        }
        let input = cx.new(|cx| TextInput::new("Search messages or users", cx));
        let sub = cx.subscribe_in(&input, window, |this: &mut ChatView, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Changed => this.update_search(cx),
            InputEvent::Escape => this.close_search(window, cx),
            _ => {}
        });
        let fh = input.focus_handle(cx);
        window.focus(&fh, cx);
        self.search = Some(Search {
            input,
            hits: Vec::new(),
            list: ListState::new(0, ListAlignment::Bottom, px(400.)),
            _sub: sub,
        });
        cx.notify();
    }

    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        let fh = self.input.focus_handle(cx);
        window.focus(&fh, cx);
        cx.notify();
    }

    pub(super) fn update_search(&mut self, cx: &mut Context<Self>) {
        let Some(search) = self.search.as_mut() else { return };
        let q = search.input.read(cx).text().trim().to_lowercase();
        let hits: Vec<usize> = if q.is_empty() {
            Vec::new()
        } else {
            self.lines
                .iter()
                .enumerate()
                .filter(|(_, l)| {
                    !l.system
                        && (l.msg.text.to_lowercase().contains(&q)
                            || l.msg.display_name.to_lowercase().contains(&q)
                            || l.msg.login.contains(&q))
                })
                .map(|(i, _)| i)
                .collect()
        };
        if hits != search.hits {
            search.list.reset(hits.len());
            search.hits = hits;
        }
        cx.notify();
    }

    pub(super) fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut room_flags: Vec<(&'static str, String, String)> = Vec::new();
        if self.room_state.emote_only {
            room_flags.push(("smile", String::new(), "Emote-only chat".into()));
        }
        if self.room_state.subs_only {
            room_flags.push(("star", String::new(), "Subscriber-only chat".into()));
        }
        if self.room_state.slow > 0 {
            room_flags.push((
                "history",
                format!("{}s", self.room_state.slow),
                format!("Slow mode: one message every {}s", self.room_state.slow),
            ));
        }
        if let Some(f) = self.room_state.followers_only {
            let label = if f == 0 {
                String::new()
            } else if f % 1440 == 0 {
                format!("{}d", f / 1440)
            } else if f % 60 == 0 {
                format!("{}h", f / 60)
            } else {
                format!("{f}m")
            };
            let desc = if f == 0 {
                "Followers-only chat".to_string()
            } else {
                format!("Followers-only: must follow for {label}")
            };
            room_flags.push(("heart", label, desc));
        }

        let connected = ChatHub::global(cx).read(cx).connected;
        let alarm = self.replay.is_none() && !connected && self.disconnect_blink.is_some();
        let reduce = cx.reduce_motion();
        let bright = alarm && !reduce && self.disconnect_bright;
        let tracker = LiveTracker::global(cx);
        let (live_state, live_tip) = {
            let tracker = tracker.read(cx);
            (tracker.state(&self.channel), tracker.describe(&self.channels))
        };
        let dot_tip = if alarm { "Not connected — click to reconnect now".to_string() } else { live_tip };
        let dot_hit = theme::spacing::CONTROL_SM_H;
        div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(theme::spacing::CHAT_HEADER_H))
            .px_3()
            .flex_none()
            .bg(theme::chat_surface())
            .child(
                div()
                    .id("chat-status")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(dot_hit))
                    .ml(px(-(dot_hit - 8.) / 2.))
                    .mr(px(-(dot_hit - 8.) / 2.))
                    .rounded_full()
                    .when(alarm, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(theme::hover()))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| ChatHub::global(cx).read(cx).reconnect())
                    })
                    .tooltip(move |_, cx| Tooltip::view(dot_tip.clone(), cx))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(8.))
                            .rounded_full()
                            .when(alarm && reduce, |d| d.bg(theme::alarm_bright()))
                            .when(bright, |d| d.bg(theme::alarm_bright()).shadow(theme::alarm_glow()))
                            .when(alarm && !reduce && !bright, |d| d.bg(theme::alarm_dim()))
                            .when(!alarm && live_state == LiveState::Live, |d| {
                                d.bg(theme::live()).shadow(vec![gpui::BoxShadow {
                                    color: theme::live().opacity(0.7),
                                    offset: gpui::point(px(0.), px(0.)),
                                    blur_radius: px(6.),
                                    spread_radius: px(0.),
                                    inset: false,
                                }])
                            })
                            .when(!alarm && live_state == LiveState::Offline, |d| d.border(px(1.5)).border_color(theme::text_dim()))
                            .when(!alarm && live_state == LiveState::Unknown, |d| {
                                d.child(div().size(px(5.)).rounded_full().bg(theme::text_dim().opacity(0.5)))
                            }),
                    ),
            )
            .child(
                mono(11.)
                    .flex()
                    .gap_1()
                    .text_color(theme::text_dim())
                    .child(if self.replay.is_some() { "replay ·" } else { "chat ·" })
                    .child(div().text_color(theme::text()).child(format!("#{}", self.channel))),
            )
            .child(div().flex_1())
            .children(room_flags.into_iter().enumerate().map(|(i, (icon_name, label, desc))| {
                div()
                    .id(("room-mode", i))
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .px_1p5()
                    .h(px(20.))
                    .rounded_full()
                    .bg(theme::hover())
                    .child(icon(icon_name).size_3().text_color(theme::text()))
                    .when(!label.is_empty(), |d| {
                        d.child(mono(10.).text_color(theme::text()).child(label))
                    })
                    .tooltip(move |_, cx| Tooltip::view(desc.clone(), cx))
            }))
            .when(
                self.replay.is_none() && self.live_pin().is_some_and(|p| self.pin_dismissed.as_deref() == Some(p.id.as_str())),
                |d| {
                    d.child(
                        icon_button_sm_tinted(
                            "pin-reopen",
                            "pin",
                            theme::accent(),
                            cx.listener(|this, _, _, cx| {
                                this.pin_dismissed = None;
                                cx.notify();
                            }),
                        )
                        .tooltip(|_, cx| Tooltip::view("Show the pinned message", cx)),
                    )
                },
            )
            .into_any_element()
    }

    pub(super) fn render_search_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.search.as_ref().map(|s| {
            let count = s.hits.len();
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .child(icon("search").size_3p5().text_color(theme::accent_ink()))
                .child(text_field(&s.input, window, cx).flex_1().h(px(28.)).px_2())
                .child(mono(11.).text_color(theme::text_muted()).child(format!("{count}")))
                .child(icon_button("close-search", "x", cx.listener(|this, _, window, cx| this.close_search(window, cx))))
                .into_any_element()
        })
    }

    pub(super) fn render_pin(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pin = self.pin.as_ref()?;
        if self.pin_dismissed.as_deref() == Some(pin.id.as_str()) {
            return None;
        }
        if pin.ends_at_ms.is_some_and(|end| end <= chrono::Utc::now().timestamp_millis()) {
            return None;
        }
        let mut style = self.line_style.clone()?;
        style.alt_background = false;
        style.show_timestamps = false;
        let collapsed_h = px(style.line_height * 2. + 4.);
        let tall = pin.line.layout.borrow().as_ref().is_some_and(|l| l.height() > collapsed_h);
        let expanded = self.pin_expanded;
        let weak = cx.entity().downgrade();
        let on_hit: Rc<dyn Fn(Hit, &mut Window, &mut App)> = Rc::new(move |hit, window, cx| {
            weak.update(cx, |this, cx| match hit {
                Hit::Name { user_id, login, display_name, channel } => this.open_user_card(user_id, login, display_name, channel, window, cx),
                Hit::Mention { login, channel } => this.open_user_card(String::new(), login.clone(), login, channel, window, cx),
                Hit::Link(url) => cx.open_url(&url),
                _ => {}
            })
            .ok();
        });
        let by = if pin.pinned_by.is_empty() {
            "pinned".to_string()
        } else {
            format!("pinned · {}", pin.pinned_by.to_lowercase())
        };
        let toggle = cx.listener(|this, _, _, cx| {
            this.pin_expanded = !this.pin_expanded;
            cx.notify();
        });
        Some(
            div()
                .id("chat-pin")
                .flex_none()
                .flex()
                .flex_col()
                .min_w_0()
                .overflow_hidden()
                .mx_2()
                .mt_2()
                .mb_1()
                .rounded(theme::radius_md())
                .bg(theme::chat_surface())
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    if this.line_shared.has_selection() {
                        this.line_shared.clear_selection();
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .pl_2()
                        .pr_1()
                        .pt_1()
                        .child(icon("pin").size_3().text_color(theme::accent()))
                        .child(mono(10.5).text_color(theme::text_dim()).child(by))
                        .child(div().flex_1())
                        .when(tall, |d| {
                            d.child(
                                icon_button_sm(
                                    "pin-expand",
                                    if expanded { "chevron-up" } else { "chevron-down" },
                                    cx.listener(|this, _, _, cx| {
                                        this.pin_expanded = !this.pin_expanded;
                                        cx.notify();
                                    }),
                                )
                                .tooltip(move |_, cx| Tooltip::view(if expanded { "Show less" } else { "Show all" }, cx)),
                            )
                        })
                        .child(
                            icon_button_sm(
                                "pin-close",
                                "x",
                                cx.listener(|this, _, _, cx| {
                                    this.pin_dismissed = this.pin.as_ref().map(|p| p.id.clone());
                                    this.pin_shared.clear_selection();
                                    cx.notify();
                                }),
                            )
                            .tooltip(|_, cx| Tooltip::view("Hide pinned message (the pin above brings it back)", cx)),
                        ),
                )
                .child(
                    div()
                        .id("chat-pin-body")
                        .relative()
                        .min_w_0()
                        .overflow_hidden()
                        .map(|d| if expanded { d.max_h(px(220.)).overflow_y_scroll() } else { d.max_h(collapsed_h) })
                        .child(MessageElement::new(pin.line.clone(), 0, style, None, None, self.pin_shared.clone(), on_hit))
                        .when(tall && !expanded, |d| {
                            d.child(
                                div().absolute().left_0().right_0().bottom_0().h(px(18.)).bg(gpui::linear_gradient(
                                    180.,
                                    gpui::linear_color_stop(theme::chat_surface().opacity(0.), 0.),
                                    gpui::linear_color_stop(theme::chat_surface(), 1.),
                                )),
                            )
                        }),
                )
                .map(|d| {
                    if tall {
                        d.child(
                            mono(10.)
                                .id("pin-more")
                                .flex()
                                .items_center()
                                .gap_1()
                                .px_2()
                                .h(px(22.))
                                .cursor_pointer()
                                .text_color(theme::accent_ink())
                                .hover(|s| s.bg(theme::hover()))
                                .child(if expanded { "show less ↑" } else { "… read the rest ↓" })
                                .on_click(toggle),
                        )
                    } else {
                        d.pb_1()
                    }
                })
                .into_any_element(),
        )
    }
}
