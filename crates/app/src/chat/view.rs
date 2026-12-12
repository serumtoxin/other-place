use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, AsyncApp, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, ListAlignment, ListState, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, div,
    list, prelude::*, px,
};
use twitch::chat::{ChatEvent, RoomState};
use twitch::emotes::Provider;
use twitch::helix::User;

use super::hub::ChatHub;
use super::line_element::{Hit, HoverKind, LineShared, LineStyle, MessageElement};
use super::message::{self, ChatLine, Fragment};
use super::picker::{EmotePicker, PickerEvent};
use crate::emote_store::{EmoteRef, EmoteStore, EmoteStoreEvent};
use crate::runtime;
use crate::settings::ChatSettings;
use crate::state::{AppState, StateEvent};
use crate::theme;
use crate::userdata::UserTag;
use crate::widgets::input::{self, InputEvent, TextInput, text_field};
use crate::widgets::{self, ImageTooltip, Tooltip, icon, icon_button};

#[derive(Clone, Debug)]
pub enum ChatViewEvent {
    OpenProfile(String),
}

#[derive(Clone)]
enum CompletionItem {
    Emote(EmoteRef),
    User(String),
}

struct Completion {
    range: Range<usize>,
    items: Vec<CompletionItem>,
    selected: usize,
}

struct Search {
    input: Entity<TextInput>,
    hits: Vec<usize>,
    list: ListState,
    _sub: Subscription,
}

struct UserCard {
    user_id: String,
    login: String,
    display_name: String,
    note: Entity<TextInput>,
    info: Option<User>,
    _sub: Subscription,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChatSource {
    Live,
    Vod(String),
    Clip(String),
}

struct Replay {
    player: std::sync::Arc<player::Player>,
    video_id: Option<String>,
    base: f64,
    pending: std::collections::VecDeque<(f64, twitch::irc::ChatMessage)>,
    seen: std::collections::HashSet<String>,
    next_offset: u32,
    fetching: bool,
    exhausted: bool,
    exhausted_at: Option<std::time::Instant>,
    last_pos: f64,
    unavailable: bool,
    _tick: gpui::Task<()>,
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([crate::key_binding("secondary-c", input::Copy, Some("ChatView"), cx)]);
}

struct Pin {
    id: String,
    pinned_by: String,
    ends_at_ms: Option<i64>,
    line: Rc<ChatLine>,
}

const PIN_POLL: std::time::Duration = std::time::Duration::from_secs(60);

pub struct ChatView {
    channel: String,
    channels: Vec<String>,
    rooms: std::collections::HashMap<String, String>,
    seen_sources: std::collections::VecDeque<String>,
    room_id: Option<String>,
    lines: Vec<Rc<ChatLine>>,
    list: ListState,
    input: Entity<TextInput>,
    completion: Option<Completion>,
    picker: Option<Entity<EmotePicker>>,
    user_card: Option<UserCard>,
    room_state: RoomState,
    chatters: Vec<String>,
    sent: Vec<String>,
    sent_index: Option<usize>,
    reply_to: Option<twitch::chat::ReplyTarget>,
    menu: Option<(usize, gpui::Point<gpui::Pixels>)>,
    thread: Option<String>,
    search: Option<Search>,
    warned_send_scope: bool,
    moderating: std::collections::HashSet<String>,
    scroll_seen: Option<std::time::Instant>,
    bar_drag: Option<(gpui::Pixels, gpui::Pixels)>,
    bar_hover: bool,
    bar_hide: Option<gpui::Task<()>>,
    focus: FocusHandle,
    app_state: Entity<AppState>,
    store: Entity<EmoteStore>,
    line_shared: Rc<LineShared>,
    line_style: Option<LineStyle>,
    replay: Option<Replay>,
    gift_groups: std::collections::HashMap<String, Rc<ChatLine>>,
    connection_lost: bool,
    pin: Option<Pin>,
    pin_dismissed: Option<String>,
    pin_expanded: bool,
    pin_shared: Rc<LineShared>,
    _pin_poll: Option<gpui::Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ChatViewEvent> for ChatView {}

impl Focusable for ChatView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ChatView {
    pub fn new(
        channel: &str,
        room_id: Option<String>,
        source: ChatSource,
        player: std::sync::Arc<player::Player>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::create(vec![channel.to_lowercase()], room_id, source, Some(player), window, cx)
    }

    pub fn new_combined(channels: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::create(channels.into_iter().map(|c| c.to_lowercase()).collect(), None, ChatSource::Live, None, window, cx)
    }

