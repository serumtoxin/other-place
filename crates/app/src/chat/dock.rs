use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, AnyView, App, AppContext, Context, Entity, Focusable, Global, InteractiveElement,
    IntoElement, ParentElement, Pixels, Point, Render, StatefulInteractiveElement,
    StyleRefinement, Styled, Subscription, Window, div, prelude::*, px,
};

use super::view::{ChatSource, ChatView, ChatViewEvent};
use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::search::SearchStatus;
use crate::settings::ChatTab;
use crate::state::AppState;
use crate::theme;
use crate::userdata::HistoryKind;
use crate::widgets::channel_search::{self, ChannelSearch};
use crate::widgets::input::{InputEvent, TextInput, text_field};
use crate::widgets::{self, icon, icon_button};

struct GlobalChatDock(Entity<ChatDock>);
impl Global for GlobalChatDock {}

struct Watching {
    key: String,
    channel: String,
    label: String,
    chat: Option<Entity<ChatView>>,
    in_tab: Option<u64>,
}

struct Editing {
    tab_id: u64,
    position: Point<Pixels>,
    channels: Entity<TextInput>,
    name: Entity<TextInput>,
    invalid: bool,
    _subs: Vec<Subscription>,
}

pub struct ChatDock {
    app_state: Entity<AppState>,
    selected: usize,
    following_playback: bool,
    jump: bool,
    pool: HashMap<u64, Entity<ChatView>>,
    watching: Option<Watching>,
    renaming: Option<(usize, Entity<TextInput>, Subscription)>,
    editing: Option<Editing>,
    adding: Option<(Entity<TextInput>, Subscription)>,
    add_search: ChannelSearch,
    menu: Option<(usize, Point<Pixels>)>,
    chat_subs: HashMap<gpui::EntityId, Subscription>,
    _subs: Vec<Subscription>,
}

pub fn init(window: &mut Window, cx: &mut App) -> Entity<ChatDock> {
    let dock = cx.new(|cx| ChatDock::new(window, cx));
    cx.set_global(GlobalChatDock(dock.clone()));
    dock
}

impl ChatDock {
    pub fn try_global(cx: &App) -> Option<Entity<ChatDock>> {
        cx.try_global::<GlobalChatDock>().map(|g| g.0.clone())
    }

    pub fn global(cx: &App) -> Entity<ChatDock> {
        cx.global::<GlobalChatDock>().0.clone()
    }

    pub fn stop(cx: &mut App) {
        if cx.has_global::<GlobalChatDock>() {
            cx.remove_global::<GlobalChatDock>();
        }
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let app_state = AppState::global(cx);
        let subs = vec![
            cx.observe_in(&app_state, window, |this: &mut ChatDock, _, window, cx| {
                this.sync_pool(window, cx);
                cx.notify();
            }),
            cx.observe_window_bounds(window, |_, _, cx| cx.notify()),
        ];
        let mut dock = Self {
            app_state,
            selected: 0,
            following_playback: false,
            jump: false,
            pool: HashMap::new(),
            watching: None,
            renaming: None,
            editing: None,
            adding: None,
            add_search: ChannelSearch::default(),
            menu: None,
            chat_subs: HashMap::new(),
            _subs: subs,
        };
        dock.sync_pool(window, cx);
        dock
    }

    fn tabs(&self, cx: &App) -> Vec<ChatTab> {
        self.app_state.read(cx).settings.chat.tabs.clone()
    }

    fn tab_count(&self, cx: &App) -> usize {
        self.tabs(cx).len() + 1
    }

    fn watch_chat(&mut self, chat: &Entity<ChatView>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(chat, |_, _, ev: &ChatViewEvent, cx| match ev {
            ChatViewEvent::OpenProfile(login) => nav::navigate(cx, NavRequest::Profile(login.clone())),
        });
        self.chat_subs.insert(chat.entity_id(), sub);
    }

