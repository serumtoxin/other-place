use std::collections::HashMap;
use std::time::Duration;

use gpui::{App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity};

use crate::runtime;

const POLL: Duration = Duration::from_secs(60);
const BATCH: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveState {
    Unknown,
    Live,
    Offline,
}

#[derive(Clone, Debug)]
pub struct LiveChanged {
    pub logins: Vec<String>,
}

pub fn login_key(login: &str) -> String {
    login.trim().trim_start_matches('#').trim().to_lowercase()
}

#[derive(Default)]
pub struct LiveStates {
    known: HashMap<String, bool>,
}

impl LiveStates {
    pub fn state(&self, login: &str) -> LiveState {
        match self.known.get(&login_key(login)) {
            Some(true) => LiveState::Live,
            Some(false) => LiveState::Offline,
            None => LiveState::Unknown,
        }
    }

    pub fn apply(&mut self, requested: &[String], result: Option<&[(String, bool)]>) -> Vec<String> {
        let Some(result) = result else { return Vec::new() };
        let returned: HashMap<String, bool> = result.iter().map(|(login, live)| (login_key(login), *live)).collect();
        let mut changed = Vec::new();
        for login in requested {
            let key = login_key(login);
            if key.is_empty() {
                continue;
            }
            let next = returned.get(&key).copied().unwrap_or(false);
            if self.known.insert(key.clone(), next) != Some(next) {
                changed.push(key);
            }
        }
        changed.sort();
        changed.dedup();
        changed
    }
}

