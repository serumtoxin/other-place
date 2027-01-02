use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    AnyElement, AppContext, AsyncApp, Context, FontWeight, InteractiveElement, IntoElement,
    ListAlignment, ListState, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    WeakEntity, Window, div, prelude::*, px,
};
use twitch::chat::{LogError, LogPager, LOGS_IVR_BATCH};
use twitch::emotes::Provider;
use twitch::irc::{ChatMessage, MessageKind};

use super::messages::{emote_url, render_fragments};
use super::{ChatView, ChatViewEvent, UserCard};
use crate::chat::line_element::HoverKind;
use crate::chat::message::{self, ChatLine};
use crate::emote_store::EmoteStore;
use crate::runtime;
use crate::settings::ChatSettings;
use crate::theme;
use crate::userdata::UserTag;
use crate::widgets::input::{InputEvent, TextInput};
use crate::widgets::{self, icon, icon_button};

static CARD_GENERATION: AtomicU64 = AtomicU64::new(1);
static LOG_CHANNELS: std::sync::Mutex<Option<HashSet<String>>> = std::sync::Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OlderState {
    Idle,
    Loading,
    Exhausted,
    NotRecorded,
    OptedOut,
    Failed,
}

pub(super) struct CardLog {
    pub(super) channel: String,
    pub(super) lines: Vec<Rc<ChatLine>>,
    pub(super) list: ListState,
    pub(super) seen: HashSet<String>,
    pub(super) older: OlderState,
    pub(super) pager: Option<LogPager>,
    pub(super) generation: u64,
    pub(super) save_busy: bool,
    pub(super) save_status: Option<String>,
}

impl CardLog {
    pub(super) fn new(channel: String, held: Vec<Rc<ChatLine>>) -> Self {
        let mut seen = HashSet::new();
        for l in &held {
            seen.insert(twitch::chat::log_message_key(&l.msg));
        }
        let list = ListState::new(held.len(), ListAlignment::Bottom, px(400.));
        Self {
            channel,
            lines: held,
            list,
            seen,
            older: OlderState::Idle,
            pager: None,
            generation: CARD_GENERATION.fetch_add(1, Ordering::Relaxed),
            save_busy: false,
            save_status: None,
        }
    }

    fn matches(&self, user_id: &str, login: &str, line: &ChatLine) -> bool {
        message_matches(&line.msg, line.system, user_id, login, &self.channel)
    }

    fn oldest_ms(&self) -> Option<i64> {
        self.lines.iter().map(|l| l.msg.timestamp_ms).min()
    }

    fn push_line(&mut self, line: &Rc<ChatLine>) {
        let key = twitch::chat::log_message_key(&line.msg);
        if !self.seen.insert(key) {
            return;
        }
        let old = self.lines.len();
        self.lines.push(line.clone());
        self.list.splice(old..old, 1);
    }

    fn prepend(&mut self, lines: Vec<Rc<ChatLine>>) {
        if lines.is_empty() {
            return;
        }
        let n = lines.len();
        let old = std::mem::take(&mut self.lines);
        let mut all = lines;
        all.extend(old);
        self.lines = all;
        self.list.splice(0..0, n);
    }

    pub(super) fn rebuild(&mut self, settings: &ChatSettings, store: &mut EmoteStore, me: Option<&str>) {
        let mut kept = Vec::with_capacity(self.lines.len());
        let mut seen = HashSet::new();
        for l in self.lines.drain(..) {
            if settings.filters.hides(&l.msg.login, &l.msg.text) {
                continue;
            }
            let time = l.time.clone();
            let mut nl = message::build_line(l.msg.clone(), store, settings, me, false);
            nl.time = time;
            seen.insert(twitch::chat::log_message_key(&nl.msg));
            kept.push(Rc::new(nl));
        }
        self.lines = kept;
        self.seen = seen;
        self.list.reset(self.lines.len());
    }
}

fn normalized_channel(channel: &str) -> String {
    channel.trim().trim_start_matches('#').trim().to_lowercase()
}

fn channel_matches(message_channel: &str, card_channel: &str) -> bool {
    let message_channel = normalized_channel(message_channel);
    let card_channel = normalized_channel(card_channel);
    !message_channel.is_empty() && message_channel == card_channel
}