    fn sync_pool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = self.tabs(cx);
        if tabs.iter().any(|t| t.id == 0) {
            self.update_tabs(cx, |tabs| {
                let mut next = tabs.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                for t in tabs.iter_mut().filter(|t| t.id == 0) {
                    t.id = next;
                    next += 1;
                }
            });
            return;
        }
        for tab in &tabs {
            if tab.channels.is_empty() || self.pool.contains_key(&tab.id) {
                continue;
            }
            let playing = self
                .watching
                .as_mut()
                .filter(|w| tab.channels.len() == 1 && w.key == format!("live:{}", tab.channels[0]) && w.chat.is_some())
                .and_then(|w| {
                    w.in_tab = Some(tab.id);
                    w.chat.take()
                });
            let chat = playing.unwrap_or_else(|| cx.new(|cx| ChatView::new_combined(tab.channels.clone(), window, cx)));
            self.watch_chat(&chat, cx);
            self.pool.insert(tab.id, chat);
        }
        let ids: Vec<u64> = tabs.iter().map(|t| t.id).collect();
        self.pool.retain(|k, _| ids.contains(k));
        if let Some(w) = self.watching.as_mut().filter(|w| w.in_tab.is_some_and(|id| !ids.contains(&id))) {
            w.in_tab = None;
            let channel = w.channel.clone();
            let chat = cx.new(|cx| ChatView::new_combined(vec![channel], window, cx));
            w.chat = Some(chat.clone());
            self.watch_chat(&chat, cx);
        }
        let live: Vec<gpui::EntityId> = self
            .pool
            .values()
            .map(|c| c.entity_id())
            .chain(self.watching.as_ref().and_then(|w| w.chat.as_ref()).map(|c| c.entity_id()))
            .collect();
        self.chat_subs.retain(|id, _| live.contains(id));
        self.selected = self.selected.min(tabs.len());
    }

    pub fn set_watching(&mut self, info: Option<&WatchInfo>, player: Option<Arc<player::Player>>, window: &mut Window, cx: &mut Context<Self>) {
        let jump = std::mem::take(&mut self.jump);
        let Some(info) = info.filter(|i| !i.channel_login.is_empty()) else {
            if self.watching.take().is_some() {
                cx.notify();
            }
            return;
        };
        let channel = info.channel_login.to_lowercase();
        let (key, source) = match info.kind {
            HistoryKind::Stream => (format!("live:{channel}"), ChatSource::Live),
            HistoryKind::Vod => (format!("vod:{}", info.id), ChatSource::Vod(info.id.clone())),
            HistoryKind::Clip => (format!("clip:{}", info.id), ChatSource::Clip(info.id.clone())),
        };
        let label = if info.channel_name.is_empty() { channel.clone() } else { info.channel_name.clone() };
        if let Some(w) = self.watching.as_mut().filter(|w| w.key == key) {
            w.label = label;
            let in_tab = w.in_tab;
            if jump {
                self.selected = in_tab.and_then(|id| self.tabs(cx).iter().position(|t| t.id == id)).map_or(0, |i| i + 1);
                self.following_playback = self.selected != 0;
            }
            cx.notify();
            return;
        }
        let reuse = self.app_state.read(cx).settings.chat.reuse_open_chats;
        let open_tab = (source == ChatSource::Live && reuse)
            .then(|| self.tabs(cx).iter().position(|t| t.channels == [channel.clone()]))
            .flatten();
        let follow = jump || self.selected == 0 || self.following_playback || self.watching.is_none();
        if let Some(i) = open_tab {
            let id = self.tabs(cx)[i].id;
            self.watching = Some(Watching { key, channel, label, chat: None, in_tab: Some(id) });
            if follow {
                self.selected = i + 1;
                self.following_playback = true;
            }
            cx.notify();
            return;
        }
        if follow {
            self.selected = 0;
            self.following_playback = false;
        }
        let room = info.channel_id.clone();
        let chat = match (source, player) {
            (ChatSource::Live, _) => cx.new(|cx| ChatView::new_combined(vec![channel.clone()], window, cx)),
            (source, Some(player)) => cx.new(|cx| ChatView::new(&channel, room, source, player, window, cx)),
            _ => return,
        };
        self.watch_chat(&chat, cx);
        self.watching = Some(Watching { key, channel, label, chat: Some(chat), in_tab: None });
        cx.notify();
    }

    pub fn set_watching_combined(&mut self, channels: &[String], label: String, window: &mut Window, cx: &mut Context<Self>) {
        let jump = std::mem::take(&mut self.jump);
        let Some(first) = channels.first() else { return };
        let key = format!("multi:{}", channels.join(","));
        let follow = jump || self.selected == 0 || self.following_playback || self.watching.is_none();
        if follow {
            self.selected = 0;
            self.following_playback = false;
        }
        if let Some(w) = self.watching.as_mut().filter(|w| w.key == key) {
            w.label = label;
            cx.notify();
            return;
        }
        let chat = cx.new(|cx| ChatView::new_combined(channels.to_vec(), window, cx));
        self.watch_chat(&chat, cx);
        self.watching = Some(Watching { key, channel: first.clone(), label, chat: Some(chat), in_tab: None });
        cx.notify();
    }

    pub fn jump_to_playing(&mut self) {
        self.jump = true;
    }

    pub fn player_stopped(&mut self, cx: &mut Context<Self>) {
        if self.watching.take().is_some() {
            cx.notify();
        }
    }

    #[allow(dead_code)]
    pub fn has_chat(&self, channel: &str) -> bool {
        self.watching.as_ref().is_some_and(|w| w.channel == channel)
    }

    pub fn watching_channel(&self) -> Option<String> {
        self.watching.as_ref().filter(|w| w.key.starts_with("live:")).map(|w| w.channel.clone())
    }

    pub fn set_watching_name(&mut self, channel: &str, name: &str, cx: &mut Context<Self>) {
        if let Some(w) = self.watching.as_mut().filter(|w| w.channel.eq_ignore_ascii_case(channel)) {
            w.label = name.to_string();
            cx.notify();
        }
    }

    pub fn refresh_chats(&mut self, cx: &mut Context<Self>) {
        for chat in self.pool.values().chain(self.watching.as_ref().and_then(|w| w.chat.as_ref())) {
            chat.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    pub fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = self.current_chat(cx) {
            chat.update(cx, |c, cx| c.open_search(window, cx));
        }
    }

    pub fn cycle(&mut self, forward: bool, cx: &mut Context<Self>) {
        let n = self.tab_count(cx);
        self.selected = if forward { (self.selected + 1) % n } else { (self.selected + n - 1) % n };
        self.following_playback = false;
        cx.notify();
    }

    pub fn current_chat(&self, cx: &App) -> Option<Entity<ChatView>> {
        if self.selected == 0 {
            return self.watching.as_ref().and_then(|w| w.chat.clone());
        }
        let tab = self.tabs(cx).get(self.selected - 1)?.clone();
        self.pool.get(&tab.id).cloned()
    }

    fn update_tabs(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Vec<ChatTab>)) {
        self.app_state.update(cx, |s, cx| s.update_settings(cx, |st| f(&mut st.chat.tabs)));
    }

    fn add_tab(&mut self, spec: &str, cx: &mut Context<Self>) {
        let channels = normalize_channels(spec);
        if channels.is_empty() {
            return;
        }
        let id = self.tabs(cx).iter().map(|t| t.id).max().unwrap_or(0) + 1;
        self.update_tabs(cx, |tabs| tabs.push(ChatTab { id, channels, name: None }));
        self.selected = self.tab_count(cx) - 1;
        self.following_playback = false;
        cx.notify();
    }

    pub fn open_channel_tab(&mut self, channel: &str, cx: &mut Context<Self>) {
        let channels = normalize_channels(channel);
        if channels.is_empty() {
            return;
        }
        if let Some(i) = self.tabs(cx).iter().position(|t| t.channels == channels) {
            self.selected = i + 1;
            self.following_playback = false;
            cx.notify();
            return;
        }
        self.add_tab(channel, cx);
    }

    fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix == 0 {
            return;
        }
        self.update_tabs(cx, |tabs| {
            if ix - 1 < tabs.len() {
                tabs.remove(ix - 1);
            }
        });
        if self.selected >= ix {
            self.selected = self.selected.saturating_sub(1);
        }
        cx.notify();
    }

    fn start_edit(&mut self, ix: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = ix.checked_sub(1).and_then(|i| self.tabs(cx).get(i).cloned()) else { return };
        self.adding = None;
        self.add_search.clear();
        self.renaming = None;
        self.menu = None;
        let channels = cx.new(|cx| {
            let mut i = TextInput::new("Channel, or several: a, b, c", cx);
            i.max_len = Some(200);
            i.set_text(tab.channels.join(", "), cx);
            i
        });
        let name = cx.new(|cx| {
            let mut i = TextInput::new("Tab name (optional)", cx);
            i.max_len = Some(32);
            i.set_text(tab.name.clone().unwrap_or_default(), cx);
            i
        });
        let mut subs = Vec::new();
        for input in [&channels, &name] {
            subs.push(cx.subscribe_in(input, window, move |this: &mut ChatDock, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Submit => this.save_edit(tab.id, window, cx),
                InputEvent::Changed => {
                    if let Some(editing) = this.editing.as_mut().filter(|e| e.invalid) {
                        editing.invalid = false;
                        cx.notify();
                    }
                }
                InputEvent::Escape => {
                    this.editing = None;
                    cx.notify();
                }
                _ => {}
            }));
        }
        let fh = channels.focus_handle(cx);
        window.focus(&fh, cx);
        self.editing = Some(Editing { tab_id: tab.id, position, channels, name, invalid: false, _subs: subs });
        cx.notify();
    }

    fn save_edit(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.as_ref() else { return };
        let spec = editing.channels.read(cx).text().to_string();
        let name = editing.name.read(cx).text().trim().to_string();
        let name = (!name.is_empty()).then_some(name);
        let channels = normalize_channels(&spec);
        if channels.is_empty() {
            if let Some(editing) = self.editing.as_mut() {
                editing.invalid = true;
            }
            cx.notify();
            return;
        }
        self.editing = None;
        self.apply_tab_edit(tab_id, channels, name, window, cx);
    }

    fn apply_tab_edit(&mut self, tab_id: u64, channels: Vec<String>, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old) = self.tabs(cx).into_iter().find(|t| t.id == tab_id) else { return };
        let channels_changed = old.channels != channels;
        self.update_tabs(cx, |tabs| {
            if let Some(t) = tabs.iter_mut().find(|t| t.id == tab_id) {
                t.channels = channels.clone();
                t.name = name;
            }
        });
        self.selected = self.tabs(cx).iter().position(|t| t.id == tab_id).map_or(self.selected, |i| i + 1);
        if channels_changed {
            self.rebuild_tab(tab_id, channels, window, cx);
        }
        cx.notify();
    }

    fn rebuild_tab(&mut self, tab_id: u64, channels: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.watching.as_ref().filter(|w| w.key.starts_with("live:")).map(|w| w.channel.clone());
        let matches_live = live.as_ref().is_some_and(|c| channels.len() == 1 && channels[0] == *c);
        let was_in_tab = self.watching.as_ref().is_some_and(|w| w.in_tab == Some(tab_id));

        // The watched live stream no longer has this tab's chat. Give it its own view again.
        let detached = was_in_tab && !matches_live;
        if detached {
            let old_watch = self.watching.as_mut().and_then(|w| {
                w.in_tab = None;
                w.chat.take()
            });
            if let Some(chat) = old_watch {
                self.chat_subs.remove(&chat.entity_id());
            }
            if let Some(channel) = self.watching.as_ref().map(|w| w.channel.clone()) {
                let chat = cx.new(|cx| ChatView::new_combined(vec![channel], window, cx));
                self.watch_chat(&chat, cx);
                if let Some(w) = self.watching.as_mut() {
                    w.chat = Some(chat);
                }
            }
        }

        // If the edited tab now holds the watched live channel, reuse the view that was playing
        // in the Now Playing tab instead of joining the room twice.
        let reused = if matches_live { self.watching.as_mut().and_then(|w| w.chat.take()) } else { None };
        let chat = match reused {
            Some(chat) => chat,
            None => {
                let chat = cx.new(|cx| ChatView::new_combined(channels, window, cx));
                self.watch_chat(&chat, cx);
                chat
            }
        };
        if matches_live && let Some(w) = self.watching.as_mut() {
            w.in_tab = Some(tab_id);
        }
        if let Some(old) = self.pool.insert(tab_id, chat) {
            self.chat_subs.remove(&old.entity_id());
        }
    }

    fn start_rename(&mut self, ix: usize, current: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut i = TextInput::new("Tab name", cx);
            i.max_len = Some(32);
            i.set_text(current, cx);
            i
        });
        let sub = cx.subscribe_in(&input, window, move |this: &mut ChatDock, input, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Submit | InputEvent::Blurred | InputEvent::Escape) {
                if *ev != InputEvent::Escape {
                    let name = input.read(cx).text().trim().to_string();
                    let name = (!name.is_empty()).then_some(name);
                    this.update_tabs(cx, |tabs| {
                        if let Some(t) = ix.checked_sub(1).and_then(|i| tabs.get_mut(i)) {
                            t.name = name;
                        }
                    });
                }
                this.renaming = None;
                cx.notify();
            }
        });
        let fh = input.focus_handle(cx);
        window.focus(&fh, cx);
        self.renaming = Some((ix, input, sub));
        cx.notify();
    }

    fn toggle_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.adding.take().is_some() || crate::clicks::just_dismissed("dock-add") {
            self.add_search.clear();
            cx.notify();
            return;
        }
        self.editing = None;
        self.renaming = None;
        self.menu = None;
        let input = cx.new(|cx| TextInput::new("Channel, or several: a, b, c", cx));
        self.add_search.clear();
        let sub = cx.subscribe_in(&input, window, |this: &mut ChatDock, input, ev: &InputEvent, _, cx| match ev {
            InputEvent::Changed => {
                let text = input.read(cx).text().to_string();
                let token = channel_search::last_token(&text).1.to_string();
                this.add_search.query(&token, cx, |this, outcome| this.add_search.finish(outcome));
                cx.notify();
            }
            InputEvent::Down => {
                if this.add_search.next() {
                    cx.notify();
                }
            }
            InputEvent::Up => {
                if this.add_search.prev() {
                    cx.notify();
                }
            }
            InputEvent::Submit => {
                let text = input.read(cx).text().to_string();
                let token = channel_search::last_token(&text).1.to_string();
                let spec = match this.add_search.pick(&token) {
                    Some(login) => channel_search::complete_last_token(&text, &login),
                    None => text,
                };
                this.adding = None;
                this.add_search.clear();
                this.add_tab(&spec, cx);
            }
            InputEvent::Escape => {
                this.adding = None;
                this.add_search.clear();
                cx.notify();
            }
            _ => {}
        });
        let fh = input.focus_handle(cx);
        window.focus(&fh, cx);
        self.adding = Some((input, sub));
        cx.notify();
    }

    fn render_tab_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.app_state.read(cx).settings.chat.clone();
        let mut labels: Vec<(String, bool)> = vec![("Now Playing".into(), true)];
        labels.extend(settings.tabs.iter().map(|t| (t.label(), false)));
        let renaming = self.renaming.as_ref().map(|(i, input, _)| (*i, input.clone()));
        let selected = self.selected;
        let playing: gpui::SharedString = match &self.watching {
            Some(w) => format!("Now playing: {}", w.label).into(),
            None => "Chat of whatever you're watching".into(),
        };

        let tabs: Vec<AnyElement> = labels
            .into_iter()
            .enumerate()
            .map(|(i, (label, pinned))| {
                let active = i == selected;
                if let Some((_, input)) = renaming.as_ref().filter(|(r, _)| *r == i) {
                    return div().w(px(120.)).child(text_field(input, window, cx).h(px(24.)).px_2()).into_any_element();
                }
                div()
                    .id(("chat-tab", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .h(px(26.))
                    .px_2p5()
                    .rounded_full()
                    .bg(if active { theme::accent_soft() } else { gpui::transparent_black() })
                    .text_color(if active { theme::text() } else { theme::text_muted() })
                    .cursor_pointer()
                    .when(active, |d| d.font_weight(gpui::FontWeight::BOLD))
                    .when(!active, |d| d.hover(|s| s.bg(theme::hover()).text_color(theme::text())))
                    .when(pinned, |d| {
                        let tip = playing.clone();
                        let name: gpui::SharedString = label.clone().into();
                        d.child(icon("play").size_3().text_color(theme::accent()))
                            .tooltip(move |_, cx| widgets::Tooltip::with_subtitle(tip.clone(), name.clone(), cx))
                    })
                    .child(
                        widgets::mono(11.).max_w(px(140.)).child(if pinned {
                            widgets::fit_name_quiet(label.to_lowercase()).into_any_element()
                        } else {
                            widgets::fit_name("chat-tab-name", label.to_lowercase()).into_any_element()
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = i;
                        this.following_playback = false;
                        cx.notify();
                    }))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                        this.menu = Some((i, e.position));
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();

        // A client-decorated window draws its own resize grips over the outer
        // pixels of the window. The tab bar can sit right in the window's
        // top-right corner (in theater there is no top bar above it), where the
        // corner grip would swallow the top-right of the + button: keep the
        // whole bar's content inside the grips. None of this exists on macOS,
        // Windows or a server-decorated window, so the padding stays 4px there.
        let grip = crate::topbar::grip_room(window);
        let vp = window.viewport_size();
        let vertical = self.app_state.read(cx).settings.layout.is_vertical(f32::from(vp.width), f32::from(vp.height));
        let overlay = theme::is_chat_overlay();

        div()
            .id("chat-tab-bar")
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .p_1()
            .when(grip > 0., |d| d.pr(px(grip)))
            .bg(theme::chat_surface())
            .child(div().id("chat-tabs-scroll").flex().flex_1().min_w_0().gap_1().overflow_x_scroll().children(tabs))
            .when(!overlay, |d| {
                d.child(
                    icon_button(
                        "toggle-chat-layout",
                        if vertical { "layout" } else { "layout-bottom" },
                        |_, _, cx| nav::navigate(cx, NavRequest::ToggleVertical),
                    )
                    .tooltip(move |_, cx| {
                        widgets::Tooltip::view(
                            if vertical { "Move chat to the side (V)" } else { "Move chat below — vertical layout (V)" },
                            cx,
                        )
                    }),
                )
            })
            .child(
                icon_button("add-chat-tab", "plus", cx.listener(|this, _, window, cx| this.toggle_add(window, cx)))
                    .tooltip(|_, cx| widgets::Tooltip::view("New chat tab", cx)),
            )
            .into_any_element()
    }

    fn render_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (ix, pos) = self.menu?;
        if ix == 0 {
            return None;
        }
        let label = self.tabs(cx).get(ix - 1).map(|t| t.label()).unwrap_or_default();
        Some(
            widgets::Popover::new(
                "chat-tab-menu",
                div()
                    .flex()
                    .flex_col()
                    .py_1()
                    .child(widgets::menu_item(
                        "tab-edit",
                        "settings",
                        "Edit tab…",
                        cx.listener(move |this, _, window, cx| {
                            this.start_edit(ix, pos, window, cx);
                        }),
                    ))
                    .child(widgets::menu_item(
                        "tab-rename",
                        "note",
                        "Rename",
                        cx.listener(move |this, _, window, cx| {
                            this.menu = None;
                            this.start_rename(ix, label.clone(), window, cx);
                        }),
                    ))
                    .when(ix > 0, |d| {
                        d.child(widgets::menu_item(
                            "tab-close",
                            "x",
                            "Close tab",
                            cx.listener(move |this, _, _, cx| {
                                this.menu = None;
                                this.close_tab(ix, cx);
                            }),
                        ))
                    }),
            )
            .position(pos)
            .priority(theme::z::MENU)
            .width(px(180.))
            .no_padding()
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    fn render_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (position, tab_id, channels, name, invalid) = {
            let editing = self.editing.as_ref()?;
            (editing.position, editing.tab_id, editing.channels.clone(), editing.name.clone(), editing.invalid)
        };
        let label = self.tabs(cx).iter().find(|t| t.id == tab_id).map(|t| t.label()).unwrap_or_default();
        let field_label = |text: &'static str| {
            widgets::mono(10.).text_color(theme::text_muted()).child(text)
        };
        Some(
            widgets::Popover::new(
                "chat-tab-edit",
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(widgets::section_title("Edit chat tab"))
                    .child(div().text_xs().text_color(theme::text_dim()).child(format!("Editing {label}")))
                    .child(field_label("CHANNELS"))
                    .child(text_field(&channels, window, cx).h(px(theme::spacing::CONTROL_H)).px_3())
                    .child(
                        div()
                            .text_xs()
                            .text_color(if invalid { theme::live() } else { theme::text_dim() })
                            .child(if invalid {
                                "Enter at least one channel."
                            } else {
                                "Separate channels with commas, spaces, or +. One channel opens its chat; several combine them into one list."
                            }),
                    )
                    .child(field_label("TAB NAME (OPTIONAL)"))
                    .child(text_field(&name, window, cx).h(px(theme::spacing::CONTROL_H)).px_3())
                    .child(div().text_xs().text_color(theme::text_dim()).child("Leave the name empty to use the channel names."))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(widgets::button("chat-tab-edit-cancel", "Cancel", widgets::ButtonStyle::Secondary, cx.listener(|this, _, _, cx| {
                                this.editing = None;
                                cx.notify();
                            })))
                            .child(widgets::button("chat-tab-edit-save", "Save", widgets::ButtonStyle::Primary, cx.listener(move |this, _, window, cx| {
                                this.save_edit(tab_id, window, cx);
                            }))),
                    ),
            )
            .position(position)
            .priority(theme::z::MENU)
            .width(px(320.))
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.editing = None;
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    fn render_add(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (input, _) = self.adding.as_ref()?;
        let input = input.clone();
        let text = input.read(cx).text().to_string();
        let token = channel_search::last_token(&text).1.to_string();
        let searching = !token.is_empty();
        let results = if searching { self.add_search.results().to_vec() } else { Vec::new() };
        let selected = self.add_search.selected();
        let status = self.add_search.status();
        let notice = if searching { self.add_search.notice("Press Enter to use what you typed.") } else { None };
        let retry_input = input.clone();
        let retry = cx.listener(move |this, _, _, cx| {
            let text = retry_input.read(cx).text().to_string();
            let token = channel_search::last_token(&text).1.to_string();
            this.add_search.query(&token, cx, |this, outcome| this.add_search.finish(outcome));
            cx.notify();
        });
        let pick = cx.listener(move |this, i: &usize, window, cx| {
            let Some(login) = this.add_search.login_at(*i) else { return };
            let Some((input, _)) = this.adding.as_ref() else { return };
            let input = input.clone();
            let text = input.read(cx).text().to_string();
            let (prefix, _) = channel_search::last_token(&text);
            let spec = channel_search::complete_last_token(&text, &login);
            if prefix.trim().is_empty() {
                this.adding = None;
                this.add_search.clear();
                this.add_tab(&spec, cx);
            } else {
                this.add_search.clear();
                input.update(cx, |input, cx| input.set_text(format!("{spec}, "), cx));
                let fh = input.focus_handle(cx);
                window.focus(&fh, cx);
            }
            cx.notify();
        });
        Some(
            widgets::popover_surface("chat-add-tab")
                .absolute()
                .top(px(36.))
                .right_1()
                .w(px(320.))
                .max_w(gpui::relative(0.96))
                .gap_2()
                .p(px(theme::spacing::POPOVER_PAD))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    crate::clicks::dismissed("dock-add");
                    this.adding = None;
                    this.add_search.clear();
                    cx.notify();
                }))
                .child(widgets::section_title("New chat tab"))
                .child(text_field(&input, window, cx).h(px(theme::spacing::CONTROL_H)).px_3())
                .when_some(notice, |d, text| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_2()
                            .child(div().text_xs().text_color(theme::text_dim()).child(text))
                            .when(status == SearchStatus::Failed, |d| {
                                d.child(widgets::button("chat-add-search-retry", "try again", widgets::ButtonStyle::Secondary, retry))
                            }),
                    )
                })
                .children(channel_search::result_rows(&results, selected, "chat-add-result", pick))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_dim())
                        .child("One channel opens its chat. Several (a, b, c) open a combined chat: all messages in one list, each marked with its channel."),
                )
                .into_any_element(),
        )
    }
}