pub fn describe(channels: &[String], states: &LiveStates) -> String {
    let single = |channel: &str| {
        let name = login_key(channel);
        match states.state(channel) {
            LiveState::Unknown => format!("Checking if #{name} is live…"),
            LiveState::Live => format!("#{name} is live now"),
            LiveState::Offline => format!("#{name} is offline"),
        }
    };
    if channels.len() <= 1 {
        return channels.first().map(|channel| single(channel)).unwrap_or_else(|| "Checking channel…".into());
    }
    channels
        .iter()
        .map(|channel| {
            let name = login_key(channel);
            match states.state(channel) {
                LiveState::Unknown => format!("#{name}: checking…"),
                LiveState::Live => format!("#{name} is live"),
                LiveState::Offline => format!("#{name} is offline"),
            }
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

pub struct LiveTracker {
    states: LiveStates,
    wanted: HashMap<String, usize>,
    in_flight: bool,
    dirty: bool,
    waking: bool,
    _poll: Task<()>,
}

impl EventEmitter<LiveChanged> for LiveTracker {}

struct GlobalLiveTracker(Entity<LiveTracker>);
impl Global for GlobalLiveTracker {}

pub fn init(cx: &mut App) -> Entity<LiveTracker> {
    let tracker = cx.new(|cx| {
        let poll = cx.spawn(async move |this: WeakEntity<LiveTracker>, cx: &mut AsyncApp| loop {
            cx.background_executor().timer(POLL).await;
            if this.update(cx, |this, cx| this.check(cx)).is_err() {
                break;
            }
        });
        LiveTracker {
            states: LiveStates::default(),
            wanted: HashMap::new(),
            in_flight: false,
            dirty: false,
            waking: false,
            _poll: poll,
        }
    });
    cx.set_global(GlobalLiveTracker(tracker.clone()));
    tracker
}

impl LiveTracker {
    pub fn global(cx: &App) -> Entity<LiveTracker> {
        cx.global::<GlobalLiveTracker>().0.clone()
    }

    pub fn try_global(cx: &App) -> Option<Entity<LiveTracker>> {
        cx.try_global::<GlobalLiveTracker>().map(|g| g.0.clone())
    }

    pub fn state(&self, login: &str) -> LiveState {
        self.states.state(login)
    }

    pub fn describe(&self, channels: &[String]) -> String {
        describe(channels, &self.states)
    }

    pub fn watch(&mut self, channels: &[String], cx: &mut Context<Self>) {
        let mut any = false;
        for channel in channels {
            let key = login_key(channel);
            if key.is_empty() {
                continue;
            }
            *self.wanted.entry(key).or_insert(0) += 1;
            any = true;
        }
        if any {
            self.request_soon(cx);
        }
    }

    pub fn unwatch(&mut self, channels: &[String]) {
        for channel in channels {
            let key = login_key(channel);
            if let Some(count) = self.wanted.get_mut(&key) {
                *count -= 1;
                if *count == 0 {
                    self.wanted.remove(&key);
                }
            }
        }
    }

    fn request_soon(&mut self, cx: &mut Context<Self>) {
        if self.in_flight {
            self.dirty = true;
            return;
        }
        if self.waking {
            return;
        }
        self.waking = true;
        cx.spawn(async move |this: WeakEntity<LiveTracker>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(25)).await;
            this.update(cx, |this, cx| {
                this.waking = false;
                this.check(cx);
            })
            .ok();
        })
        .detach();
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        if self.in_flight {
            self.dirty = true;
            return;
        }
        if self.wanted.is_empty() {
            return;
        }
        self.dirty = false;
        let mut logins: Vec<String> = self.wanted.keys().cloned().collect();
        logins.sort();
        self.in_flight = true;
        cx.spawn(async move |this: WeakEntity<LiveTracker>, cx: &mut AsyncApp| {
            let mut outcomes: Vec<(Vec<String>, Option<Vec<(String, bool)>>)> = Vec::new();
            for chunk in logins.chunks(BATCH) {
                let batch = chunk.to_vec();
                let request = batch.clone();
                let status = runtime::spawn(async move { twitch::gql::live_status(&runtime::http(), &request).await }).await;
                match status {
                    Ok(list) => outcomes.push((batch, Some(list.into_iter().map(|s| (s.login, s.stream.is_some())).collect()))),
                    Err(e) => {
                        log::warn!("chat live status check failed: {e:#}");
                        outcomes.push((batch, None));
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.in_flight = false;
                let mut changed = Vec::new();
                for (batch, result) in &outcomes {
                    changed.extend(this.states.apply(batch, result.as_deref()));
                }
                changed.sort();
                changed.dedup();
                if !changed.is_empty() {
                    cx.emit(LiveChanged { logins: changed });
                }
                if this.dirty {
                    this.dirty = false;
                    this.request_soon(cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn got(items: &[(&str, bool)]) -> Vec<(String, bool)> {
        items.iter().map(|(login, live)| (login.to_string(), *live)).collect()
    }

    #[test]
    fn starts_unknown_and_never_live() {
        let states = LiveStates::default();
        assert_eq!(states.state("xqc"), LiveState::Unknown);
        assert_eq!(describe(&req(&["xqc"]), &states), "Checking if #xqc is live…");
    }

    #[test]
    fn live_and_offline_arrive_from_a_check() {
        let mut states = LiveStates::default();
        let changed = states.apply(&req(&["xqc", "ron"]), Some(&got(&[("xqc", true), ("ron", false)])));
        assert_eq!(changed, ["ron", "xqc"]);
        assert_eq!(states.state("xqc"), LiveState::Live);
        assert_eq!(states.state("ron"), LiveState::Offline);
        assert_eq!(describe(&req(&["xqc"]), &states), "#xqc is live now");
        assert_eq!(describe(&req(&["ron"]), &states), "#ron is offline");
    }

    #[test]
    fn missing_login_in_a_successful_check_is_offline() {
        let mut states = LiveStates::default();
        states.apply(&req(&["ghost"]), Some(&got(&[])));
        assert_eq!(states.state("ghost"), LiveState::Offline);
    }

    #[test]
    fn failed_check_keeps_last_known_state() {
        let mut states = LiveStates::default();
        states.apply(&req(&["xqc", "ron"]), Some(&got(&[("xqc", true), ("ron", false)])));
        let changed = states.apply(&req(&["xqc", "ron", "new"]), None);
        assert!(changed.is_empty());
        assert_eq!(states.state("xqc"), LiveState::Live);
        assert_eq!(states.state("ron"), LiveState::Offline);
        assert_eq!(states.state("new"), LiveState::Unknown);
    }

    #[test]
    fn login_case_differences_are_ignored() {
        let mut states = LiveStates::default();
        let changed = states.apply(&req(&["StreamerA"]), Some(&got(&[("STREAMERA", true)])));
        assert_eq!(changed, ["streamera"]);
        assert_eq!(states.state("streamera"), LiveState::Live);
        assert_eq!(states.state("STREAMERA"), LiveState::Live);
        assert_eq!(states.state("#StreamerA"), LiveState::Live);
        assert!(states.apply(&req(&["STREAMERA"]), Some(&got(&[("streamera", true)]))).is_empty());
    }

    #[test]
    fn only_changed_logins_are_reported() {
        let mut states = LiveStates::default();
        states.apply(&req(&["a", "b"]), Some(&got(&[("a", true), ("b", false)])));
        assert!(states.apply(&req(&["a", "b"]), Some(&got(&[("a", true), ("b", false)]))).is_empty());
        assert_eq!(states.apply(&req(&["a", "b"]), Some(&got(&[("a", false), ("b", false)]))), ["a"]);
    }

    #[test]
    fn combined_hover_text_covers_every_channel() {
        let mut states = LiveStates::default();
        states.apply(&req(&["xqc", "ron", "lirik"]), Some(&got(&[("xqc", true), ("ron", false), ("lirik", true)])));
        assert_eq!(describe(&req(&["xqc", "ron", "lirik"]), &states), "#xqc is live · #ron is offline · #lirik is live");
        let empty = LiveStates::default();
        assert_eq!(describe(&req(&["xqc", "ron"]), &empty), "#xqc: checking… · #ron: checking…");
    }
}