fn message_matches(msg: &ChatMessage, system: bool, user_id: &str, login: &str, channel: &str) -> bool {
    !system
        && channel_matches(&msg.channel, channel)
        && ((!user_id.is_empty() && msg.user_id == user_id) || msg.login.eq_ignore_ascii_case(login))
}

fn recent_title(combined: bool, channel: &str) -> String {
    let channel = normalized_channel(channel);
    if combined && !channel.is_empty() {
        format!("Recent messages in #{channel}")
    } else {
        "Recent messages".to_string()
    }
}

impl UserCard {
    pub(super) fn push_line(&mut self, line: &Rc<ChatLine>) {
        if self.log.matches(&self.user_id, &self.login, line) {
            self.log.push_line(line);
        }
    }
}

fn cached_log_channels() -> Option<HashSet<String>> {
    LOG_CHANNELS.lock().ok().and_then(|g| g.clone())
}

fn store_log_channels(channels: HashSet<String>) {
    if let Ok(mut g) = LOG_CHANNELS.lock() {
        *g = Some(channels);
    }
}

fn log_row_time(ts_ms: i64) -> SharedString {
    use chrono::TimeZone;
    match chrono::Local.timestamp_millis_opt(ts_ms).single() {
        Some(dt) => dt.format("%Y-%m-%d %H:%M").to_string().into(),
        None => "".into(),
    }
}

fn message_text(msg: &twitch::irc::ChatMessage) -> String {
    if msg.text.is_empty() { msg.system_text.clone().unwrap_or_default() } else { msg.text.clone() }
}

#[derive(Clone)]
pub(super) struct SavedEntry {
    pub(super) ts_ms: i64,
    pub(super) name: String,
    pub(super) text: String,
}

fn format_chat_log(channel: &str, display_name: &str, login: &str, entries: &[SavedEntry]) -> String {
    use chrono::{Local, TimeZone};
    let fmt = |ms: i64| {
        Local
            .timestamp_millis_opt(ms)
            .single()
            .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_else(|| "unknown time".to_string())
    };
    let person = if display_name.is_empty() {
        login.to_string()
    } else if login.is_empty() || display_name.eq_ignore_ascii_case(login) {
        display_name.to_string()
    } else {
        format!("{display_name} ({login})")
    };
    let chan = if channel.is_empty() { "#?".to_string() } else { format!("#{}", channel.trim_start_matches('#')) };
    let range = match (entries.first(), entries.last()) {
        (Some(a), Some(b)) => format!("{} – {}", fmt(a.ts_ms), fmt(b.ts_ms)),
        _ => "none".to_string(),
    };
    let mut out = String::new();
    out.push_str("Other Place chat log\n");
    out.push_str(&format!("Channel: {chan}\n"));
    out.push_str(&format!("Person: {person}\n"));
    out.push_str(&format!("Time range: {range} (local time)\n"));
    out.push_str(&format!("Messages: {}\n\n", entries.len()));
    for e in entries {
        let name = if e.name.is_empty() { &person } else { &e.name };
        let text = e.text.replace(['\r', '\n'], " ");
        out.push_str(&format!("{}  {name}: {text}\n", fmt(e.ts_ms)));
    }
    out
}

fn saved_log_name(channel: &str, login: &str, date: &str) -> String {
    let clean = |s: &str| {
        let t: String = s
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '_' })
            .collect();
        let t = t.trim_matches('_').to_string();
        if t.is_empty() { "unknown".to_string() } else { t }
    };
    format!("{}-{}-chat-log-{date}.txt", clean(channel), clean(login))
}