impl Render for ChatDock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chat = self.current_chat(cx);
        let compact_empty = f32::from(window.viewport_size().width) < crate::root::chat_below_width();
        let in_tab = (self.selected == 0)
            .then(|| self.watching.as_ref().and_then(|w| w.in_tab.map(|id| (id, w.label.clone()))))
            .flatten()
            .and_then(|(id, label)| self.tabs(cx).iter().position(|t| t.id == id).map(|i| (i, label)));
        let body = match chat {
            Some(chat) => AnyView::from(chat).cached(StyleRefinement::default().size_full()).into_any_element(),
            None if in_tab.is_some() => {
                let (i, label) = in_tab.unwrap();
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .p_6()
                    .child(div().w_full().text_sm().text_center().text_color(theme::text_muted()).child(format!("{label}'s chat is already open in its own tab.")))
                    .child(widgets::button("go-to-tab", "Go to tab", widgets::ButtonStyle::Secondary, cx.listener(move |this, _, _, cx| {
                        this.selected = i + 1;
                        cx.notify();
                    })))
                    .into_any_element()
            }
            None => {
                let quiet = if compact_empty {
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .child(widgets::ink::off_air(76.))
                        .child(widgets::display_text("The room is quiet.", 18.).text_center().text_color(theme::text_muted()))
                        .child(
                            widgets::mono(11.)
                                .max_w(px(300.))
                                .line_height(px(16.))
                                .text_center()
                                .text_color(theme::text_dim())
                                .child("This tab shows the chat of whatever you watch; use + to drop into any channel's chat."),
                        )
                        .into_any_element()
                } else {
                    let text = "The room is quiet. This tab shows the chat of whatever you watch; use + to drop into any channel's chat.";
                    widgets::empty_state_with(widgets::ink::off_air(110.), text).w_full().into_any_element()
                };
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(compact_empty, |d| d.p_3())
                    .when(!compact_empty, |d| d.p_6())
                    .child(
                        if self.selected == 0 {
                            quiet
                        } else {
                            widgets::empty_state("Loading…").w_full().into_any_element()
                        }
                    )
                    .into_any_element()
            }
        };
        let bare = theme::chat_chrome_hidden();
        let tab_bar = (!bare).then(|| self.render_tab_bar(window, cx));
        let add = if bare { None } else { self.render_add(window, cx) };
        let edit = if bare { None } else { self.render_edit(window, cx) };
        let menu = if bare { None } else { self.render_menu(cx) };
        div()
            .id("chat-dock")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .children(tab_bar)
            .child(div().flex_1().min_h_0().child(body))
            .children(add)
            .children(edit)
            .children(menu)
    }
}

impl Focusable for ChatDock {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        match self.current_chat(cx) {
            Some(c) => c.focus_handle(cx),
            None => cx.focus_handle(),
        }
    }
}

fn normalize_channels(spec: &str) -> Vec<String> {
    spec.split([',', ' ', '+'])
        .map(|c| c.trim().trim_start_matches('#').to_lowercase())
        .filter(|c| !c.is_empty())
        .fold(Vec::new(), |mut v, c| {
            if !v.contains(&c) {
                v.push(c);
            }
            v
        })
}

#[cfg(test)]
mod tests {
    use super::normalize_channels;

    #[test]
    fn normalizes_channel_specs() {
        assert_eq!(normalize_channels(" #Foo, bar + FOO  baz "), ["foo", "bar", "baz"]);
        assert_eq!(normalize_channels("solo"), ["solo"]);
        assert_eq!(normalize_channels(" , + # "), Vec::<String>::new());
    }
}
