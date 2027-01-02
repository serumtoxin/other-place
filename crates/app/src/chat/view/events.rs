use std::rc::Rc;

use gpui::{AsyncApp, Context, WeakEntity};
use twitch::chat::{ChatEvent, RoomState};

use super::{ChatView, PIN_POLL, Pin, Replay};
use crate::chat::message::{self, ChatLine};
use crate::runtime;

impl ChatView {
    pub(super) fn start_replay(
        &mut self,
        video_id: Option<String>,
        base: f64,
        player: std::sync::Arc<player::Player>,
        cx: &mut Context<Self>,
    ) {
        let tick = cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            if this.update(cx, |this, cx| this.tick_replay(cx)).is_err() {
                break;
            }
        });
        self.stop_disconnect_blink();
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

    pub(super) fn poll_pins(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn live_pin(&self) -> Option<&Pin> {
        self.pin.as_ref().filter(|p| !p.ends_at_ms.is_some_and(|end| end <= chrono::Utc::now().timestamp_millis()))
    }

    pub(super) fn load_recent(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn rebuild_lines(&mut self, cx: &mut Context<Self>) {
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
        if self.user_card.is_some() {
            let settings = self.settings(cx).clone();
            let me = self.app_state.read(cx).my_login().map(|s| s.to_string());
            let store = self.store.clone();
            if let Some(card) = self.user_card.as_mut() {
                store.update(cx, |store, _| card.log.rebuild(&settings, store, me.as_deref()));
            }
        }
        cx.notify();
    }

    pub(super) fn push_line(&mut self, line: ChatLine, cx: &mut Context<Self>) {
        let line = Rc::new(line);
        self.lines.push(line.clone());
        if let Some(card) = self.user_card.as_mut() {
            card.push_line(&line);
        }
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

    pub(super) fn on_chat_event(&mut self, ev: &ChatEvent, cx: &mut Context<Self>) {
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
                if self.replay.is_none() {
                    self.start_disconnect_blink(cx);
                }
                cx.notify();
            }
            ChatEvent::Connected => {
                self.stop_disconnect_blink();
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

    pub(super) fn set_target(&mut self, channel: &str, cx: &mut Context<Self>) {
        if !self.channels.iter().any(|c| c == channel) || self.channel == channel {
            return;
        }
        self.channel = channel.to_string();
        self.room_id = self.rooms.get(channel).cloned();
        self.room_state = RoomState::default();
        self.picker = None;
        self.history.reset();
        cx.notify();
    }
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