    fn create(
        channels: Vec<String>,
        room_id: Option<String>,
        source: ChatSource,
        player: Option<std::sync::Arc<player::Player>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let channel = channels.first().cloned().unwrap_or_default();
        let hub = ChatHub::global(cx);
        let store = EmoteStore::global(cx);
        let app_state = AppState::global(cx);
        let live = source == ChatSource::Live;
        if live {
            hub.update(cx, |hub, _| {
                for c in &channels {
                    hub.join(c);
                }
            });
        }

        let input = cx.new(|cx| {
            let mut i = TextInput::new("say something to the room…", cx);
            i.max_len = Some(500);
            i
        });
        let list = ListState::new(0, ListAlignment::Bottom, px(400.));

        let mut subs = Vec::new();
        subs.push(cx.subscribe(&hub, |this: &mut ChatView, _, ev: &ChatEvent, cx| this.on_chat_event(ev, cx)));
        subs.push(cx.subscribe_in(&input, window, Self::on_input_event));
        subs.push(cx.subscribe(&store, |this: &mut ChatView, _, ev: &EmoteStoreEvent, cx| {
            let EmoteStoreEvent::Updated(room) = ev;
            if room.is_none() || room.as_ref().is_some_and(|r| this.rooms.values().any(|v| v == r)) || *room == this.room_id {
                this.rebuild_lines(cx);
            }
        }));
        subs.push(cx.subscribe(&app_state, |this: &mut ChatView, _, ev: &StateEvent, cx| match ev {
            StateEvent::SettingsChanged => this.rebuild_lines(cx),
            StateEvent::MarksChanged => cx.notify(),
            StateEvent::AuthChanged => cx.notify(),
        }));
        cx.on_release(move |this: &mut ChatView, cx| {
            if this.replay.is_none()
                && let Some(hub) = ChatHub::try_global(cx)
            {
                let channels = this.channels.clone();
                hub.update(cx, |hub, _| {
                    for c in &channels {
                        hub.part(c);
                    }
                });
            }
        })
        .detach();

        let mut view = ChatView {
            channel: channel.clone(),
            channels: channels.clone(),
            rooms: Default::default(),
            seen_sources: Default::default(),
            room_id: None,
            lines: Vec::new(),
            list,
            input,
            completion: None,
            picker: None,
            user_card: None,
            room_state: RoomState::default(),
            chatters: Vec::new(),
            sent: Vec::new(),
            sent_index: None,
            reply_to: None,
            menu: None,
            thread: None,
            search: None,
            warned_send_scope: false,
            moderating: Default::default(),
            scroll_seen: None,
            bar_drag: None,
            bar_hover: false,
            bar_hide: None,
            focus: cx.focus_handle(),
            app_state,
            store,
            line_shared: Rc::new(LineShared::default()),
            line_style: None,
            replay: None,
            gift_groups: Default::default(),
            connection_lost: false,
            pin: None,
            pin_dismissed: None,
            pin_expanded: false,
            pin_shared: Rc::new(LineShared::default()),
            _pin_poll: None,
            _subs: subs,
        };
        let weak = cx.entity().downgrade();
        view.list.set_scroll_handler(move |_, _, cx| {
            weak.update(cx, |this, cx| this.on_scrolled(cx)).ok();
        });
        if let Some(room) = room_id {
            view.set_room(room, cx);
        }
        match source {
            ChatSource::Live => {
                let names = channels.iter().map(|c| format!("#{c}")).collect::<Vec<_>>().join(", ");
                view.push_line(message::system_line(&channel, &format!("Joining {names}…")), cx);
                view.load_recent(cx);
                if channels.len() == 1 {
                    view.poll_pins(cx);
                }
            }
            ChatSource::Vod(id) => {
                view.push_line(message::system_line(&channel, "Chat replay: messages appear as the video plays."), cx);
                view.start_replay(Some(id), 0.0, player.expect("replay needs a player"), cx)
            }
            ChatSource::Clip(slug) => {
                view.push_line(message::system_line(&channel, "Looking up chat replay for this clip…"), cx);
                view.start_replay(None, 0.0, player.expect("replay needs a player"), cx);
                cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
                    let src = runtime::spawn(async move { twitch::gql::clip_source(&runtime::http(), &slug).await }).await;
                    this.update(cx, |this, cx| {
                        let Some(r) = this.replay.as_mut() else { return };
                        match src {
                            Ok(Some((video_id, offset))) => {
                                r.video_id = Some(video_id);
                                r.base = offset;
                                r.next_offset = offset as u32;
                            }
                            _ => {
                                r.unavailable = true;
                                let channel = this.channel.clone();
                                this.push_line(
                                    message::system_line(&channel, "Chat replay isn't available for this clip (its VOD is gone)."),
                                    cx,
                                );
                            }
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
        view
    }

    fn start_replay(&mut self, video_id: Option<String>, base: f64, player: std::sync::Arc<player::Player>, cx: &mut Context<Self>) {
        let tick = cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            if this.update(cx, |this, cx| this.tick_replay(cx)).is_err() {
                break;
            }
        });
        self.replay = Some(Replay {
            player,
            video_id,
            base,
            pending: Default::default(),
            seen: Default::default(),
            next_offset: base as u32,
            fetching: false,
            exhausted: false,
            exhausted_at: None,
            last_pos: -1.0,
            unavailable: false,
            _tick: tick,
        });
    }

    fn tick_replay(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.replay.as_mut() else { return };
        if r.unavailable || r.video_id.is_none() {
            return;
        }
        let status = r.player.status();
        if matches!(status.state, player::PlaybackState::Idle | player::PlaybackState::Loading) && r.last_pos >= 0.0 {
            return;
        }
        let pos = r.base + status.position;
        let jumped_back = r.last_pos >= 0.0 && pos < r.last_pos - 3.0;
        let jumped_ahead = r.pending.back().map(|(o, _)| *o).unwrap_or(r.next_offset as f64) < pos - 20.0;
        if jumped_back || jumped_ahead {
            r.pending.clear();
            r.seen.clear();
            r.next_offset = (pos - 5.0).max(0.0) as u32;
            r.exhausted = false;
            if jumped_back {
                self.lines.clear();
                self.list.reset(0);
                self.line_shared.clear_selection();
            }
        }
        let r = self.replay.as_mut().unwrap();
        r.last_pos = pos;
        let mut due = Vec::new();
        while r.pending.front().is_some_and(|(o, _)| *o <= pos) {
            if let Some((_, m)) = r.pending.pop_front() {
                due.push(m);
            }
        }
        if r.exhausted {
            let near_end = status.duration.is_some_and(|d| r.base + d - pos < 30.0);
            if !near_end && r.exhausted_at.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(15)) {
                r.exhausted = false;
                r.next_offset = r.next_offset.max(pos as u32);
            }
        }
        let need_more = !r.fetching && !r.exhausted && (r.next_offset as f64) < pos + 15.0;
        let request = need_more.then(|| (r.video_id.clone().unwrap_or_default(), r.next_offset));
        if let Some((video_id, offset)) = request {
            r.fetching = true;
            cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
                let vid = video_id.clone();
                let page = runtime::spawn(async move { twitch::gql::video_comments(&runtime::http(), &vid, offset).await }).await;
                this.update(cx, |this, _| {
                    let Some(r) = this.replay.as_mut() else { return };
                    r.fetching = false;
                    let page = match page {
                        Ok(p) => p,
                        Err(e) => {
                            log::warn!("chat replay fetch at {offset}s failed: {e:#}");
                            r.next_offset = offset + 5;
                            return;
                        }
                    };
                    log::debug!(
                        "chat replay: {} comments from {offset}s ({:?}..{:?}), more={}",
                        page.comments.len(),
                        page.comments.first().map(|c| c.offset),
                        page.comments.last().map(|c| c.offset),
                        page.has_more
                    );
                    let page_len = page.comments.len();
                    let mut max_offset = offset as f64;
                    for c in page.comments {
                        max_offset = max_offset.max(c.offset);
                        if r.seen.insert(c.message.id.clone()) {
                            r.pending.push_back((c.offset, c.message));
                        }
                    }
                    let empty = page_len == 0;
                    let next = max_offset.floor() as u32;
                    r.next_offset = if empty { offset + 20 } else if next <= offset { offset + 1 } else { next };
                    if !page.has_more {
                        r.exhausted = true;
                        r.exhausted_at = Some(std::time::Instant::now());
                    }
                    if r.seen.len() > 20_000 {
                        r.seen.clear();
                    }
                })
                .ok();
            })
            .detach();
        }
        if !due.is_empty() {
            let settings = self.settings(cx).clone();
            let me = self.app_state.read(cx).my_login().map(|s| s.to_string());
            for m in due.into_iter().filter(|m| !settings.filters.hides(&m.login, &m.text)) {
                if let Some(room) = m.room_id.clone() {
                    self.set_room(room, cx);
                }
                self.note_chatter(&m.display_name);
                let line = self.store.update(cx, |store, _| message::build_line(m, store, &settings, me.as_deref(), false));
                self.push_line(line, cx);
            }
        }
    }

    fn poll_pins(&mut self, cx: &mut Context<Self>) {
        let login = self.channel.clone();
        self._pin_poll = Some(cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| loop {
            let l = login.clone();
            let res = runtime::spawn(async move { twitch::gql::pinned_message(&runtime::http(), &l).await }).await;
            if this.update(cx, |this, cx| this.set_pin(res, cx)).is_err() {
                break;
            }
            cx.background_executor().timer(PIN_POLL).await;
        }));
    }

    fn set_pin(&mut self, res: anyhow::Result<Option<twitch::gql::PinnedMessage>>, cx: &mut Context<Self>) {
        let p = match res {
            Ok(p) => p,
            Err(e) => {
                log::debug!("pinned message: {e:#}");
                return;
            }
        };
        let Some(p) = p else {
            if self.pin.take().is_some() {
                self.pin_shared.clear_selection();
                cx.notify();
            }
            return;
        };
        if self.pin.as_ref().is_some_and(|cur| cur.id == p.id) {
            return;
        }
        let settings = self.settings(cx).clone();
        let me = self.app_state.read(cx).my_login().map(|s| s.to_string());
        let line = self.store.update(cx, |store, _| message::build_line(p.message, store, &settings, me.as_deref(), false));
        self.pin = Some(Pin { id: p.id, pinned_by: p.pinned_by, ends_at_ms: p.ends_at_ms, line: Rc::new(line) });
        self.pin_expanded = false;
        self.pin_shared.clear_selection();
        cx.notify();
    }

