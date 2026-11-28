use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures::StreamExt;
use gpui::{App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, WeakEntity};
use twitch::badges::{self, Badge, BadgeProvider, SevenTvEvent, SevenTvEvents, TwitchBadgeMap, UserBadgeMap};
use twitch::emotes::{self, Emote, EmoteScope, Provider};
use twitch::irc::BadgeRef;

use crate::runtime;
use crate::settings::{ChatSettings, twitch_badge_group};
use crate::state::{AppState, StateEvent};

pub type EmoteRef = Arc<Emote>;

#[derive(Default)]
pub struct EmoteIndex {
    pub list: Vec<EmoteRef>,
    pub by_name: HashMap<String, EmoteRef>,
}

impl EmoteIndex {
    fn from_list(list: Vec<Emote>) -> Self {
        let list: Vec<EmoteRef> = list.into_iter().map(Arc::new).collect();
        let mut by_name = HashMap::with_capacity(list.len());
        for e in &list {
            by_name.entry(e.name.clone()).or_insert_with(|| e.clone());
        }
        Self { list, by_name }
    }
}

#[derive(Default)]
pub struct ChannelData {
    pub seventv: EmoteIndex,
    pub bttv: EmoteIndex,
    pub ffz: EmoteIndex,
    pub twitch_badges: TwitchBadgeMap,
    pub ffz_mod_badge: Option<String>,
    pub ffz_vip_badge: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EmoteStoreEvent {
    Updated(Option<String>),
}

pub struct EmoteStore {
    pub global_7tv: EmoteIndex,
    pub global_bttv: EmoteIndex,
    pub global_ffz: EmoteIndex,
    pub global_twitch: EmoteIndex,
    pub user_twitch: EmoteIndex,
    pub twitch_global_badges: TwitchBadgeMap,
    pub ffz_badges: UserBadgeMap,
    pub bttv_badges: UserBadgeMap,
    pub chatterino_badges: UserBadgeMap,
    pub seventv_badges: HashMap<String, Arc<Badge>>,
    pub channels: HashMap<String, ChannelData>,
    origin_badges: HashMap<String, Option<Arc<Badge>>>,
    loading: HashSet<String>,
    twitch_emote_cache: HashMap<String, EmoteRef>,
    seventv_events: SevenTvEvents,
    pub version: u64,
}

impl EventEmitter<EmoteStoreEvent> for EmoteStore {}

struct GlobalEmoteStore(Entity<EmoteStore>);
impl Global for GlobalEmoteStore {}

impl EmoteStore {
    pub fn init(cx: &mut App) -> Entity<EmoteStore> {
        let app_state = AppState::global(cx);
        let store = cx.new(|cx| {
            let (seventv_events, mut rx) = SevenTvEvents::start(&runtime::handle());
            cx.spawn(async move |this: WeakEntity<EmoteStore>, cx: &mut AsyncApp| {
                while let Some(ev) = rx.next().await {
                    let ok = this.update(cx, |this, _| match ev {
                        SevenTvEvent::UserBadge { twitch_user_id, badge } => {
                            this.seventv_badges.insert(twitch_user_id, badge);
                        }
                        SevenTvEvent::RemoveUserBadge { twitch_user_id } => {
                            this.seventv_badges.remove(&twitch_user_id);
                        }
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            })
            .detach();
            cx.subscribe(&app_state, |this: &mut EmoteStore, _, ev: &StateEvent, cx| {
                if *ev == StateEvent::AuthChanged {
                    this.load_account_data(cx);
                }
            })
            .detach();
            let mut store = EmoteStore {
                global_7tv: EmoteIndex::default(),
                global_bttv: EmoteIndex::default(),
                global_ffz: EmoteIndex::default(),
                global_twitch: EmoteIndex::default(),
                user_twitch: EmoteIndex::default(),
                twitch_global_badges: HashMap::new(),
                ffz_badges: UserBadgeMap::default(),
                bttv_badges: UserBadgeMap::default(),
                chatterino_badges: UserBadgeMap::default(),
                seventv_badges: HashMap::new(),
                channels: HashMap::new(),
                origin_badges: HashMap::new(),
                loading: HashSet::new(),
                twitch_emote_cache: HashMap::new(),
                seventv_events,
                version: 0,
            };
            store.load_globals(cx);
            store
        });
        cx.set_global(GlobalEmoteStore(store.clone()));
        store
    }

    pub fn global(cx: &App) -> Entity<EmoteStore> {
        cx.global::<GlobalEmoteStore>().0.clone()
    }

    pub fn stop(cx: &mut App) {
        if cx.has_global::<GlobalEmoteStore>() {
            cx.remove_global::<GlobalEmoteStore>();
        }
    }

    fn bump(&mut self, room: Option<String>, cx: &mut Context<Self>) {
        self.version += 1;
        cx.emit(EmoteStoreEvent::Updated(room));
        cx.notify();
    }

    fn load_globals(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<EmoteStore>, cx: &mut AsyncApp| {
            let http = runtime::http();
            let (stv, bttv, ffz, ffz_b, bttv_b, chatterino_b) = runtime::spawn(async move {
                tokio::join!(
                    emotes::seventv_global(&http),
                    emotes::bttv_global(&http),
                    emotes::ffz_global(&http),
                    badges::ffz_badges(&http),
                    badges::bttv_badges(&http),
                    badges::chatterino_badges(&http),
                )
            })
            .await;
            this.update(cx, |this, cx| {
                this.global_7tv = EmoteIndex::from_list(stv.unwrap_or_default());
                this.global_bttv = EmoteIndex::from_list(bttv.unwrap_or_default());
                this.global_ffz = EmoteIndex::from_list(ffz.unwrap_or_default());
                this.ffz_badges = ffz_b.unwrap_or_default();
                this.bttv_badges = bttv_b.unwrap_or_default();
                this.chatterino_badges = chatterino_b.unwrap_or_default();
                this.bump(None, cx);
            })
            .ok();
        })
        .detach();
        self.load_account_data(cx);
    }

    fn load_account_data(&mut self, cx: &mut Context<Self>) {
        let Some(helix) = AppState::global(cx).read(cx).helix.clone() else { return };
        cx.spawn(async move |this: WeakEntity<EmoteStore>, cx: &mut AsyncApp| {
            let (badges, global, user) = runtime::spawn(async move {
                tokio::join!(helix.global_badges(), helix.global_emotes(), helix.user_emotes(None))
            })
            .await;
            this.update(cx, |this, cx| {
                if let Ok(b) = badges {
                    this.twitch_global_badges = badges::twitch_badge_map(&b);
                }
                if let Ok(g) = global {
                    this.global_twitch = EmoteIndex::from_list(
                        g.iter().map(|e| emotes::from_helix(e, EmoteScope::Global)).collect(),
                    );
                }
                match user {
                    Ok(u) => {
                        this.user_twitch = EmoteIndex::from_list(
                            u.iter().map(|e| emotes::from_helix(e, EmoteScope::User)).collect(),
                        );
                    }
                    Err(e) => log::warn!("user emotes: {e:#}"),
                }
                let rooms: Vec<String> = this.channels.keys().cloned().collect();
                for room in rooms {
                    this.channels.remove(&room);
                    this.ensure_channel(&room, cx);
                }
                this.bump(None, cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn origin_badge(&self, room_id: &str) -> Option<Arc<Badge>> {
        self.origin_badges.get(room_id).cloned().flatten()
    }

    pub fn ensure_origin(&mut self, room_id: &str, cx: &mut Context<Self>) {
        if room_id.is_empty() || self.origin_badges.contains_key(room_id) {
            return;
        }
        self.origin_badges.insert(room_id.to_string(), None);
        let room = room_id.to_string();
        cx.spawn(async move |this: WeakEntity<EmoteStore>, cx: &mut AsyncApp| {
            let r = room.clone();
            let user = runtime::spawn(async move { twitch::gql::user_by_id(&runtime::http(), &r).await }).await;
            if let Ok(Some((login, name, avatar))) = user {
                this.update(cx, |this, cx| {
                    this.origin_badges.insert(
                        room,
                        Some(Arc::new(Badge {
                            provider: twitch::badges::BadgeProvider::Channel,
                            key: format!("origin:{login}"),
                            title: format!("From #{name}"),
                            url: avatar,
                            background: None,
                        })),
                    );
                    this.bump(None, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn ensure_channel(&mut self, room_id: &str, cx: &mut Context<Self>) {
        if room_id.is_empty() || self.channels.contains_key(room_id) || self.loading.contains(room_id) {
            return;
        }
        self.loading.insert(room_id.to_string());
        self.seventv_events.subscribe_channel(room_id);
        let helix = AppState::global(cx).read(cx).helix.clone();
        let room = room_id.to_string();
        cx.spawn(async move |this: WeakEntity<EmoteStore>, cx: &mut AsyncApp| {
            let http = runtime::http();
            let r = room.clone();
            let (stv, bttv, ffz, twitch_badges) = runtime::spawn(async move {
                let badges_fut = async {
                    match &helix {
                        Some(h) => h.channel_badges(&r).await.ok(),
                        None => None,
                    }
                };
                tokio::join!(
                    emotes::seventv_channel(&http, &r),
                    emotes::bttv_channel(&http, &r),
                    emotes::ffz_channel(&http, &r),
                    badges_fut,
                )
            })
            .await;
            this.update(cx, |this, cx| {
                this.loading.remove(&room);
                let ffz = ffz.unwrap_or_default();
                let data = ChannelData {
                    seventv: EmoteIndex::from_list(stv.unwrap_or_default()),
                    bttv: EmoteIndex::from_list(bttv.unwrap_or_default()),
                    ffz: EmoteIndex::from_list(ffz.emotes),
                    twitch_badges: twitch_badges.map(|b| badges::twitch_badge_map(&b)).unwrap_or_default(),
                    ffz_mod_badge: ffz.mod_badge,
                    ffz_vip_badge: ffz.vip_badge,
                };
                this.channels.insert(room.clone(), data);
                this.bump(Some(room), cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn twitch_emote(&mut self, id: &str, name: &str) -> EmoteRef {
        self.twitch_emote_cache
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(emotes::twitch_emote(id, name, EmoteScope::Global, None)))
            .clone()
    }

    pub fn find(&self, room_id: Option<&str>, name: &str, settings: &ChatSettings) -> Option<EmoteRef> {
        let ch = room_id.and_then(|r| self.channels.get(r));
        let mut sources: Vec<&EmoteIndex> = Vec::with_capacity(6);
        if let Some(ch) = ch {
            if settings.seventv_emotes {
                sources.push(&ch.seventv);
            }
            if settings.bttv_emotes {
                sources.push(&ch.bttv);
            }
            if settings.ffz_emotes {
                sources.push(&ch.ffz);
            }
        }
        if settings.seventv_emotes {
            sources.push(&self.global_7tv);
        }
        if settings.bttv_emotes {
            sources.push(&self.global_bttv);
        }
        if settings.ffz_emotes {
            sources.push(&self.global_ffz);
        }
        let show_unlisted = settings.show_unlisted_7tv;
        sources.into_iter().find_map(|s| s.by_name.get(name).filter(|e| show_unlisted || !e.unlisted).cloned())
    }

    pub fn usable_in(&self, room_id: Option<&str>, emote: &twitch::emotes::Emote, settings: &ChatSettings) -> bool {
        let found = match emote.provider {
            Provider::Twitch => self.find_user_twitch(&emote.name),
            _ => self.find(room_id, &emote.name, settings),
        };
        found.is_some_and(|e| e.provider == emote.provider && e.id == emote.id)
    }

    pub fn find_user_twitch(&self, name: &str) -> Option<EmoteRef> {
        self.user_twitch
            .by_name
            .get(name)
            .or_else(|| self.global_twitch.by_name.get(name))
            .cloned()
    }

    pub fn all_for_room(&self, room_id: Option<&str>, settings: &ChatSettings) -> Vec<EmoteRef> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let show_unlisted = settings.show_unlisted_7tv;
        let mut push = |list: &Vec<EmoteRef>| {
            for e in list {
                if (show_unlisted || !e.unlisted) && seen.insert(e.name.clone()) {
                    out.push(e.clone());
                }
            }
        };
        if let Some(ch) = room_id.and_then(|r| self.channels.get(r)) {
            if settings.seventv_emotes {
                push(&ch.seventv.list);
            }
            if settings.bttv_emotes {
                push(&ch.bttv.list);
            }
            if settings.ffz_emotes {
                push(&ch.ffz.list);
            }
        }
        push(&self.user_twitch.list);
        if settings.seventv_emotes {
            push(&self.global_7tv.list);
        }
        if settings.bttv_emotes {
            push(&self.global_bttv.list);
        }
        if settings.ffz_emotes {
            push(&self.global_ffz.list);
        }
        push(&self.global_twitch.list);
        out
    }

    pub fn badges_for(
        &self,
        room_id: Option<&str>,
        user_id: &str,
        twitch: &[BadgeRef],
        settings: &ChatSettings,
    ) -> Vec<Arc<Badge>> {
        let mut out = Vec::new();
        if !settings.show_badges {
            return out;
        }
        let hidden = &settings.hidden_badges;
        let ch = room_id.and_then(|r| self.channels.get(r));
        for b in twitch {
            if hidden.contains(twitch_badge_group(&b.set)) {
                continue;
            }
            if let Some(ch) = ch {
                let custom = match b.set.as_str() {
                    "moderator" => ch.ffz_mod_badge.as_ref(),
                    "vip" => ch.ffz_vip_badge.as_ref(),
                    _ => None,
                };
                if let Some(url) = custom.filter(|_| settings.ffz_emotes) {
                    out.push(Arc::new(Badge {
                        provider: BadgeProvider::Twitch,
                        key: b.set.clone(),
                        title: if b.set == "vip" { "VIP".into() } else { "Moderator".into() },
                        url: url.clone(),
                        background: Some(if b.set == "vip" { "#e005b9".into() } else { "#34ae0a".into() }),
                    }));
                    continue;
                }
            }
            let key = (b.set.clone(), b.version.clone());
            let badge = ch
                .and_then(|c| c.twitch_badges.get(&key))
                .or_else(|| self.twitch_global_badges.get(&key));
            if let Some(badge) = badge {
                out.push(badge.clone());
            }
        }
        if user_id.is_empty() {
            return out;
        }
        if !hidden.contains("provider:7tv") {
            if let Some(b) = self.seventv_badges.get(user_id) {
                out.push(b.clone());
            }
        }
        if !hidden.contains("provider:ffz") {
            out.extend(self.ffz_badges.get(user_id).cloned());
        }
        if !hidden.contains("provider:bttv") {
            out.extend(self.bttv_badges.get(user_id).cloned());
        }
        if !hidden.contains("provider:chatterino") {
            out.extend(self.chatterino_badges.get(user_id).cloned());
        }
        out
    }

    pub fn provider_label(p: Provider, scope: EmoteScope) -> String {
        let scope = match scope {
            EmoteScope::Global => "Global",
            EmoteScope::Channel => "Channel",
            EmoteScope::User => "Subscriber",
        };
        format!("{} {scope} emote", p.label())
    }
}
