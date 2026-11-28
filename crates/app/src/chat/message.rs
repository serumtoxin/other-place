use gpui::{Hsla, SharedString};
use twitch::badges::Badge;
use twitch::irc::{ChatMessage, MessageKind};

use crate::emote_store::{EmoteRef, EmoteStore};
use crate::settings::ChatSettings;
use crate::theme;

#[derive(Clone)]
pub enum Fragment {
    Word(SharedString),
    Emote { emote: EmoteRef, overlays: Vec<EmoteRef> },
    Mention(SharedString),
    Link(SharedString),
}

#[derive(Clone, Debug, Default)]
pub struct GiftGroup {
    pub recipients: Vec<String>,
    pub expanded: bool,
}

pub struct ChatLine {
    pub msg: ChatMessage,
    pub fragments: Vec<Fragment>,
    pub badges: Vec<std::sync::Arc<Badge>>,
    pub name_color: Hsla,
    pub mentions_me: bool,
    pub time: SharedString,
    pub timed_out: bool,
    pub system: bool,
    pub highlight: Option<Hsla>,
    pub first_chat: bool,
    pub gift: std::cell::RefCell<Option<GiftGroup>>,
    pub layout: std::cell::RefCell<Option<std::rc::Rc<super::line_element::LineLayout>>>,
}

pub fn format_time(ts_ms: i64, h24: bool) -> SharedString {
    use chrono::TimeZone;
    let Some(dt) = chrono::Local.timestamp_millis_opt(ts_ms).single() else { return "".into() };
    if h24 { dt.format("%H:%M").to_string().into() } else { dt.format("%-I:%M").to_string().into() }
}

fn is_link(word: &str) -> bool {
    let w = word.trim_end_matches(['.', ',', ')', '!', '?']);
    if w.starts_with("http://") || w.starts_with("https://") {
        return true;
    }
    let host = w.split('/').next().unwrap_or("");
    let tlds = [".com", ".tv", ".net", ".org", ".gg", ".io", ".be", ".co", ".app", ".dev", ".xyz"];
    host.contains('.') && !host.starts_with('.') && tlds.iter().any(|t| host.ends_with(t))
}

pub fn tokenize(
    msg: &ChatMessage,
    store: &mut EmoteStore,
    settings: &ChatSettings,
    my_login: Option<&str>,
    own: bool,
) -> (Vec<Fragment>, bool) {
    let room = msg.room_id.as_deref();
    let mut out: Vec<Fragment> = Vec::new();
    let mut mentions_me = false;
    let mut emote_iter = msg.emotes.iter().peekable();

    for (start, word) in split_words(&msg.text) {
        let end = start + word.chars().count().saturating_sub(1);

        while emote_iter.peek().is_some_and(|e| e.start < start) {
            emote_iter.next();
        }
        let mut emote: Option<EmoteRef> = None;
        if let Some(e) = emote_iter.peek() {
            if e.start == start && e.end == end {
                emote = Some(store.twitch_emote(&e.id, word));
                emote_iter.next();
            }
        }
        if emote.is_none() {
            emote = store.find(room, word, settings);
        }
        if emote.is_none() && own {
            emote = store.find_user_twitch(word);
        }

        if let Some(emote) = emote {
            if emote.zero_width {
                if let Some(Fragment::Emote { overlays, .. }) = out.last_mut() {
                    overlays.push(emote);
                    continue;
                }
            }
            out.push(Fragment::Emote { emote, overlays: Vec::new() });
        } else if let Some(name) = word.strip_prefix('@') {
            let name = name.trim_end_matches([',', '.', ':', '!', '?']);
            if my_login.is_some_and(|me| me.eq_ignore_ascii_case(name)) {
                mentions_me = true;
            }
            out.push(Fragment::Mention(word.to_string().into()));
        } else if is_link(word) {
            out.push(Fragment::Link(word.to_string().into()));
        } else {
            if let Some(me) = my_login {
                let w = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
                if w.eq_ignore_ascii_case(me) {
                    mentions_me = true;
                }
            }
            out.push(Fragment::Word(word.to_string().into()));
        }
    }
    (out, mentions_me)
}

fn split_words(s: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start: Option<(usize, usize)> = None;
    for (char_idx, (byte_idx, c)) in s.char_indices().enumerate() {
        if c.is_whitespace() {
            if let Some((b, ci)) = start.take() {
                out.push((ci, &s[b..byte_idx]));
            }
        } else if start.is_none() {
            start = Some((byte_idx, char_idx));
        }
    }
    if let Some((b, ci)) = start {
        out.push((ci, &s[b..]));
    }
    out
}

pub fn origin_room(msg: &ChatMessage, show_origin: bool) -> Option<String> {
    msg.source_room_id
        .clone()
        .filter(|s| Some(s) != msg.room_id.as_ref())
        .or_else(|| msg.room_id.clone().filter(|_| show_origin))
}

pub fn build_line(
    msg: ChatMessage,
    store: &mut EmoteStore,
    settings: &ChatSettings,
    my_login: Option<&str>,
    show_origin: bool,
) -> ChatLine {
    let own = my_login.is_some_and(|me| me.eq_ignore_ascii_case(&msg.login)) && msg.emotes.is_empty();
    let (fragments, mentions_me) = tokenize(&msg, store, settings, my_login, own);
    let mut badges = store.badges_for(msg.room_id.as_deref(), &msg.user_id, &msg.badges, settings);
    if let Some(origin) = origin_room(&msg, show_origin).and_then(|r| store.origin_badge(&r)) {
        badges.insert(0, origin);
    }
    let name_color = theme::username_color(msg.color.as_deref(), &msg.login);
    let time = format_time(msg.timestamp_ms, settings.timestamp_24h);
    let system = msg.kind == MessageKind::Notice;
    let highlight = None;
    ChatLine {
        highlight,
        first_chat: msg.first_message && !system,
        mentions_me: mentions_me && !own,
        fragments,
        badges,
        name_color,
        time,
        timed_out: false,
        system,
        gift: std::cell::RefCell::new(
            (msg.notice_id.as_deref() == Some("submysterygift") && msg.gift_group.is_some())
                .then(GiftGroup::default),
        ),
        layout: Default::default(),
        msg,
    }
}

pub fn system_line(channel: &str, text: &str) -> ChatLine {
    let msg = ChatMessage {
        id: String::new(),
        channel: channel.to_string(),
        room_id: None,
        user_id: String::new(),
        login: String::new(),
        display_name: String::new(),
        color: None,
        badges: Vec::new(),
        text: text.to_string(),
        emotes: Vec::new(),
        kind: MessageKind::Notice,
        system_text: None,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
        bits: 0,
        first_message: false,
        highlighted: false,
        reply_to: None,
        historical: false,
        deleted: false,
        ..Default::default()
    };
    ChatLine {
        fragments: split_words(text)
            .into_iter()
            .map(|(_, w)| Fragment::Word(w.to_string().into()))
            .collect(),
        badges: Vec::new(),
        name_color: theme::text_dim().into(),
        mentions_me: false,
        highlight: None,
        first_chat: false,
        time: format_time(msg.timestamp_ms, true),
        timed_out: false,
        system: true,
        gift: Default::default(),
        layout: Default::default(),
        msg,
    }
}
