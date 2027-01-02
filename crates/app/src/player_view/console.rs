use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    WeakEntity, Window, div, prelude::*, px,
};
use player::{PlaybackState, Player};

use super::{
    PlayerEvent, PlayerView, ToggleFullscreen, ToggleMute, TogglePause, TogglePip, ToggleTheater,
    WatchInfo,
};
use crate::components;
use crate::state::AppState;
use crate::theme;
use crate::userdata::HistoryKind;
use crate::widgets::{self, Select, Slider, Tooltip};

fn console_narrow() -> bool {
    !crate::pages::cards::page_at_least(theme::breakpoint::MEDIUM)
}

pub(super) fn console_height() -> f32 {
    if console_narrow() { 92. } else { 56. }
}

pub struct ConsoleView {
    pv: WeakEntity<PlayerView>,
    player: Arc<Player>,
    app_state: Entity<AppState>,
    bookmarking: Option<(Entity<crate::widgets::input::TextInput>, f64, gpui::Subscription)>,
}

impl ConsoleView {
    pub(super) fn new(pv: WeakEntity<PlayerView>, player: Arc<Player>, cx: &mut Context<Self>) -> Self {
        Self { pv, player, app_state: AppState::global(cx), bookmarking: None }
    }

    fn vod_info(&self, cx: &App) -> Option<WatchInfo> {
        self.pv.upgrade()?.read(cx).info().filter(|i| i.kind == HistoryKind::Vod).cloned()
    }

