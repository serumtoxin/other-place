mod composer;
mod events;
mod header;
mod messages;
mod overlays;

#[allow(unused_imports)]
pub use messages::emote_element;
pub use messages::emote_url;

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, AppContext, AsyncApp, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ListAlignment, ListState, ParentElement, Render, Styled,
    Subscription, WeakEntity, Window, div, prelude::*, px,
};
use twitch::chat::{ChatEvent, RoomState};
use twitch::helix::User;

use super::history::HistoryCursor;
use super::hub::ChatHub;
use super::line_element::{LineShared, LineStyle};
use super::live::{LiveChanged, LiveTracker, login_key};
use super::message::{self, ChatLine};
use super::picker::EmotePicker;
use crate::emote_store::{EmoteRef, EmoteStore, EmoteStoreEvent};
use crate::runtime;
use crate::settings::ChatSettings;
use crate::state::{AppState, StateEvent};
use crate::theme;
use crate::widgets::input::{self, TextInput};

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
    log: overlays::CardLog,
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
    history: HistoryCursor,
    recalling: bool,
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
    disconnect_blink: Option<gpui::Task<()>>,
    disconnect_grace: Option<gpui::Task<()>>,
    disconnect_bright: bool,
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
        let live_tracker = LiveTracker::try_global(cx);
        if let Some(tracker) = &live_tracker {
            subs.push(cx.subscribe(tracker, |this: &mut ChatView, _, ev: &LiveChanged, cx| {
                if ev.logins.iter().any(|login| this.channels.iter().any(|channel| login_key(channel) == *login)) {
                    cx.notify();
                }
            }));
        }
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
            if let Some(tracker) = LiveTracker::try_global(cx) {
                let channels = this.channels.clone();
                tracker.update(cx, |tracker, _| tracker.unwatch(&channels));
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
            history: HistoryCursor::default(),
            recalling: false,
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
            disconnect_blink: None,
            disconnect_grace: None,
            disconnect_bright: true,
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
        if live && !hub.read(cx).connected {
            match hub.read(cx).connect_grace_left() {
                Some(left) => view.wait_out_connect_grace(left, cx),
                None => view.start_disconnect_blink(cx),
            }
        }
        if let Some(room) = room_id {
            view.set_room(room, cx);
        }
        if let Some(tracker) = live_tracker {
            tracker.update(cx, |tracker, cx| tracker.watch(&channels, cx));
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

    pub(super) fn combined(&self) -> bool {
        self.channels.len() > 1
    }

    pub(super) fn note_room(&mut self, channel: &str, room: String, cx: &mut Context<Self>) {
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

    pub(super) fn settings<'a>(&self, cx: &'a App) -> &'a ChatSettings {
        &self.app_state.read(cx).settings.chat
    }

    pub(super) fn set_room(&mut self, room: String, cx: &mut Context<Self>) {
        if self.room_id.as_deref() == Some(room.as_str()) {
            return;
        }
        self.room_id = Some(room.clone());
        self.store.update(cx, |s, cx| s.ensure_channel(&room, cx));
    }

    pub(super) fn note_chatter(&mut self, name: &str) {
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

        let header = self.render_header(cx);
        let search_bar = self.render_search_bar(window, cx);
        let messages = self.render_message_list(&settings, at_bottom, cx);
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
            .child(messages)
            .when(self.replay.is_none() && !bare, |d| d.child(self.render_composer(&settings, logged_in, window, cx)))
            .when(self.replay.is_some() && !bare, |d| d.child(self.render_replay_footer()))
            .children(self.render_thread(window, cx))
            .when_some(self.user_card.as_ref().map(|c| self.render_user_card(c, window, cx)), |d, card| d.child(card))
            .children(self.render_menu(window, cx))
            .children(self.render_hover(window))
    }
}