fn unique_log_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let stem = Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = Path::new(name).extension().and_then(|s| s.to_str());
    for n in 2..10_000 {
        let candidate = match ext {
            Some(ext) => dir.join(format!("{stem}-{n}.{ext}")),
            None => dir.join(format!("{stem}-{n}")),
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    first
}

fn saved_status_text(path: &Path, fallback: bool, downloads: Option<&Path>) -> String {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("chat log");
    if fallback {
        if downloads.is_some_and(|dir| path.parent() == Some(dir)) {
            format!("Saved to Downloads/{name}")
        } else {
            format!("Saved to {}", path.display())
        }
    } else {
        format!("Saved to {name}")
    }
}

impl ChatView {
    pub(super) fn open_user_card(
        &mut self,
        user_id: String,
        login: String,
        display_name: String,
        channel: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let channel = normalized_channel(&channel);
        let channel = if channel.is_empty() { normalized_channel(&self.channel) } else { channel };
        let held: Vec<Rc<ChatLine>> = self
            .lines
            .iter()
            .filter(|l| message_matches(&l.msg, l.system, &user_id, &login, &channel))
            .cloned()
            .collect();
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
        self.user_card = Some(UserCard {
            user_id: user_id.clone(),
            login: login.clone(),
            display_name,
            note,
            info: None,
            log: CardLog::new(channel, held),
            _sub: sub,
        });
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

    pub(super) fn render_user_card(&self, card: &UserCard, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.app_state.read(cx);
        let mark = state.marks.get(&card.user_id, &card.login).cloned().unwrap_or_default();
        let avatar = card.info.as_ref().map(|u| u.profile_image_url.clone()).unwrap_or_default();
        let created = card
            .info
            .as_ref()
            .map(|u| format!("Account created {}", widgets::relative_time(&u.created_at)))
            .unwrap_or_default();
        let tag_buttons = UserTag::ALL.iter().map(|tag| {
            let active = mark.tag == Some(*tag);
            let (uid, login, dn) = (card.user_id.clone(), card.login.clone(), card.display_name.clone());
            let tag = *tag;
            let app_state = self.app_state.clone();
            let tag_color = theme::tag_color(tag);
            let active_ink = if theme::contrast(theme::on_tag(), tag_color) >= 4.5 { theme::on_tag() } else { gpui::rgb(0xffffff).into() };
            div()
                .id(SharedString::from(format!("tag-{}", tag.label())))
                .flex()
                .items_center()
                .px_2()
                .h(px(theme::spacing::CONTROL_SM_H))
                .rounded_full()
                .font_family(theme::mono_font())
                .text_size(px(theme::text::SM))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .text_color(if active { active_ink } else { theme::ink(tag_color) })
                .when(active, |d| d.bg(tag_color))
                .when(!active, |d| d.bg(theme::hover()).hover(|s| s.bg(theme::hover()).text_color(theme::text())))
                .child(tag.label())
                .on_click(move |_, _, cx| {
                    app_state.update(cx, |s, cx| {
                        s.update_mark(&uid, &login, &dn, cx, |m| m.tag = if active { None } else { Some(tag) })
                    });
                })
        });
        let login_for_profile = card.login.clone();
        let mention = card.display_name.clone();
        let load_button: Option<AnyElement> = match card.log.older {
            OlderState::Idle => Some(
                widgets::button("card-load-more", "Load more", widgets::ButtonStyle::Secondary, cx.listener(|this, _, _, cx| {
                    this.load_more(cx);
                }))
                .into_any_element(),
            ),
            OlderState::Failed => Some(
                widgets::button("card-load-retry", "Try again", widgets::ButtonStyle::Secondary, cx.listener(|this, _, _, cx| {
                    this.load_more(cx);
                }))
                .into_any_element(),
            ),
            _ => None,
        };
        let older_text = match card.log.older {
            OlderState::Idle => "Older messages from logs.ivr.fi",
            OlderState::Loading => "Loading older messages from logs.ivr.fi…",
            OlderState::Exhausted => "No older messages in the public log",
            OlderState::NotRecorded => "This channel is not in the public log",
            OlderState::OptedOut => "This person opted out of the public log",
            OlderState::Failed => "Could not reach logs.ivr.fi",
        };
        div()
            .id("user-card")
            .occlude()
            .absolute()
            .top_2()
            .left_2()
            .right_2()
            .max_h(gpui::relative(0.92))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(theme::radius_md())
            .bg(theme::surface_2())
            .shadow(theme::popover_shadow())
            .text_size(px(theme::text::MD))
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
                            .child(div().text_size(px(theme::text::MD)).text_color(theme::text_dim()).child(created)),
                    )
                    .child(icon_button("close-card", "x", cx.listener(|this, _, _, cx| {
                        this.user_card = None;
                        cx.notify();
                    }))),
            )
            .child(div().flex().flex_wrap().gap_2().children(tag_buttons))
            .child(crate::widgets::input::text_field(&card.note, window, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(widgets::button("card-profile", "Profile", widgets::ButtonStyle::Secondary, cx.listener(move |this, _, _, cx| {
                        this.user_card = None;
                        cx.emit(ChatViewEvent::OpenProfile(login_for_profile.clone()));
                    })))
                    .child(widgets::button("card-mention", "Mention", widgets::ButtonStyle::Secondary, cx.listener(move |this, _, window, cx| {
                        this.user_card = None;
                        this.insert_text(&format!("@{mention}"), window, cx);
                    })))
                    .child(widgets::button("card-save-log", "Save log", widgets::ButtonStyle::Secondary, cx.listener(|this, _, _, cx| {
                        this.save_card_log(cx);
                    }))),
            )
            .when_some(card.log.save_status.clone(), |d, status| {
                d.child(div().text_size(px(theme::text::MD)).text_color(theme::text_dim()).child(status))
            })
            .child(widgets::section_title(recent_title(self.combined(), &card.log.channel)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .when_some(load_button, |d, b| d.child(b))
                    .child(div().flex_1().min_w_0().text_size(px(theme::text::MD)).text_color(theme::text_dim()).child(older_text)),
            )
            .child(
                gpui::list(card.log.list.clone(), cx.processor(|this: &mut ChatView, ix, _window, cx| this.render_card_line(ix, cx)))
                    .with_sizing_behavior(gpui::ListSizingBehavior::Infer)
                    .flex_1()
                    .min_h_0(),
            )
            .into_any_element()
    }

    fn render_card_line(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.user_card.as_ref().and_then(|c| c.log.lines.get(ix).cloned()) else {
            return div().into_any_element();
        };
        let settings = self.settings(cx).clone();
        let system_only = line.msg.kind == MessageKind::UserNotice && line.msg.text.is_empty();
        div()
            .id(("recent", ix))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(theme::spacing::GAP_XS))
            .text_color(theme::text())
            .child(div().text_color(theme::text_dim()).text_size(px(theme::text::SM)).child(line.time.clone()))
            .when(system_only, |d| d.child(div().child(message_text(&line.msg))))
            .when(!system_only, |d| d.children(render_fragments(&line, 10_000 + ix * 100, &settings, cx)))
            .into_any_element()
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.user_card.as_ref() else { return };
        if matches!(
            card.log.older,
            OlderState::Loading | OlderState::Exhausted | OlderState::NotRecorded | OlderState::OptedOut
        ) {
            return;
        }
        let card_gen = card.log.generation;
        let channel = card.log.channel.clone();
        let login = card.login.clone();
        if login.is_empty() {
            if let Some(card) = self.user_card.as_mut() {
                card.log.older = OlderState::Failed;
            }
            cx.notify();
            return;
        }
        if let Some(card) = self.user_card.as_mut() {
            card.log.older = OlderState::Loading;
        }
        cx.notify();
        let http = runtime::http();
        cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
            enum Action {
                List,
                Page(twitch::chat::LogPageRequest),
            }
            enum Step {
                Continue,
                Stop,
            }
            for _ in 0..6 {
                let action = match this.update(cx, |this, _| {
                    let Some(card) = this.user_card.as_ref() else { return None };
                    if card.log.generation != card_gen {
                        return None;
                    }
                    match card.log.pager.as_ref() {
                        None => Some(Action::List),
                        Some(p) => p.next_request().map(Action::Page),
                    }
                }) {
                    Ok(Some(a)) => a,
                    Ok(None) => {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(card) = this.user_card.as_mut()
                                && card.log.generation == card_gen
                                && card.log.older == OlderState::Loading
                            {
                                card.log.older = OlderState::Exhausted;
                                cx.notify();
                            }
                        });
                        return;
                    }
                    Err(_) => return,
                };
                match action {
                    Action::List => {
                        let ch = channel.clone();
                        let u = login.clone();
                        let h = http.clone();
                        let res = runtime::spawn(async move { twitch::chat::log_months(&h, &ch, &u).await }).await;
                        match res {
                            Ok(months) => {
                                let cont = this
                                    .update(cx, |this, cx| {
                                        let Some(card) = this.user_card.as_mut() else { return false };
                                        if card.log.generation != card_gen {
                                            return false;
                                        }
                                        let before = card.log.oldest_ms();
                                        let seen: Vec<String> = card.log.seen.iter().cloned().collect();
                                        card.log.pager = Some(LogPager::new(months, before, seen, LOGS_IVR_BATCH));
                                        if card.log.pager.as_ref().is_some_and(|p| p.is_done()) {
                                            card.log.older = OlderState::Exhausted;
                                            cx.notify();
                                            return false;
                                        }
                                        true
                                    })
                                    .unwrap_or(false);
                                if cont {
                                    continue;
                                }
                                return;
                            }
                            Err(LogError::NotFound) => {
                                let channels = match cached_log_channels() {
                                    Some(c) => Ok(c),
                                    None => {
                                        let h = http.clone();
                                        let fetched = runtime::spawn(async move { twitch::chat::log_channels(&h).await }).await;
                                        if let Ok(c) = &fetched {
                                            store_log_channels(c.clone());
                                        }
                                        fetched
                                    }
                                };
                                let state = match channels {
                                    Ok(set) => {
                                        if set.contains(&channel.to_lowercase()) {
                                            OlderState::Exhausted
                                        } else {
                                            OlderState::NotRecorded
                                        }
                                    }
                                    Err(e) => {
                                        log::debug!("logs.ivr.fi channels failed: {e}");
                                        OlderState::Failed
                                    }
                                };
                                let _ = this.update(cx, |this, cx| {
                                    let Some(card) = this.user_card.as_mut() else { return };
                                    if card.log.generation != card_gen {
                                        return;
                                    }
                                    card.log.older = state;
                                    cx.notify();
                                });
                                return;
                            }
                            Err(LogError::OptedOut) => {
                                let _ = this.update(cx, |this, cx| {
                                    let Some(card) = this.user_card.as_mut() else { return };
                                    if card.log.generation != card_gen {
                                        return;
                                    }
                                    card.log.older = OlderState::OptedOut;
                                    cx.notify();
                                });
                                return;
                            }
                            Err(LogError::Failed(e)) => {
                                log::debug!("logs.ivr.fi list failed: {e}");
                                let _ = this.update(cx, |this, cx| {
                                    let Some(card) = this.user_card.as_mut() else { return };
                                    if card.log.generation != card_gen {
                                        return;
                                    }
                                    card.log.older = OlderState::Failed;
                                    cx.notify();
                                });
                                return;
                            }
                        }
                    }
                    Action::Page(req) => {
                        let ch = channel.clone();
                        let u = login.clone();
                        let h = http.clone();
                        let r = req.clone();
                        let res = runtime::spawn(async move {
                            twitch::chat::log_month_raw(&h, &ch, &u, r.month, r.offset, r.limit).await
                        })
                        .await;
                        match res {
                            Ok(body) => {
                                let step = this.update(cx, |this, cx| {
                                    let (batch, pager_done) = {
                                        let Some(card) = this.user_card.as_mut() else { return Step::Stop };
                                        if card.log.generation != card_gen {
                                            return Step::Stop;
                                        }
                                        let (batch, done) = match card.log.pager.as_mut() {
                                            Some(p) => (p.accept(&req, &body), p.is_done()),
                                            None => return Step::Stop,
                                        };
                                        if batch.is_empty() {
                                            if done {
                                                card.log.older = OlderState::Exhausted;
                                                cx.notify();
                                                return Step::Stop;
                                            }
                                            return Step::Continue;
                                        }
                                        (batch, done)
                                    };
                                    let settings = this.app_state.read(cx).settings.chat.clone();
                                    let me = this.app_state.read(cx).my_login().map(|s| s.to_string());
                                    let visible: Vec<ChatMessage> =
                                        batch.into_iter().filter(|m| !settings.filters.hides(&m.login, &m.text)).collect();
                                    let store = this.store.clone();
                                    let lines: Vec<Rc<ChatLine>> = store.update(cx, |store, _| {
                                        visible
                                            .into_iter()
                                            .map(|m| {
                                                let ts = m.timestamp_ms;
                                                let mut l = message::build_line(m, store, &settings, me.as_deref(), false);
                                                l.time = log_row_time(ts);
                                                Rc::new(l)
                                            })
                                            .collect()
                                    });
                                    if lines.is_empty() {
                                        let Some(card) = this.user_card.as_mut() else { return Step::Stop };
                                        if card.log.generation != card_gen {
                                            return Step::Stop;
                                        }
                                        if pager_done {
                                            card.log.older = OlderState::Exhausted;
                                            cx.notify();
                                            return Step::Stop;
                                        }
                                        return Step::Continue;
                                    }
                                    let Some(card) = this.user_card.as_mut() else { return Step::Stop };
                                    if card.log.generation != card_gen {
                                        return Step::Stop;
                                    }
                                    let mut fresh = Vec::with_capacity(lines.len());
                                    for line in lines {
                                        let key = twitch::chat::log_message_key(&line.msg);
                                        if card.log.seen.insert(key) {
                                            fresh.push(line);
                                        }
                                    }
                                    if fresh.is_empty() {
                                        if pager_done {
                                            card.log.older = OlderState::Exhausted;
                                            cx.notify();
                                            return Step::Stop;
                                        }
                                        return Step::Continue;
                                    }
                                    card.log.prepend(fresh);
                                    card.log.older = if pager_done { OlderState::Exhausted } else { OlderState::Idle };
                                    cx.notify();
                                    Step::Stop
                                });
                                match step {
                                    Ok(Step::Continue) => continue,
                                    _ => return,
                                }
                            }
                            Err(LogError::NotFound) => {
                                let cont = this
                                    .update(cx, |this, cx| {
                                        let Some(card) = this.user_card.as_mut() else { return false };
                                        if card.log.generation != card_gen {
                                            return false;
                                        }
                                        let Some(pager) = card.log.pager.as_mut() else { return false };
                                        pager.skip_missing();
                                        if pager.is_done() {
                                            card.log.older = OlderState::Exhausted;
                                            cx.notify();
                                            return false;
                                        }
                                        true
                                    })
                                    .unwrap_or(false);
                                if cont {
                                    continue;
                                }
                                return;
                            }
                            Err(LogError::OptedOut) => {
                                let _ = this.update(cx, |this, cx| {
                                    let Some(card) = this.user_card.as_mut() else { return };
                                    if card.log.generation != card_gen {
                                        return;
                                    }
                                    card.log.older = OlderState::OptedOut;
                                    cx.notify();
                                });
                                return;
                            }
                            Err(LogError::Failed(e)) => {
                                log::debug!("logs.ivr.fi page failed: {e}");
                                let _ = this.update(cx, |this, cx| {
                                    let Some(card) = this.user_card.as_mut() else { return };
                                    if card.log.generation != card_gen {
                                        return;
                                    }
                                    card.log.older = OlderState::Failed;
                                    cx.notify();
                                });
                                return;
                            }
                        }
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(card) = this.user_card.as_mut()
                    && card.log.generation == card_gen
                    && card.log.older == OlderState::Loading
                {
                    card.log.older = OlderState::Idle;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save_card_log(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.user_card.as_ref() else { return };
        if card.log.save_busy {
            return;
        }
        let card_gen = card.log.generation;
        if card.log.lines.is_empty() {
            if let Some(card) = self.user_card.as_mut() {
                card.log.save_status = Some("No messages to save".to_string());
            }
            cx.notify();
            return;
        }
        let channel = card.log.channel.clone();
        let login = card.login.clone();
        let display_name = card.display_name.clone();
        let entries: Vec<SavedEntry> = card
            .log
            .lines
            .iter()
            .map(|l| SavedEntry {
                ts_ms: l.msg.timestamp_ms,
                name: if l.msg.display_name.is_empty() { l.msg.login.clone() } else { l.msg.display_name.clone() },
                text: message_text(&l.msg),
            })
            .collect();
        if let Some(card) = self.user_card.as_mut() {
            card.log.save_busy = true;
        }
        let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
        let date = chrono::Local::now().format("%Y-%m-%d").to_string();
        let suggested = saved_log_name(&channel, if login.is_empty() { &display_name } else { &login }, &date);
        let rx = cx.prompt_for_new_path(&dir, Some(&suggested));
        let downloads = dirs::download_dir();
        cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
            let target = match rx.await {
                Ok(Ok(Some(path))) => Some((path, false)),
                Ok(Ok(None)) => None,
                Ok(Err(e)) => {
                    log::debug!("save dialog unavailable: {e}");
                    let folder = downloads.clone().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
                    Some((folder, true))
                }
                Err(_) => None,
            };
            let Some((target, fallback)) = target else {
                let _ = this.update(cx, |this, cx| {
                    if let Some(card) = this.user_card.as_mut()
                        && card.log.generation == card_gen
                    {
                        card.log.save_busy = false;
                        cx.notify();
                    }
                });
                return;
            };
            let result = runtime::spawn(async move {
                let text = format_chat_log(&channel, &display_name, &login, &entries);
                let path = if fallback {
                    let _ = std::fs::create_dir_all(&target);
                    unique_log_path(&target, &suggested)
                } else {
                    target
                };
                match std::fs::write(&path, text) {
                    Ok(()) => (Ok((path, fallback)), downloads),
                    Err(e) => (Err(e.to_string()), downloads),
                }
            })
            .await;
            let (outcome, downloads) = result;
            let _ = this.update(cx, |this, cx| {
                let Some(card) = this.user_card.as_mut() else { return };
                if card.log.generation != card_gen {
                    return;
                }
                card.log.save_busy = false;
                card.log.save_status = Some(match outcome {
                    Ok((path, fallback)) => saved_status_text(&path, fallback, downloads.as_deref()),
                    Err(e) => {
                        log::debug!("save log failed: {e}");
                        "Could not save the log".to_string()
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (ix, pos) = self.menu?;
        let line = self.lines.get(ix)?.clone();

        let msg = &line.msg;
        let can_reply = self.replay.is_none() && !msg.id.is_empty() && self.app_state.read(cx).my_login().is_some();
        let saved = self.app_state.read(cx).is_snippet(&msg.id);
        let mut items: Vec<(&'static str, String, Rc<dyn Fn(&mut ChatView, &mut Window, &mut Context<ChatView>)>)> = Vec::new();
        if let Some(text) = self.line_shared.selected_text(&self.lines) {
            items.push((
                "note",
                "Copy selected text".into(),
                Rc::new(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))),
            ));
        }
        if can_reply {
            let l = line.clone();
            items.push(("message", "Reply".into(), Rc::new(move |this, window, cx| this.start_reply(&l, window, cx))));
        }
        if let Some(t) = msg.thread_id.clone() {
            items.push((
                "users",
                "View thread".into(),
                Rc::new(move |this, _, cx| {
                    this.thread = Some(t.clone());
                    cx.notify();
                }),
            ));
        }
        let text = msg.text.clone();
        items.push((
            "note",
            "Copy message".into(),
            Rc::new(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))),
        ));
        let with_user = format!("{}: {}", msg.display_name, msg.text);
        items.push((
            "user",
            "Copy with username".into(),
            Rc::new(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(with_user.clone()))),
        ));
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
            items.push((
                "star",
                if saved { "Remove snippet" } else { "Save as snippet" }.into(),
                Rc::new(move |this, _, cx| {
                    let b = b.clone();
                    this.app_state.update(cx, |s, cx| s.toggle_snippet(b, cx));
                }),
            ));
        }
        let _ = window;
        Some(
            widgets::Popover::new(
                "chat-menu",
                div()
                    .flex()
                    .flex_col()
                    .children(items.into_iter().enumerate().map(|(i, (icon_name, label, action))| {
                        widgets::menu_item(
                            ("chat-menu-item", i),
                            icon_name,
                            label,
                            cx.listener(move |this, _, window, cx| {
                                this.menu = None;
                                action(this, window, cx);
                                cx.notify();
                            }),
                        )
                    })),
            )
            .position(pos)
            .priority(theme::z::MENU)
            .width(px(200.))
            .padding(px(theme::spacing::POPOVER_MENU_PAD))
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    pub(super) fn render_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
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
                .top(px(theme::spacing::CHAT_HEADER_H))
                .left_0()
                .right_0()
                .max_h(gpui::relative(0.55))
                .flex()
                .flex_col()
                .bg(theme::surface_2())
                .shadow(theme::popover_shadow())
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(theme::spacing::CONTROL_H))
                        .px_3()
                        .flex_none()
                        .child(icon("users").size_3p5().text_color(theme::accent_ink()))
                        .child(
                            widgets::label_text(format!("Thread // {count} message{}", if count == 1 { "" } else { "s" }), theme::text::SM)
                                .text_color(theme::text_muted()),
                        )
                        .child(div().flex_1())
                        .when_some(root_line.filter(|_| can_reply), |d, l| {
                            d.child(
                                widgets::button("thread-reply", "Reply", widgets::ButtonStyle::Secondary, cx.listener(move |this, _, window, cx| {
                                    this.start_reply(&l, window, cx);
                                })),
                            )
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
                            d.child(div().px_3().py_1().text_size(px(theme::text::MD)).text_color(theme::text_dim()).child(format!("@{name}: {body}")))
                        })
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_hover(&self, window: &Window) -> Option<AnyElement> {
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
                    .snap_to_window_with_margin(px(theme::spacing::POPOVER_MARGIN))
                    .child(div().mb_1().child(content)),
            )
            .with_priority(theme::z::TOOLTIP)
            .into_any_element(),
        )
    }
}

fn tooltip_card(image: Option<String>, title: String, subtitle: String) -> AnyElement {
    widgets::tooltip_card(image, title, subtitle, px(96.))
}

#[cfg(test)]
mod card_log_tests {
    use super::*;

    #[test]
    fn saved_log_names_the_channel_person_and_range() {
        let entries = vec![
            SavedEntry { ts_ms: 1_777_241_402_009, name: "AliceA".into(), text: "first line".into() },
            SavedEntry { ts_ms: 1_777_241_464_448, name: "AliceA".into(), text: "second line".into() },
        ];
        let out = format_chat_log("testchan", "AliceA", "alice", &entries);
        assert!(out.starts_with("Other Place chat log\n"));
        assert!(out.contains("Channel: #testchan\n"));
        assert!(out.contains("Person: AliceA (alice)\n"));
        assert!(out.contains("Time range: "));
        assert!(out.contains(" (local time)\n"));
        assert!(out.contains("Messages: 2\n\n"));
        let first = out.find("AliceA: first line").unwrap();
        let second = out.find("AliceA: second line").unwrap();
        assert!(first < second);
    }

    #[test]
    fn saved_log_file_names_are_clean() {
        assert_eq!(saved_log_name("Lirik", "xQc", "2027-01-01"), "lirik-xqc-chat-log-2027-01-01.txt");
        assert_eq!(saved_log_name("bad/name", " a b ", "2027-01-01"), "bad_name-a_b-chat-log-2027-01-01.txt");
        assert_eq!(saved_log_name("", "", "2027-01-01"), "unknown-unknown-chat-log-2027-01-01.txt");
    }

    #[test]
    fn card_messages_stay_in_the_clicked_channel() {
        let msg = |channel: &str, text: &str| ChatMessage {
            channel: channel.to_string(),
            user_id: "42".into(),
            login: "Alice".into(),
            text: text.into(),
            ..Default::default()
        };
        let own_in_lirik = msg("#Lirik", "in lirik");
        let own_in_xqc = msg("xQc", "in xqc");
        let other_person = ChatMessage { channel: "lirik".into(), user_id: "99".into(), login: "Bob".into(), text: "not alice".into(), ..Default::default() };
        assert!(message_matches(&own_in_lirik, false, "42", "alice", "lirik"));
        assert!(message_matches(&own_in_xqc, false, "42", "alice", "#XQC"));
        assert!(!message_matches(&own_in_xqc, false, "42", "alice", "lirik"));
        assert!(!message_matches(&own_in_lirik, false, "42", "alice", "xqc"));
        assert!(!message_matches(&own_in_lirik, true, "42", "alice", "lirik"));
        assert!(!message_matches(&other_person, false, "42", "alice", "lirik"));
        assert!(!message_matches(&msg("", "missing channel"), false, "42", "alice", "lirik"));
        assert_eq!(recent_title(true, "#Lirik"), "Recent messages in #lirik");
        assert_eq!(recent_title(false, "lirik"), "Recent messages");
    }
}