    fn render_pin(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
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
                Hit::Name { user_id, login, display_name } => this.open_user_card(user_id, login, display_name, window, cx),
                Hit::Mention(login) => this.open_user_card(String::new(), login.clone(), login, window, cx),
                Hit::Link(url) => cx.open_url(&url),
                _ => {}
            })
            .ok();
        });
        let small_button = |id: &'static str, icon_name: &str, tip: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(22.))
                .rounded(theme::radius_sm())
                .cursor_pointer()
                .hover(|d| d.bg(theme::surface()))
                .child(icon(icon_name).size_3p5().text_color(theme::text_muted()))
                .tooltip(move |_, cx| Tooltip::view(tip, cx))
        };
        let by = if pin.pinned_by.is_empty() { "pinned".to_string() } else { format!("pinned · {}", pin.pinned_by.to_lowercase()) };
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
                .border_1()
                .border_color(theme::border())
                .bg(theme::bg())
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
                        .child(div().font_family(theme::mono_font()).text_size(px(10.5)).text_color(theme::text_dim()).child(by))
                        .child(div().flex_1())
                        .when(tall, |d| {
                            d.child(
                                small_button("pin-expand", if expanded { "chevron-up" } else { "chevron-down" }, if expanded { "Show less" } else { "Show all" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pin_expanded = !this.pin_expanded;
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(small_button("pin-close", "x", "Hide pinned message (the pin above brings it back)").on_click(cx.listener(|this, _, _, cx| {
                            this.pin_dismissed = this.pin.as_ref().map(|p| p.id.clone());
                            this.pin_shared.clear_selection();
                            cx.notify();
                        }))),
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
                                    gpui::linear_color_stop(theme::bg().opacity(0.), 0.),
                                    gpui::linear_color_stop(theme::bg(), 1.),
                                )),
                            )
                        }),
                )
                .map(|d| {
                    if tall {
                        d.child(
                            div()
                                .id("pin-more")
                                .flex()
                                .items_center()
                                .gap_1()
                                .px_2()
                                .h(px(20.))
                                .cursor_pointer()
                                .border_t_1()
                                .border_color(theme::border())
                                .font_family(theme::mono_font())
                                .text_size(px(10.))
                                .text_color(theme::accent_ink())
                                .hover(|s| s.bg(theme::surface_2()))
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

    fn live_pin(&self) -> Option<&Pin> {
        self.pin.as_ref().filter(|p| !p.ends_at_ms.is_some_and(|end| end <= chrono::Utc::now().timestamp_millis()))
    }

    fn combined(&self) -> bool {
        self.channels.len() > 1
    }

    fn set_target(&mut self, channel: &str, cx: &mut Context<Self>) {
        if !self.channels.iter().any(|c| c == channel) || self.channel == channel {
            return;
        }
        self.channel = channel.to_string();
        self.room_id = self.rooms.get(channel).cloned();
        self.room_state = RoomState::default();
        self.picker = None;
        cx.notify();
    }

    fn note_room(&mut self, channel: &str, room: String, cx: &mut Context<Self>) {
        if channel == self.channel {
            self.set_room(room.clone(), cx);
        } else {
            self.store.update(cx, |s, cx| s.ensure_channel(&room, cx));
        }
        if self.combined() {
            self.store.update(cx, |s, cx| s.ensure_origin(&room, cx));
        }
        self.rooms.insert(channel.to_string(), room);
    }

    fn settings<'a>(&self, cx: &'a App) -> &'a ChatSettings {
        &self.app_state.read(cx).settings.chat
    }

    fn set_room(&mut self, room: String, cx: &mut Context<Self>) {
        if self.room_id.as_deref() == Some(room.as_str()) {
            return;
        }
        self.room_id = Some(room.clone());
        self.store.update(cx, |s, cx| s.ensure_channel(&room, cx));
    }

    fn load_recent(&mut self, cx: &mut Context<Self>) {
        if !self.settings(cx).load_recent_messages {
            return;
        }
        for channel in self.channels.clone() {
        cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
            let ch = channel.clone();
            let msgs = runtime::spawn(async move {
                twitch::chat::recent_messages(&runtime::http(), &ch, 100).await
            })
            .await;
            let Ok(mut msgs) = msgs else { return };
            this.update(cx, |this, cx| {
                let filters = this.settings(cx).filters.clone();
                msgs.retain(|m| !filters.hides(&m.login, &m.text));
                if let Some(room) = msgs.iter().find_map(|m| m.room_id.clone()) {
                    this.note_room(&channel, room, cx);
                }
                let show_origin = this.combined();
                for m in &msgs {
                    if let Some(r) = message::origin_room(m, show_origin) {
                        this.store.update(cx, |s, cx| s.ensure_origin(&r, cx));
                    }
                }
                let settings = this.settings(cx).clone();
                let me = this.app_state.read(cx).my_login().map(|s| s.to_string());
                let mut lines: Vec<Rc<ChatLine>> = this.store.update(cx, |store, _| {
                    msgs.into_iter()
                        .map(|m| Rc::new(message::build_line(m, store, &settings, me.as_deref(), show_origin)))
                        .collect()
                });
                for l in &lines {
                    this.note_chatter(&l.msg.display_name);
                }
                let n = lines.len();
                lines.extend(this.lines.drain(..));
                this.lines = lines;
                if show_origin {
                    this.lines.sort_by_key(|l| l.msg.timestamp_ms);
                    this.list.reset(this.lines.len());
                    this.line_shared.clear_selection();
                } else {
                    this.list.splice(0..0, n);
                    this.line_shared.lines_inserted(n);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        }
    }

    fn rebuild_lines(&mut self, cx: &mut Context<Self>) {
        let show_origin = self.combined();
        let settings = self.settings(cx).clone();
        let me = self.app_state.read(cx).my_login().map(|s| s.to_string());
        let mut lines = std::mem::take(&mut self.lines);
        self.line_shared.clear_selection();
        let before = lines.len();
        lines.retain(|l| l.system || !settings.filters.hides(&l.msg.login, &l.msg.text));
        if lines.len() != before {
            self.list.reset(lines.len());
        }
        self.lines = self.store.update(cx, |store, _| {
            lines
                .into_iter()
                .map(|l| {
                    if l.system && l.msg.login.is_empty() {
                        return l;
                    }
                    let timed_out = l.timed_out;
                    let mut nl = message::build_line(l.msg.clone(), store, &settings, me.as_deref(), show_origin);
                    nl.timed_out = timed_out;
                    nl.gift = std::cell::RefCell::new(l.gift.borrow().clone());
                    Rc::new(nl)
                })
                .collect()
        });
        for line in &self.lines {
            if let (Some(group), true) = (line.msg.gift_group.clone(), line.gift.borrow().is_some()) {
                if self.gift_groups.contains_key(&group) {
                    self.gift_groups.insert(group, line.clone());
                }
            }
        }
        cx.notify();
    }

    fn at_bottom(&self) -> bool {
        self.list.logical_scroll_top().item_ix >= self.list.item_count()
    }

    fn push_line(&mut self, line: ChatLine, cx: &mut Context<Self>) {
        self.lines.push(Rc::new(line));
        let n = self.lines.len();
        self.list.splice(n - 1..n - 1, 1);
        let max = self.settings(cx).max_messages.max(50);
        if self.lines.len() > max && self.at_bottom() {
            let excess = self.lines.len() - max;
            self.lines.drain(..excess);
            self.list.splice(0..excess, 0);
            self.line_shared.lines_removed(excess);
        }
        if self.search.is_some() {
            self.update_search(cx);
        }
        cx.notify();
    }

    fn note_chatter(&mut self, name: &str) {
        if name.is_empty() {
            return;
        }
        if let Some(i) = self.chatters.iter().position(|c| c == name) {
            self.chatters.remove(i);
        }
        self.chatters.push(name.to_string());
        if self.chatters.len() > 500 {
            self.chatters.remove(0);
        }
    }

    fn on_chat_event(&mut self, ev: &ChatEvent, cx: &mut Context<Self>) {
        if self.replay.is_some() {
            return;
        }
        match ev {
            ChatEvent::Message(m) if self.channels.contains(&m.channel) => {
                if !m.id.is_empty() && self.lines.iter().rev().take(80).any(|l| l.msg.id == m.id) {
                    return;
                }
                if let Some(room) = m.room_id.clone().filter(|r| self.rooms.get(&m.channel) != Some(r)) {
                    self.note_room(&m.channel.clone(), room, cx);
                }
                let show_origin = self.combined();
                if show_origin {
                    if let Some(src) = m.source_id.clone() {
                        if self.seen_sources.contains(&src) {
                            return;
                        }
                        self.seen_sources.push_back(src);
                        if self.seen_sources.len() > 500 {
                            self.seen_sources.pop_front();
                        }
                    }
                }
                let settings = self.settings(cx).clone();
                if settings.filters.hides(&m.login, &m.text) {
                    return;
                }
                let me = self.app_state.read(cx).my_login().map(|s| s.to_string());
                let mut msg = m.clone();
                if msg.room_id.is_none() {
                    msg.room_id = self.rooms.get(&msg.channel).cloned();
                }
                let own = me.as_deref().is_some_and(|me| me.eq_ignore_ascii_case(&msg.login));
                if !own && !msg.historical {
                    let mentioned = me.as_deref().is_some_and(|me| msg.text.to_lowercase().contains(&me.to_lowercase()));
                    if msg.first_message && settings.first_chatter_alert && self.moderating.contains(&msg.channel) {
                        crate::sound::play(&settings.first_chatter_sound);
                    } else if mentioned {
                        crate::sound::play(&settings.mention_sound);
                    }
                }
                if let Some(r) = message::origin_room(&msg, show_origin) {
                    self.store.update(cx, |s, cx| s.ensure_origin(&r, cx));
                }
                self.note_chatter(&msg.display_name);
                if msg.notice_id.as_deref() == Some("subgift") {
                    if let Some(parent) = msg.gift_group.as_ref().and_then(|g| self.gift_groups.get(g)) {
                        if let Some(gift) = parent.gift.borrow_mut().as_mut() {
                            gift.recipients.push(msg.gift_recipient.clone().unwrap_or_default());
                        }
                        *parent.layout.borrow_mut() = None;
                        cx.notify();
                        return;
                    }
                }
                let group = msg.gift_group.clone().filter(|_| msg.notice_id.as_deref() == Some("submysterygift"));
                let line = self.store.update(cx, |store, _| message::build_line(msg, store, &settings, me.as_deref(), show_origin));
                self.push_line(line, cx);
                if let (Some(group), Some(line)) = (group, self.lines.last()) {
                    self.gift_groups.insert(group, line.clone());
                    if self.gift_groups.len() > 50 {
                        let oldest = self.gift_groups.keys().next().cloned();
                        if let Some(k) = oldest {
                            self.gift_groups.remove(&k);
                        }
                    }
                }
            }
            ChatEvent::UserState { channel, state } if self.channels.contains(channel) => {
                let is_mod = state.badges.iter().any(|b| matches!(b.set.as_str(), "moderator" | "broadcaster" | "lead_moderator"));
                if is_mod {
                    self.moderating.insert(channel.clone());
                } else {
                    self.moderating.remove(channel);
                }
            }
            ChatEvent::Joined(c) if self.channels.contains(c) => {
                let line = message::system_line(c, &format!("Joined #{c}"));
                self.push_line(line, cx);
            }
            ChatEvent::Disconnected(_) => {
                if !self.connection_lost {
                    self.connection_lost = true;
                    let line = message::system_line(&self.channel, "Lost connection to chat. Reconnecting…");
                    self.push_line(line, cx);
                }
                cx.notify();
            }
            ChatEvent::Connected => {
                if std::mem::take(&mut self.connection_lost) {
                    let line = message::system_line(&self.channel, "Reconnected to chat.");
                    self.push_line(line, cx);
                }
                cx.notify();
            }
            ChatEvent::RoomState { channel, state } if self.channels.contains(channel) => {
                if let Some(room) = state.room_id.clone() {
                    self.note_room(&channel.clone(), room, cx);
                }
                if *channel == self.channel {
                    self.room_state = state.clone();
                }
                cx.notify();
            }
            ChatEvent::ClearChat { channel, user_id, duration } if self.channels.contains(channel) => {
                match user_id {
                    Some(uid) => {
                        let mut name = String::new();
                        for l in self.lines.iter_mut().filter(|l| &l.msg.user_id == uid && (l.msg.channel == *channel || l.msg.channel.is_empty())) {
                            name = l.msg.display_name.clone();
                            if let Some(line) = Rc::get_mut(l) {
                                line.timed_out = true;
                            } else {
                                let mut nl = rebuild_clone(l);
                                nl.timed_out = true;
                                *l = Rc::new(nl);
                            }
                        }
                        let text = match duration {
                            Some(d) => format!("{name} has been timed out for {d}s."),
                            None => format!("{name} has been banned."),
                        };
                        if !name.is_empty() {
                            self.push_line(message::system_line(&self.channel, &text), cx);
                        }
                    }
                    None => {
                        self.push_line(message::system_line(&self.channel, "Chat has been cleared by a moderator."), cx);
                    }
                }
                cx.notify();
            }
            ChatEvent::ClearMessage { channel, message_id } if self.channels.contains(channel) => {
                for l in self.lines.iter_mut().filter(|l| &l.msg.id == message_id) {
                    let mut nl = rebuild_clone(l);
                    nl.msg.deleted = true;
                    *l = Rc::new(nl);
                }
                cx.notify();
            }
            ChatEvent::Notice { channel, text } if channel.as_ref().is_none_or(|c| self.channels.contains(c)) => {
                let line = message::system_line(&self.channel, text);
                self.push_line(line, cx);
            }
            _ => {}
        }
    }

    fn on_input_event(&mut self, input: &Entity<TextInput>, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Changed => {
                self.sent_index = None;
                self.update_completion(cx);
            }
            InputEvent::Submit => self.submit(window, cx),
            InputEvent::Tab => {
                if self.completion.is_some() {
                    self.accept_completion(cx);
                } else {
                    self.update_completion_forced(cx, true);
                    if self.completion.as_ref().is_some_and(|c| c.items.len() == 1) {
                        self.accept_completion(cx);
                    }
                }
            }
            InputEvent::Up | InputEvent::Down => {
                let up = *ev == InputEvent::Up;
                if let Some(c) = self.completion.as_mut() {
                    let n = c.items.len();
                    c.selected = if up { (c.selected + n - 1) % n } else { (c.selected + 1) % n };
                    cx.notify();
                } else if !self.sent.is_empty() {
                    let idx = match (self.sent_index, up) {
                        (None, true) => Some(self.sent.len() - 1),
                        (None, false) => None,
                        (Some(i), true) => Some(i.saturating_sub(1)),
                        (Some(i), false) => (i + 1 < self.sent.len()).then_some(i + 1),
                    };
                    let text = idx.map(|i| self.sent[i].clone()).unwrap_or_default();
                    input.update(cx, |i, cx| i.set_text(text, cx));
                    self.sent_index = idx;
                    self.completion = None;
                }
            }
            InputEvent::Escape => {
                if self.completion.take().is_none() {
                    self.picker = None;
                    self.reply_to = None;
                }
                cx.notify();
            }
            _ => {}
        }
    }

    fn submit(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let reply = self.reply_to.take();
        let helix = self.app_state.read(cx).helix.clone();
        let channel = self.channel.clone();
        match (helix.filter(|h| h.can_send_chat()), self.room_id.clone()) {
            (Some(helix), Some(room)) if !text.starts_with('/') => {
                let (t, r, text) = (text.clone(), reply.clone(), text.clone());
                cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
                    let parent = r.as_ref().map(|r| r.id.clone());
                    let result = runtime::spawn(async move { helix.send_chat_message(&room, &t, parent.as_deref()).await }).await;
                    this.update(cx, |this, cx| match result {
                        Ok(id) => ChatHub::global(cx).read(cx).echo(&channel, &text, reply, id),
                        Err(e) => {
                            let line = message::system_line(&channel, &format!("Message not sent: {e}"));
                            this.push_line(line, cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
            _ => {
                if self.app_state.read(cx).helix.as_ref().is_some_and(|h| !h.can_send_chat()) && !self.warned_send_scope {
                    self.warned_send_scope = true;
                    let line = message::system_line(
                        &channel,
                        "Twitch may silently drop messages sent this way. Log out and back in (Settings → Account) to let Other Place send through Twitch's chat API.",
                    );
                    self.push_line(line, cx);
                }
                ChatHub::global(cx).read(cx).send(&channel, &text, reply);
            }
        }
        self.sent.push(text);
        if self.sent.len() > 100 {
            self.sent.remove(0);
        }
        self.sent_index = None;
        self.completion = None;
        self.input.update(cx, |i, cx| i.set_text("", cx));
        self.list.scroll_to(gpui::ListOffset { item_ix: self.lines.len(), offset_in_item: px(0.) });
        cx.notify();
    }

    fn update_completion(&mut self, cx: &mut Context<Self>) {
        self.update_completion_forced(cx, false);
    }

    fn update_completion_forced(&mut self, cx: &mut Context<Self>, forced: bool) {
        let settings = self.settings(cx).clone();
        let (text, cursor) = {
            let i = self.input.read(cx);
            (i.text().to_string(), i.cursor())
        };
        let before = &text[..cursor.min(text.len())];
        let word_start = before.rfind(char::is_whitespace).map(|i| i + 1).unwrap_or(0);
        let word = &before[word_start..];
        let range = word_start..cursor;

        let mut items: Vec<CompletionItem> = Vec::new();
        if let Some(prefix) = word.strip_prefix('@') {
            if !prefix.is_empty() || forced {
                let p = prefix.to_lowercase();
                items = self
                    .chatters
                    .iter()
                    .rev()
                    .filter(|c| c.to_lowercase().starts_with(&p))
                    .take(20)
                    .map(|c| CompletionItem::User(c.clone()))
                    .collect();
            }
        } else {
            let query = word.strip_prefix(':').unwrap_or(word);
            let min = if forced { 1 } else { settings.autocomplete_min_chars.max(1) };
            let enabled = settings.autocomplete || forced || word.starts_with(':');
            if enabled && query.chars().count() >= min {
                let q = query.to_lowercase();
                let all = self.store.read(cx).all_for_room(self.room_id.as_deref(), &settings);
                let mut prefix: Vec<EmoteRef> = Vec::new();
                let mut contains: Vec<EmoteRef> = Vec::new();
                for e in all {
                    let n = e.name.to_lowercase();
                    if n.starts_with(&q) {
                        prefix.push(e);
                    } else if n.contains(&q) {
                        contains.push(e);
                    }
                }
                let app = self.app_state.read(cx);
                let fav_first = settings.autocomplete_favorites_first;
                let not_fav = |e: &EmoteRef| !(fav_first && app.is_favorite_emote(e));
                prefix.sort_by_key(|e| (not_fav(e), e.name.len(), e.name.clone()));
                contains.sort_by_key(|e| (not_fav(e), e.name.len(), e.name.clone()));
                items = prefix
                    .into_iter()
                    .chain(contains)
                    .take(40)
                    .map(CompletionItem::Emote)
                    .collect();
                if forced {
                    items.extend(
                        self.chatters
                            .iter()
                            .rev()
                            .filter(|c| c.to_lowercase().starts_with(&q))
                            .take(5)
                            .map(|c| CompletionItem::User(c.clone())),
                    );
                }
            }
        }
        self.completion = (!items.is_empty()).then_some(Completion { range, items, selected: 0 });
        cx.notify();
    }

    fn accept_completion(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.completion.take() else { return };
        let Some(item) = c.items.get(c.selected) else { return };
        let text = match item {
            CompletionItem::Emote(e) => format!("{} ", e.name),
            CompletionItem::User(u) => {
                let word = &self.input.read(cx).text()[c.range.clone()];
                if word.starts_with('@') { format!("@{u} ") } else { format!("{u} ") }
            }
        };
        self.input.update(cx, |i, cx| i.replace_range(c.range.clone(), &text, cx));
        self.completion = None;
        cx.notify();
    }

    fn insert_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| {
            let cur = i.cursor();
            let needs_space = cur > 0 && !i.text()[..cur].ends_with(' ');
            let t = if needs_space { format!(" {text} ") } else { format!("{text} ") };
            i.replace_range(cur..cur, &t, cx);
        });
        self.completion = None;
        let fh = self.input.focus_handle(cx);
        window.focus(&fh, cx);
    }

    fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.take().is_some() {
            cx.notify();
            return;
        }
        let room = self.room_id.clone();
        let picker = cx.new(|cx| EmotePicker::new(room, window, cx));
        self._subs.push(cx.subscribe_in(&picker, window, |this: &mut ChatView, _, ev: &PickerEvent, window, cx| match ev {
            PickerEvent::Pick(name) => this.insert_text(name, window, cx),
            PickerEvent::Close => {
                this.picker = None;
                cx.notify();
            }
        }));
        let fh = picker.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
        self.picker = Some(picker);
        cx.notify();
    }

    fn open_user_card(&mut self, user_id: String, login: String, display_name: String, window: &mut Window, cx: &mut Context<Self>) {
        let note_text = self
            .app_state
            .read(cx)
            .marks
            .get(&user_id, &login)
            .map(|m| m.note.clone())
            .unwrap_or_default();
        let note = cx.new(|cx| {
            let mut i = TextInput::new("Add a private note…", cx);
            i.set_text(note_text, cx);
            i
        });
        let (uid, lg, dn) = (user_id.clone(), login.clone(), display_name.clone());
        let sub = cx.subscribe_in(&note, window, move |this: &mut ChatView, note, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Changed | InputEvent::Submit) {
                let text = note.read(cx).text().to_string();
                let (uid, lg, dn) = (uid.clone(), lg.clone(), dn.clone());
                this.app_state.update(cx, |s, cx| s.update_mark(&uid, &lg, &dn, cx, |m| m.note = text));
            }
        });
        self.user_card = Some(UserCard { user_id: user_id.clone(), login: login.clone(), display_name, note, info: None, _sub: sub });
        cx.notify();

        let helix = self.app_state.read(cx).helix.clone();
        if let Some(helix) = helix {
            cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
                let info = runtime::spawn(async move {
                    if user_id.is_empty() {
                        helix.user_by_login(&login).await.ok().flatten()
                    } else {
                        helix.users_by_id(&[user_id]).await.ok().and_then(|mut v| v.pop())
                    }
                })
                .await;
                this.update(cx, |this, cx| {
                    if let Some(card) = this.user_card.as_mut() {
                        card.info = info;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    fn render_user_card(&self, card: &UserCard, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.app_state.read(cx);
        let mark = state.marks.get(&card.user_id, &card.login).cloned().unwrap_or_default();
        let avatar = card.info.as_ref().map(|u| u.profile_image_url.clone()).unwrap_or_default();
        let created = card
            .info
            .as_ref()
            .map(|u| format!("Account created {}", widgets::relative_time(&u.created_at)))
            .unwrap_or_default();
        let recent: Vec<Rc<ChatLine>> = self
            .lines
            .iter()
            .rev()
            .filter(|l| {
                !l.system && (l.msg.user_id == card.user_id && !card.user_id.is_empty() || l.msg.login.eq_ignore_ascii_case(&card.login))
            })
            .take(15)
            .cloned()
            .collect();
        let settings = state.settings.chat.clone();
        let tag_buttons = UserTag::ALL.iter().map(|tag| {
            let active = mark.tag == Some(*tag);
            let (uid, login, dn) = (card.user_id.clone(), card.login.clone(), card.display_name.clone());
            let tag = *tag;
            let app_state = self.app_state.clone();
            div()
                .id(SharedString::from(format!("tag-{}", tag.label())))
                .px_2()
                .py_1()
                .rounded(theme::radius_sm())
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .border_1()
                .border_color(theme::tag_color(tag))
                .text_color(if active { gpui::black().into() } else { theme::tag_color(tag) })
                .when(active, |d| d.bg(theme::tag_color(tag)))
                .child(tag.label())
                .on_click(move |_, _, cx| {
                    app_state.update(cx, |s, cx| {
                        s.update_mark(&uid, &login, &dn, cx, |m| m.tag = if active { None } else { Some(tag) })
                    });
                })
        });
        let login_for_profile = card.login.clone();
        let mention = card.display_name.clone();
        div()
            .id("user-card")
            .occlude()
            .absolute()
            .top_2()
            .left_2()
            .right_2()
            .max_h(px(460.))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(theme::radius_md())
            .bg(theme::surface_2())
            .border_1()
            .border_color(theme::border())
            .shadow_lg()
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(widgets::avatar(avatar, px(44.)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(widgets::fit_name("card-name", card.display_name.clone()).font_weight(FontWeight::BOLD).text_color(theme::text()))
                            .child(div().text_xs().text_color(theme::text_dim()).child(created)),
                    )
                    .child(icon_button("close-card", "x", cx.listener(|this, _, _, cx| {
                        this.user_card = None;
                        cx.notify();
                    }))),
            )
            .child(div().flex().gap_1p5().children(tag_buttons))
            .child(crate::widgets::input::text_field(&card.note, window, cx))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(widgets::button("card-profile", "Profile", widgets::ButtonStyle::Secondary, cx.listener(move |this, _, _, cx| {
                        this.user_card = None;
                        cx.emit(ChatViewEvent::OpenProfile(login_for_profile.clone()));
                    })))
                    .child(widgets::button("card-mention", "Mention", widgets::ButtonStyle::Secondary, cx.listener(move |this, _, window, cx| {
                        this.user_card = None;
                        this.insert_text(&format!("@{mention}"), window, cx);
                    }))),
            )
            .child(widgets::section_title("Recent messages"))
            .child(
                div()
                    .id("card-recent")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .overflow_y_scroll()
                    .children(recent.into_iter().rev().enumerate().map(|(i, l)| {
                        div()
                            .id(("recent", i))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px(3.))
                            .text_color(theme::text())
                            .child(div().text_color(theme::text_dim()).text_xs().child(l.time.clone()))
                            .children(render_fragments(&l, 10_000 + i * 100, &settings, cx))
                    })),
            )
            .into_any_element()
    }

    fn render_line(&mut self, ix: usize, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.lines.get(ix).cloned() else { return div().into_any_element() };
        let Some(style) = self.line_style.clone() else { return div().into_any_element() };
        let mark = if line.system {
            None
        } else {
            self.app_state.read(cx).marks.get(&line.msg.user_id, &line.msg.login).cloned()
        };
        let tag = mark.as_ref().and_then(|m| m.tag);
        let note = mark.map(|m| m.note).filter(|n| !n.trim().is_empty());
        let weak = cx.entity().downgrade();
        let on_hit: Rc<dyn Fn(Hit, &mut Window, &mut App)> = Rc::new(move |hit, window, cx| {
            weak.update(cx, |this, cx| match hit {
                Hit::Name { user_id, login, display_name } => this.open_user_card(user_id, login, display_name, window, cx),
                Hit::Mention(login) => this.open_user_card(String::new(), login.clone(), login, window, cx),
                Hit::Link(url) => cx.open_url(&url),
                Hit::Thread(ix) => {
                    this.thread = this.lines.get(ix).and_then(|l| l.msg.thread_id.clone());
                    this.menu = None;
                    cx.notify();
                }
                Hit::Menu(ix, pos) => {
                    this.menu = Some((ix, pos));
                    cx.notify();
                }
                Hit::ToggleGift(group) => {
                    let line = this.lines.iter().rev().find(|l| l.msg.gift_group.as_deref() == Some(group.as_str()) && l.gift.borrow().is_some());
                    if let Some(line) = line {
                        if let Some(g) = line.gift.borrow_mut().as_mut() {
                            g.expanded = !g.expanded;
                        }
                        *line.layout.borrow_mut() = None;
                    }
                    cx.notify();
                }
            })
            .ok();
        });
        MessageElement::new(line, ix, style, tag, note, self.line_shared.clone(), on_hit).into_any_element()
    }

    fn on_scrolled(&mut self, cx: &mut Context<Self>) {
        self.scroll_seen = Some(std::time::Instant::now());
        self.bar_hide = Some(cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
            cx.background_executor().timer(std::time::Duration::from_millis(1300)).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        }));
        cx.notify();
    }

    fn render_scrollbar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.search.is_some() {
            return None;
        }
        let vh = self.list.viewport_bounds().size.height;
        let max = self.list.max_offset_for_scrollbar().y;
        if max <= px(1.) || vh <= px(1.) {
            return None;
        }
        let top = -self.list.scroll_px_offset_for_scrollbar().y;
        let recent = self.scroll_seen.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(1200));
        let shown = recent || self.bar_hover || self.bar_drag.is_some();
        let thumb_h = (vh * (vh / (vh + max))).max(px(28.));
        let y = (vh - thumb_h) * (top / max).clamp(0., 1.);
        Some(
            div()
                .id("chat-scrollbar")
                .absolute()
                .top_0()
                .right_0()
                .w(px(12.))
                .h_full()
                .on_hover(cx.listener(|this, h: &bool, _, cx| {
                    this.bar_hover = *h;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("chat-scroll-thumb")
                        .absolute()
                        .top(y)
                        .right(px(2.))
                        .w(px(if self.bar_hover || self.bar_drag.is_some() { 8. } else { 5. }))
                        .h(thumb_h)
                        .rounded_full()
                        .bg(theme::text_muted())
                        .opacity(if shown { 0.55 } else { 0. })
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.list.scrollbar_drag_started();
                            this.bar_drag = Some((e.position.y, top));
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    fn drag_scrollbar(&mut self, mouse_y: gpui::Pixels, cx: &mut Context<Self>) {
        let Some((start_y, start_top)) = self.bar_drag else { return };
        let vh = self.list.viewport_bounds().size.height;
        let max = self.list.max_offset_for_scrollbar().y;
        let thumb_h = (vh * (vh / (vh + max))).max(px(28.));
        let track = (vh - thumb_h).max(px(1.));
        let new_top = (start_top + (mouse_y - start_y) * (max / track)).max(px(0.)).min(max);
        self.list.set_offset_from_scrollbar(gpui::point(px(0.), new_top));
        self.scroll_seen = Some(std::time::Instant::now());
        cx.notify();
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
        self.search = Some(Search { input, hits: Vec::new(), list: ListState::new(0, ListAlignment::Bottom, px(400.)), _sub: sub });
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        let fh = self.input.focus_handle(cx);
        window.focus(&fh, cx);
        cx.notify();
    }

    fn update_search(&mut self, cx: &mut Context<Self>) {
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

    fn start_reply(&mut self, line: &ChatLine, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_to = Some(twitch::chat::ReplyTarget {
            id: line.msg.id.clone(),
            thread_id: line.msg.thread_id.clone(),
            name: line.msg.display_name.clone(),
            body: line.msg.text.clone(),
        });
        let fh = self.input.focus_handle(cx);
        window.focus(&fh, cx);
        cx.notify();
    }

    fn render_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (ix, pos) = self.menu?;
        let line = self.lines.get(ix)?.clone();

        let msg = &line.msg;
        let can_reply = self.replay.is_none() && !msg.id.is_empty() && self.app_state.read(cx).my_login().is_some();
        let saved = self.app_state.read(cx).is_snippet(&msg.id);
        let mut items: Vec<(&'static str, String, Rc<dyn Fn(&mut ChatView, &mut Window, &mut Context<ChatView>)>)> = Vec::new();
        if let Some(text) = self.line_shared.selected_text(&self.lines) {
            items.push(("note", "Copy selected text".into(), Rc::new(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone())))));
        }
        if can_reply {
            let l = line.clone();
            items.push(("message", "Reply".into(), Rc::new(move |this, window, cx| this.start_reply(&l, window, cx))));
        }
        if let Some(t) = msg.thread_id.clone() {
            items.push(("users", "View thread".into(), Rc::new(move |this, _, cx| {
                this.thread = Some(t.clone());
                cx.notify();
            })));
        }
        let text = msg.text.clone();
        items.push(("note", "Copy message".into(), Rc::new(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone())))));
        let with_user = format!("{}: {}", msg.display_name, msg.text);
        items.push(("user", "Copy with username".into(), Rc::new(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(with_user.clone())))));
        if !msg.id.is_empty() {
            let b = crate::userdata::Snippet {
                id: msg.id.clone(),
                channel: if msg.channel.is_empty() { self.channel.clone() } else { msg.channel.clone() },
                login: msg.login.clone(),
                display_name: msg.display_name.clone(),
                color: msg.color.clone(),
                text: msg.text.clone(),
                sent_at_ms: msg.timestamp_ms,
                saved_at: chrono::Utc::now().timestamp(),
            };
            items.push(("star", if saved { "Remove snippet" } else { "Save as snippet" }.into(), Rc::new(move |this, _, cx| {
                let b = b.clone();
                this.app_state.update(cx, |s, cx| s.toggle_snippet(b, cx));
            })));
        }
        let _ = window;
        Some(
            gpui::deferred(
                gpui::anchored().position(pos).snap_to_window_with_margin(px(8.)).child(
                    div()
                        .id("chat-menu")
                        .occlude()
                        .w(px(200.))
                        .flex()
                        .flex_col()
                        .py_1()
                        .rounded(theme::radius_sm())
                        .bg(theme::surface_2())
                        .border(px(theme::border_w()))
                        .border_color(theme::border())
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }))
                        .children(items.into_iter().enumerate().map(|(i, (icon_name, label, action))| {
                            let id = gpui::ElementId::from(("chat-menu-item", i));
                            let hovered = crate::hover::is(&id);
                            crate::hover::track(div().id(id.clone()), id)
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_3()
                                .py_1p5()
                                .text_sm()
                                .text_color(theme::text())
                                .cursor_pointer()
                                .rounded(theme::radius_sm())
                                .when(hovered, |d| d.bg(theme::accent()).text_color(theme::on_accent()))
                                .child(icon(icon_name).size_3p5().text_color(if hovered { theme::on_accent() } else { theme::text_muted() }))
                                .child(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.menu = None;
                                    action(this, window, cx);
                                    cx.notify();
                                }))
                        })),
                ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    fn render_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let root = self.thread.clone()?;
        let ixs: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.msg.id == root || l.msg.thread_id.as_deref() == Some(root.as_str()))
            .map(|(i, _)| i)
            .collect();
        let quoted = self
            .lines
            .iter()
            .find(|l| l.msg.thread_id.as_deref() == Some(root.as_str()))
            .and_then(|l| l.msg.reply_to.clone())
            .filter(|_| !self.lines.iter().any(|l| l.msg.id == root));
        let root_line = self.lines.iter().find(|l| l.msg.id == root).cloned();
        let can_reply = self.replay.is_none() && self.app_state.read(cx).my_login().is_some();
        let rows: Vec<AnyElement> = ixs.iter().map(|&ix| self.render_line(ix, window, cx)).collect();
        let count = rows.len();
        Some(
            div()
                .id("chat-thread")
                .absolute()
                .top(px(38.))
                .left_0()
                .right_0()
                .max_h(gpui::relative(0.55))
                .flex()
                .flex_col()
                .bg(theme::surface_2())
                .border_b(px(theme::border_w()))
                .border_color(theme::border())
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(32.))
                        .px_3()
                        .flex_none()
                        .border_b_1()
                        .border_color(theme::border())
                        .child(icon("users").size_3p5().text_color(theme::accent_ink()))
                        .child(widgets::label_text(format!("Thread // {count} message{}", if count == 1 { "" } else { "s" }), 10.).text_color(theme::text_muted()))
                        .child(div().flex_1())
                        .when_some(root_line.filter(|_| can_reply), |d, l| {
                            d.child(widgets::button("thread-reply", "Reply", widgets::ButtonStyle::Secondary, cx.listener(move |this, _, window, cx| {
                                this.start_reply(&l, window, cx);
                            }))
                            .py_0p5())
                        })
                        .child(icon_button("close-thread", "x", cx.listener(|this, _, _, cx| {
                            this.thread = None;
                            cx.notify();
                        }))),
                )
                .child(
                    div()
                        .id("chat-thread-lines")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .py_1()
                        .when_some(quoted, |d, (name, body)| {
                            d.child(div().px_3().py_1().text_xs().text_color(theme::text_dim()).child(format!("@{name}: {body}")))
                        })
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    fn render_hover(&self, window: &Window) -> Option<AnyElement> {
        let hover = self.line_shared.hover.borrow().clone().or_else(|| self.pin_shared.hover.borrow().clone())?;
        let content: AnyElement = match hover.kind {
            HoverKind::Emote(e) => {
                let mut subtitle = EmoteStore::provider_label(e.provider, e.scope);
                if let Some(o) = e.owner.as_ref().filter(|_| e.provider != Provider::Twitch) {
                    subtitle = format!("{subtitle} · by {o}");
                }
                let url = emote_url(&e, 96. * window.scale_factor());
                tooltip_card(Some(url), e.name.clone(), subtitle)
            }
            HoverKind::Badge(b) => tooltip_card(Some(b.url.clone()), b.title.clone(), b.provider.label().to_string()),
            HoverKind::Note(tag, note) => tooltip_card(None, tag.map(|t| t.label()).unwrap_or("Note").to_string(), note),
        };
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(hover.position)
                    .anchor(gpui::Anchor::BottomLeft)
                    .snap_to_window_with_margin(px(8.))
                    .child(div().mb_1().child(content)),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}

fn tooltip_card(image: Option<String>, title: String, subtitle: String) -> AnyElement {
    widgets::tooltip_card(image, title, subtitle, px(96.))
}

fn rebuild_clone(l: &ChatLine) -> ChatLine {
    ChatLine {
        msg: l.msg.clone(),
        fragments: l.fragments.clone(),
        badges: l.badges.clone(),
        name_color: l.name_color,
        mentions_me: l.mentions_me,
        highlight: l.highlight,
        first_chat: l.first_chat,
        time: l.time.clone(),
        timed_out: l.timed_out,
        system: l.system,
        gift: std::cell::RefCell::new(l.gift.borrow().clone()),
        layout: Default::default(),
    }
}

pub fn emote_element(emote: &EmoteRef, overlays: &[EmoteRef], id: usize, height: gpui::Pixels, animate: bool) -> AnyElement {
    let url = if animate || !emote.animated { emote.url.clone() } else { emote.url_static.clone() };
    let width = emote.aspect.map(|a| height * a);
    let base = crate::images::img(url.clone()).id(widgets::img_id("emote", &format!("{id}:{url}"))).h(height).flex_none();
    let base = match width {
        Some(w) => base.w(w),
        None => base,
    };
    let (large, name, subtitle) = (
        emote.clone(),
        emote.name.clone(),
        EmoteStore::provider_label(emote.provider, emote.scope),
    );
    let subtitle = match &emote.owner {
        Some(o) if emote.provider != Provider::Twitch => format!("{subtitle} · by {o}"),
        _ => subtitle,
    };
    if overlays.is_empty() {
        return base
            .tooltip(move |window, cx| ImageTooltip::view(emote_url(&large, 112. * window.scale_factor()), name.clone(), subtitle.clone(), px(112.), cx))
            .into_any_element();
    }
    div()
        .id(("emote-stack", id))
        .relative()
        .flex_none()
        .child(base)
        .children(overlays.iter().enumerate().map(|(i, o)| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child({
                    let u = if animate { o.url.clone() } else { o.url_static.clone() };
                    crate::images::img(u.clone()).id(widgets::img_id("overlay", &format!("{}:{u}", id * 16 + i))).h(height)
                })
        }))
        .tooltip(move |window, cx| ImageTooltip::view(emote_url(&large, 112. * window.scale_factor()), name.clone(), subtitle.clone(), px(112.), cx))
        .into_any_element()
}

pub fn emote_url(emote: &EmoteRef, height: f32) -> String {
    let sizes: &[(f32, &str)] = match emote.provider {
        Provider::Twitch => &[(28., "/1.0"), (56., "/2.0"), (112., "/3.0")],
        Provider::SevenTv => &[(32., "/1x."), (64., "/2x."), (96., "/3x."), (128., "/4x.")],
        Provider::Bttv => &[(28., "/1x."), (56., "/2x."), (112., "/3x.")],
        Provider::Ffz => return emote.url_large.clone(),
    };
    let large = sizes[sizes.len() - 1].1;
    let pick = sizes.iter().find(|(h, _)| *h >= height).map_or(large, |s| s.1);
    match emote.url_large.rfind(large) {
        Some(i) if pick != large => format!("{}{pick}{}", &emote.url_large[..i], &emote.url_large[i + large.len()..]),
        _ => emote.url_large.clone(),
    }
}

fn render_fragments(line: &ChatLine, id_base: usize, settings: &ChatSettings, cx: &mut Context<ChatView>) -> Vec<AnyElement> {
    let emote_h = px((28.0 * settings.emote_scale).round());
    line.fragments
        .iter()
        .enumerate()
        .map(|(i, f)| match f {
            Fragment::Word(w) => div().child(w.clone()).into_any_element(),
            Fragment::Emote { emote, overlays } => {
                emote_element(emote, overlays, id_base + i, emote_h, settings.animated_emotes)
            }
            Fragment::Mention(m) => {
                let login = m.trim_start_matches('@').trim_end_matches([',', '.', ':', '!', '?']).to_string();
                div()
                    .id(("mention", id_base + i))
                    .font_weight(FontWeight::BOLD)
                    .cursor_pointer()
                    .child(m.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_user_card(String::new(), login.to_lowercase(), login.clone(), window, cx);
                    }))
                    .into_any_element()
            }
            Fragment::Link(url) => {
                let target = if url.starts_with("http") { url.to_string() } else { format!("https://{url}") };
                div()
                    .id(("link", id_base + i))
                    .text_color(theme::link())
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(url.clone())
                    .on_click(move |_, _, cx| cx.open_url(&target))
                    .into_any_element()
            }
        })
        .collect()
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.app_state.read(cx);
        let settings = state.settings.chat.clone();
        let logged_in = state.is_logged_in();
        let at_bottom = self.at_bottom();
        self.line_style = Some(LineStyle {
            theme_id: theme::scheme_id(),
            font_family: settings.font_family.clone().into(),
            font_size: settings.font_size,
            line_height: (settings.font_size * 1.45).round(),
            emote_height: (28.0 * settings.emote_scale).round(),
            show_timestamps: settings.show_timestamps,
            animate: settings.animated_emotes,
            show_deleted: settings.show_deleted_messages,
            alt_background: settings.alternate_background,
            highlight_mentions: settings.highlight_mentions,
            mark_style: settings.mark_style,
        });
        let emote_h = px((28.0 * settings.emote_scale).round());

        let mut room_flags: Vec<(&'static str, String, String)> = Vec::new();
        if self.room_state.emote_only {
            room_flags.push(("smile", String::new(), "Emote-only chat".into()));
        }
        if self.room_state.subs_only {
            room_flags.push(("star", String::new(), "Subscriber-only chat".into()));
        }
        if self.room_state.slow > 0 {
            room_flags.push(("history", format!("{}s", self.room_state.slow), format!("Slow mode: one message every {}s", self.room_state.slow)));
        }
        if let Some(f) = self.room_state.followers_only {
            let label = if f == 0 { String::new() } else if f % 1440 == 0 { format!("{}d", f / 1440) } else if f % 60 == 0 { format!("{}h", f / 60) } else { format!("{f}m") };
            let desc = if f == 0 { "Followers-only chat".to_string() } else { format!("Followers-only: must follow for {label}") };
            room_flags.push(("heart", label, desc));
        }

        let messages = match &self.search {
            Some(s) if !s.hits.is_empty() => list(s.list.clone(), cx.processor(|this, i, window, cx| {
                let ix = this.search.as_ref().and_then(|s| s.hits.get(i).copied()).unwrap_or(usize::MAX);
                this.render_line(ix, window, cx)
            }))
            .size_full()
            .into_any_element(),
            Some(s) if !s.input.read(cx).text().trim().is_empty() => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme::text_dim())
                .child("No matching messages")
                .into_any_element(),
            _ => list(self.list.clone(), cx.processor(|this, ix, window, cx| this.render_line(ix, window, cx)))
                .size_full()
                .into_any_element(),
        };
        let search_bar = self.search.as_ref().map(|s| {
            let count = s.hits.len();
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .bg(theme::surface_2())
                .border_b_1()
                .border_color(theme::border())
                .child(icon("search").size_3p5().text_color(theme::accent_ink()))
                .child(text_field(&s.input, window, cx).flex_1().h(px(28.)).px_2())
                .child(div().font_family(theme::mono_font()).text_size(px(11.)).text_color(theme::text_muted()).child(format!("{count}")))
                .child(icon_button("close-search", "x", cx.listener(|this, _, window, cx| this.close_search(window, cx))))
        });

        let completion = self.completion.as_ref().map(|c| {
            div()
                .id("completion")
                .occlude()
                .absolute()
                .bottom_full()
                .left_0()
                .right_0()
                .mb_1()
                .max_h(px(220.))
                .overflow_y_scroll()
                .p_1()
                .rounded(theme::radius_md())
                .bg(theme::surface_2())
                .border_1()
                .border_color(theme::border())
                .shadow_lg()
                .flex()
                .flex_col()
                .children(c.items.iter().enumerate().map(|(i, item)| {
                    let selected = i == c.selected;
                    let row = div()
                        .id(("completion-item", i))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded(theme::radius_sm())
                        .cursor_pointer()
                        .text_sm()
                        .when(selected, |d| d.bg(theme::accent_soft()))
                        .hover(|s| s.bg(theme::hover()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(c) = this.completion.as_mut() {
                                c.selected = i;
                            }
                            this.accept_completion(cx);
                        }));
                    match item {
                        CompletionItem::Emote(e) => row
                            .child(div().w(px(36.)).flex().justify_center().child(crate::images::img(e.url.clone()).h(px(24.))))
                            .child(div().flex_1().text_color(theme::text()).child(e.name.clone()))
                            .child(div().text_xs().text_color(theme::text_dim()).child(e.provider.label())),
                        CompletionItem::User(u) => row
                            .child(div().w(px(36.)).flex().justify_center().child(icon("user")))
                            .child(div().flex_1().text_color(theme::text()).child(u.clone())),
                    }
                }))
        });

        let picker = self.picker.clone().map(|p| {
            div()
                .absolute()
                .bottom_full()
                .right_0()
                .left_0()
                .mb_1()
                .child(p)
        });

        let reply = self.reply_to.clone().map(|r| {
            let name = r.name;
            div()
                .flex()
                .items_center()
                .justify_between()
                .px_2()
                .text_xs()
                .text_color(theme::text_muted())
                .child(format!("Replying to @{name}"))
                .child(icon_button("cancel-reply", "x", cx.listener(|this, _, _, cx| {
                    this.reply_to = None;
                    cx.notify();
                })))
        });

        let input_focused = self.input.read(cx).is_focused(window);
        let compose = div()
            .relative()
            .flex()
            .flex_col()
            .gap_1p5()
            .p_2()
            .bg(theme::chat_surface())
            .border_t_1()
            .border_color(theme::border())
            .children(completion)
            .children(picker)
            .children(reply)
            .when(self.combined(), |d| {
                let this = cx.entity();
                let opts: Vec<(SharedString, SharedString)> = self.channels.iter().map(|c| (c.clone().into(), format!("#{c}").into())).collect();
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("Send to")
                        .child(
                            widgets::Select::new("chat-target", opts, self.channel.clone(), move |v, _, cx| {
                                this.update(cx, |c, cx| c.set_target(&v, cx))
                            })
                            .upwards()
                            .width(px(170.)),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_3()
                    .pr_1()
                    .rounded(theme::radius_sm())
                    .bg(theme::well())
                    .border(px(theme::border_w()))
                    .border_color(if input_focused { theme::accent() } else { theme::border() })
                    .text_size(px(settings.font_size))
                    .when(!settings.font_family.is_empty(), |d| d.font_family(settings.font_family.clone()))
                    .text_color(theme::text())
                    .child(div().flex_1().min_w_0().py_1p5().child(self.input.clone()))
                    .child(icon_button("emote-picker", "smile", cx.listener(|this, _, window, cx| this.toggle_picker(window, cx)))),
            )
            .when(!logged_in, |d| d.child(div().text_xs().text_color(theme::text_dim()).child("Read-only — sign in to chat")));

        let _ = emote_h;
        let connected = ChatHub::global(cx).read(cx).connected;
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(38.))
            .px_3()
            .flex_none()
            .bg(theme::chat_surface())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .id("chat-status")
                    .size(px(8.))
                    .rounded_full()
                    .bg(if connected { theme::success() } else { theme::danger() })
                    .shadow(vec![gpui::BoxShadow {
                        color: if connected { theme::success() } else { theme::danger() }.opacity(0.7),
                        offset: gpui::point(px(0.), px(0.)),
                        blur_radius: px(6.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .when(!connected && self.replay.is_none(), |d| {
                        d.cursor_pointer()
                            .tooltip(|_, cx| Tooltip::view("Not connected — click to reconnect now", cx))
                            .on_click(|_, _, cx| ChatHub::global(cx).read(cx).reconnect())
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .font_family(theme::mono_font())
                    .text_size(px(11.))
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
                    .px_1()
                    .h(px(20.))
                    .rounded(theme::radius_sm())
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::surface_2())
                    .child(icon(icon_name).size_3().text_color(theme::text()))
                    .when(!label.is_empty(), |d| {
                        d.child(div().font_family(theme::mono_font()).text_size(px(10.)).text_color(theme::text()).child(label))
                    })
                    .tooltip(move |_, cx| Tooltip::view(desc.clone(), cx))
            }))
            .when(self.replay.is_none() && self.live_pin().is_some_and(|p| self.pin_dismissed.as_deref() == Some(p.id.as_str())), |d| {
                d.child(
                    div()
                        .id("pin-reopen")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(22.))
                        .rounded(theme::radius_sm())
                        .border_1()
                        .border_color(theme::border())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::surface_2()).border_color(theme::accent()))
                        .child(icon("pin").size_3().text_color(theme::accent()))
                        .tooltip(|_, cx| Tooltip::view("Show the pinned message", cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pin_dismissed = None;
                            cx.notify();
                        })),
                )
            });
        let bare = theme::chat_chrome_hidden();
        div()
            .id("chat-view")
            .key_context("ChatView")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &input::Copy, _, cx| {
                let pinned = this.pin.as_ref().and_then(|p| this.pin_shared.selected_text(std::slice::from_ref(&p.line)));
                if let Some(text) = this.line_shared.selected_text(&this.lines).or(pinned) {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::chat_surface())
            .when(!bare, |d| d.child(header))
            .children(search_bar)
            .when(self.replay.is_none() && !bare, |d| d.children(self.render_pin(cx)))
            .child(
                div()
                    .id("chat-messages")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .text_size(px(settings.font_size))
                    .line_height(px((settings.font_size * 1.45).round()))
                    .when(!settings.font_family.is_empty(), |d| d.font_family(settings.font_family.clone()))
                    .child(messages)
                    .children(self.render_scrollbar(cx))
                    .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                        if this.bar_drag.is_some() {
                            if e.dragging() {
                                this.drag_scrollbar(e.position.y, cx);
                            } else {
                                this.bar_drag = None;
                                this.list.scrollbar_drag_ended();
                            }
                        }
                    }))
                    .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                        if this.bar_drag.take().is_some() {
                            this.list.scrollbar_drag_ended();
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !*hovered && this.line_shared.hover.borrow_mut().take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                        if this.pin_shared.has_selection() {
                            this.pin_shared.clear_selection();
                            cx.notify();
                        }
                    }))
                    .when(!at_bottom, |d| {
                        d.child(
                            div()
                                .absolute()
                                .bottom_2()
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .child(
                                    widgets::button("more-below", "More messages below", widgets::ButtonStyle::Primary, cx.listener(|this, _, _, cx| {
                                        let n = this.lines.len();
                                        this.list.scroll_to(gpui::ListOffset { item_ix: n, offset_in_item: px(0.) });
                                        cx.notify();
                                    }))
                                    .shadow_lg(),
                                ),
                        )
                    }),
            )
            .when(self.replay.is_none() && !bare, |d| d.child(compose))
            .when(self.replay.is_some() && !bare, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(40.))
                        .px_3()
                        .border_t(px(theme::border_w()))
                        .border_color(theme::border())
                        .child(widgets::label_text("Chat replay", 11.).text_color(theme::text_muted()))
                        .child(div().text_xs().text_color(theme::text_dim()).child("synced to the video")),
                )
            })
            .children(self.render_thread(window, cx))
            .when_some(self.user_card.as_ref().map(|c| self.render_user_card(c, window, cx)), |d, card| d.child(card))
            .children(self.render_menu(window, cx))
            .children(self.render_hover(window))
    }
}