    fn toggle_bookmark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::widgets::input::{InputEvent, TextInput};
        if self.bookmarking.take().is_some() || crate::clicks::just_dismissed("bookmark") {
            cx.notify();
            return;
        }
        let time = self.player.status().position;
        let input = cx.new(|cx| {
            let mut i = TextInput::new("Note (optional)", cx);
            i.max_len = Some(300);
            i
        });
        let sub = cx.subscribe_in(&input, window, |this: &mut ConsoleView, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Submit => this.save_bookmark(window, cx),
            InputEvent::Escape => {
                this.bookmarking = None;
                cx.notify();
            }
            _ => {}
        });
        let fh = input.focus_handle(cx);
        window.focus(&fh, cx);
        self.bookmarking = Some((input, time, sub));
        cx.notify();
    }

    fn save_bookmark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, time, _)) = self.bookmarking.take() else { return };
        let Some(info) = self.vod_info(cx) else { return };
        let now = chrono::Utc::now();
        let b = crate::userdata::VodBookmark {
            id: now.timestamp_millis(),
            vod_id: info.id.clone(),
            channel_login: info.channel_login.clone(),
            channel_name: info.channel_name.clone(),
            title: info.title.clone(),
            thumbnail: info.thumbnail.clone(),
            time,
            note: input.read(cx).text().trim().to_string(),
            created_at: now.timestamp(),
        };
        self.app_state.update(cx, |s, cx| s.add_vod_bookmark(b, cx));
        if let Some(pv) = self.pv.upgrade() {
            pv.update(cx, |pv, cx| pv.grab_focus(window, cx));
        }
        cx.notify();
    }

    fn render_bookmark_popover(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (input, time, _) = self.bookmarking.as_ref()?;
        let input = input.clone();
        let time = *time;
        Some(
            widgets::Popover::new(
                "bookmark-popover",
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(widgets::section_title(format!("Bookmark at {}", widgets::format_duration(time))))
                    .child(crate::widgets::input::text_field(&input, window, cx).h(px(theme::spacing::CONTROL_H)).px_3())
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_xs().text_color(theme::text_dim()).child("Saved in History → Bookmarks"))
                            .child(widgets::button(
                                "save-bookmark",
                                "Save",
                                widgets::ButtonStyle::Primary,
                                cx.listener(|this, _, window, cx| this.save_bookmark(window, cx)),
                            )),
                    ),
            )
            .anchor(gpui::Anchor::BottomRight)
            .priority(theme::z::MODAL)
            .width(px(300.))
            .offset_bottom(px(8.))
            .dismiss_key("bookmark")
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.bookmarking = None;
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    fn with_pv(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut PlayerView, &mut Window, &mut Context<PlayerView>),
    ) {
        self.pv.update(cx, |pv, cx| f(pv, window, cx)).ok();
        cx.notify();
    }

    fn render_console(&mut self, floating: bool, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let s = self.player.status();
        let playing = matches!(s.state, PlaybackState::Playing | PlaybackState::Buffering | PlaybackState::Loading);
        let pv = self.pv.clone();
        let current_q = s.quality.clone().unwrap_or_default();
        let dur = s.duration.unwrap_or(0.0).max(1.0);
        let player = self.player.clone();
        let vod = self.vod_info(cx);
        let (marks, watched_until) = match &vod {
            Some(info) => {
                let state = self.app_state.read(cx);
                let mut marks: Vec<(f32, gpui::Hsla)> = state
                    .history
                    .vod_bookmarks
                    .iter()
                    .filter(|b| b.vod_id == info.id)
                    .map(|b| (b.time as f32, theme::marker()))
                    .collect();
                let until = state.history.watched_until(&info.id);
                if let Some(u) = until {
                    marks.push((u as f32, theme::success()));
                }
                (marks, until)
            }
            None => (Vec::new(), None),
        };
        let popover = self.render_bookmark_popover(window, cx);
        let overlay_chat = self.pv.upgrade().and_then(|pv| pv.read(cx).overlay_chat);

        let middle = if s.is_live {
            components::live_status(&s, false, floating).into_any_element()
        } else {
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap_3()
                .child(components::vod_time_label(Some(s.position)).min_w(px(62.)).flex().justify_end())
                .child(div().flex_1().child(
                    Slider::new("seek", s.position as f32, 0.0, dur as f32, move |v, _, _| player.seek(v as f64))
                        .scrub(components::vod_scrub_label(s.muted_segments.clone()))
                        .spans(components::vod_muted_spans(&s.muted_segments))
                        .marks(marks),
                ))
                .child(components::vod_time_label(s.duration))
                .children(components::vod_muted_badge(&s, false))
                .when_some(vod.clone(), |d, info| {
                    let position = s.position;
                    let marked = watched_until.map(widgets::format_duration);
                    d.child(
                        div()
                            .relative()
                            .child(
                                widgets::icon_button(
                                    "bookmark-moment",
                                    "star",
                                    cx.listener(|this, _, window, cx| this.toggle_bookmark(window, cx)),
                                )
                                .tooltip(|_, cx| Tooltip::view("Bookmark this moment (with a note)", cx)),
                            )
                            .children(popover),
                    )
                    .child(
                        widgets::icon_button_tinted(
                            "mark-watched",
                            "check",
                            if watched_until.is_some() {
                                theme::readable_on(theme::success(), theme::bg(), 4.5)
                            } else {
                                theme::text()
                            },
                            cx.listener(move |this, _, _, cx| {
                                let id = info.id.clone();
                                this.app_state.update(cx, |s, cx| s.set_watched_until(&id, Some(position), cx));
                            }),
                        )
                        .when_some(watched_until, |b, until| {
                            let player = self.player.clone();
                            b.on_mouse_down(MouseButton::Right, move |_, _, cx| {
                                cx.stop_propagation();
                                player.seek(until);
                            })
                        })
                        .tooltip(move |_, cx| {
                            Tooltip::view(
                                match &marked {
                                    Some(m) => format!("Click: mark \"watched up to here\" · Right-click: jump back to {m}"),
                                    None => "Mark \"watched up to here\"".to_string(),
                                },
                                cx,
                            )
                        }),
                    )
                })
                .into_any_element()
        };

        let narrow = console_narrow();
        let gap = px(if narrow { 6. } else { 12. });
        let head = div()
            .flex()
            .items_center()
            .gap(gap)
            .when(narrow, |d| d.w_full())
            .when(!narrow, |d| d.flex_1())
            .child(
                widgets::orb_button(
                    "console-play",
                    if playing { "pause" } else { "play" },
                    36.,
                    cx.listener(|this, _, w, cx| this.with_pv(w, cx, |pv, w, cx| pv.toggle_pause(&TogglePause, w, cx))),
                )
                .tooltip(|_, cx| Tooltip::view("Play / Pause (Space)", cx)),
            )
            .child(middle);
        let tail = div()
            .flex()
            .items_center()
            .gap(gap)
            .when(narrow, |d| d.w_full().justify_end())
            .child(components::volume_control(
                s.muted,
                s.volume,
                px(if narrow { 56. } else { 96. }),
                gap,
                cx.listener(|this, _, w, cx| this.with_pv(w, cx, |pv, w, cx| pv.toggle_mute(&ToggleMute, w, cx))),
                {
                    let pv = pv.clone();
                    let me = cx.entity();
                    move |v, _, cx| {
                        pv.update(cx, |p, cx| p.set_volume(v, cx)).ok();
                        me.update(cx, |_, cx| cx.notify());
                    }
                },
            ))
            .when(!s.is_live && s.duration.is_some(), |d| {
                let player = self.player.clone();
                let speeds: Vec<(SharedString, SharedString)> = ["0.5", "0.75", "1", "1.25", "1.5", "1.75", "2", "3"]
                    .iter()
                    .map(|v| (SharedString::from(*v), SharedString::from(format!("{v}×"))))
                    .collect();
                let current = format!("{}", (self.player.speed() * 100.0).round() / 100.0);
                let speed = Select::new("speed", speeds, current, move |v, _, _| {
                    player.set_speed(v.parse().unwrap_or(1.0));
                })
                .compact()
                .quiet();
                d.child(if floating { speed.over_video() } else { speed })
            })
            .children(components::quality_select(&s.qualities, current_q, floating, move |q, _, cx| {
                pv.update(cx, |p, cx| p.set_quality(&q, cx)).ok();
            }))
            .child(components::mode_buttons(
                overlay_chat,
                gap,
                cx.listener(|this, _, _, cx| {
                    this.pv.update(cx, |_, cx| cx.emit(PlayerEvent::ToggleOverlayChat)).ok();
                }),
                cx.listener(|this, _, w, cx| this.with_pv(w, cx, |pv, w, cx| pv.toggle_pip(&TogglePip, w, cx))),
                cx.listener(|this, _, w, cx| this.with_pv(w, cx, |pv, w, cx| pv.toggle_theater(&ToggleTheater, w, cx))),
                cx.listener(|this, _, w, cx| this.with_pv(w, cx, |pv, w, cx| pv.toggle_fullscreen(&ToggleFullscreen, w, cx))),
            ));
        div()
            .size_full()
            .flex()
            .gap(gap)
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                let _ = this.pv.update(cx, |pv, cx| pv.grab_focus(window, cx));
            }))
            .when(narrow, |d| d.flex_col().justify_center().gap_1().px_3())
            .when(!narrow, |d| d.items_center().px_4())
            .when(!floating, |d| d.bg(theme::bg()).border_t(theme::border_px()).border_color(theme::border()))
            .child(head)
            .child(tail)
    }
}

impl Render for ConsoleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let floating = self.pv.upgrade().is_some_and(|pv| pv.read(cx).console_overlay);
        if floating {
            theme::video_layer(theme::on_video(|| self.render_console(true, window, cx))).into_any_element()
        } else {
            self.render_console(false, window, cx).into_any_element()
        }
    }
}
