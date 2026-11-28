use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::helix::BadgeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub enum BadgeProvider {
    Twitch,
    SevenTv,
    Ffz,
    Bttv,
    Chatterino,
    Channel,
}

impl BadgeProvider {
    pub fn label(&self) -> &'static str {
        match self {
            BadgeProvider::Twitch => "Twitch",
            BadgeProvider::SevenTv => "7TV",
            BadgeProvider::Ffz => "FrankerFaceZ",
            BadgeProvider::Bttv => "BetterTTV",
            BadgeProvider::Chatterino => "Chatterino",
            BadgeProvider::Channel => "Chat origin",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Badge {
    pub provider: BadgeProvider,
    pub key: String,
    pub title: String,
    pub url: String,
    pub background: Option<String>,
}

pub type TwitchBadgeMap = HashMap<(String, String), Arc<Badge>>;

pub fn twitch_badge_map(sets: &[BadgeSet]) -> TwitchBadgeMap {
    let mut map = HashMap::new();
    for set in sets {
        for v in &set.versions {
            map.insert(
                (set.set_id.clone(), v.id.clone()),
                Arc::new(Badge {
                    provider: BadgeProvider::Twitch,
                    key: set.set_id.clone(),
                    title: if v.title.is_empty() { set.set_id.clone() } else { v.title.clone() },
                    url: v.image_url_2x.clone(),
                    background: None,
                }),
            );
        }
    }
    map
}

#[derive(Clone, Debug, Default)]
pub struct UserBadgeMap {
    badges: Vec<Arc<Badge>>,
    by_id: Vec<(u32, u32)>,
    other: HashMap<String, Vec<u32>>,
}

impl UserBadgeMap {
    pub fn get<'a>(&'a self, user_id: &str) -> impl Iterator<Item = &'a Arc<Badge>> + 'a {
        let (nums, other): (&[(u32, u32)], &[u32]) = match numeric_id(user_id) {
            Some(n) => {
                let start = self.by_id.partition_point(|e| e.0 < n);
                let len = self.by_id[start..].partition_point(|e| e.0 == n);
                (&self.by_id[start..start + len], &[])
            }
            None => (&[], self.other.get(user_id).map_or(&[][..], Vec::as_slice)),
        };
        nums.iter().map(|e| e.1).chain(other.iter().copied()).map(move |i| &self.badges[i as usize])
    }

    pub fn len(&self) -> usize {
        let numeric = self.by_id.chunk_by(|a, b| a.0 == b.0).count();
        numeric + self.other.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty() && self.other.is_empty()
    }

    fn add_badge(&mut self, badge: Arc<Badge>) -> u32 {
        self.badges.push(badge);
        (self.badges.len() - 1) as u32
    }

    fn give(&mut self, user_id: &str, badge: u32) {
        match numeric_id(user_id) {
            Some(n) => self.by_id.push((n, badge)),
            None => self.other.entry(user_id.to_string()).or_default().push(badge),
        }
    }

    fn finish(mut self) -> Self {
        self.by_id.sort_by_key(|e| e.0);
        self.by_id.shrink_to_fit();
        self.badges.shrink_to_fit();
        self
    }
}

fn numeric_id(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    s.parse().ok()
}

pub async fn ffz_badges(http: &reqwest::Client) -> Result<UserBadgeMap> {
    let v: Value = http
        .get("https://api.frankerfacez.com/v1/badges/ids")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = UserBadgeMap::default();
    let mut defs: HashMap<String, u32> = HashMap::new();
    for b in v["badges"].as_array().into_iter().flatten() {
        let Some(id) = b["id"].as_u64() else { continue };
        let url = b["urls"]["2"].as_str().or(b["image"].as_str()).unwrap_or_default();
        let index = out.add_badge(Arc::new(Badge {
            provider: BadgeProvider::Ffz,
            key: b["name"].as_str().unwrap_or("ffz").to_string(),
            title: b["title"].as_str().unwrap_or("FFZ").to_string(),
            url: url.to_string(),
            background: b["color"].as_str().map(|s| s.to_string()),
        }));
        defs.insert(id.to_string(), index);
    }
    if let Some(users) = v["users"].as_object() {
        for (badge_id, ids) in users {
            let Some(&def) = defs.get(badge_id) else { continue };
            for uid in ids.as_array().into_iter().flatten() {
                match uid {
                    Value::Number(n) => out.give(&n.to_string(), def),
                    Value::String(s) => out.give(s, def),
                    _ => continue,
                }
            }
        }
    }
    Ok(out.finish())
}

pub async fn bttv_badges(http: &reqwest::Client) -> Result<UserBadgeMap> {
    let v: Value = http
        .get("https://api.betterttv.net/3/cached/badges/twitch")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = UserBadgeMap::default();
    for b in v.as_array().into_iter().flatten() {
        let (Some(uid), Some(url)) = (b["providerId"].as_str(), b["badge"]["svg"].as_str()) else {
            continue;
        };
        let index = out.add_badge(Arc::new(Badge {
            provider: BadgeProvider::Bttv,
            key: "bttv".into(),
            title: b["badge"]["description"].as_str().unwrap_or("BTTV").to_string(),
            url: url.to_string(),
            background: None,
        }));
        out.give(uid, index);
    }
    Ok(out.finish())
}

pub async fn chatterino_badges(http: &reqwest::Client) -> Result<UserBadgeMap> {
    let v: Value = http
        .get("https://api.chatterino.com/badges")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = UserBadgeMap::default();
    for b in v["badges"].as_array().into_iter().flatten() {
        let url = b["image2"].as_str().or(b["image1"].as_str()).unwrap_or_default();
        let index = out.add_badge(Arc::new(Badge {
            provider: BadgeProvider::Chatterino,
            key: "chatterino".into(),
            title: b["tooltip"].as_str().unwrap_or("Chatterino").to_string(),
            url: url.to_string(),
            background: None,
        }));
        for uid in b["users"].as_array().into_iter().flatten() {
            if let Some(uid) = uid.as_str() {
                out.give(uid, index);
            }
        }
    }
    Ok(out.finish())
}

#[derive(Clone, Debug)]
pub enum SevenTvEvent {
    UserBadge { twitch_user_id: String, badge: Arc<Badge> },
    RemoveUserBadge { twitch_user_id: String },
}

enum SevenTvCommand {
    Subscribe(String),
    Unsubscribe(String),
}

#[derive(Clone)]
pub struct SevenTvEvents {
    tx: mpsc::UnboundedSender<SevenTvCommand>,
}

impl SevenTvEvents {
    pub fn start(rt: &tokio::runtime::Handle) -> (Self, mpsc::UnboundedReceiver<SevenTvEvent>) {
        let (tx, rx) = mpsc::unbounded();
        let (ev_tx, ev_rx) = mpsc::unbounded();
        rt.spawn(seventv_loop(rx, ev_tx));
        (Self { tx }, ev_rx)
    }

    pub fn subscribe_channel(&self, twitch_channel_id: &str) {
        let _ = self.tx.unbounded_send(SevenTvCommand::Subscribe(twitch_channel_id.to_string()));
    }

    pub fn unsubscribe_channel(&self, twitch_channel_id: &str) {
        let _ = self.tx.unbounded_send(SevenTvCommand::Unsubscribe(twitch_channel_id.to_string()));
    }
}

async fn seventv_loop(
    mut cmds: mpsc::UnboundedReceiver<SevenTvCommand>,
    events: mpsc::UnboundedSender<SevenTvEvent>,
) {
    let mut channels: Vec<String> = Vec::new();
    let mut badge_defs: HashMap<String, Arc<Badge>> = HashMap::new();
    let mut pending: Vec<(String, String)> = Vec::new();
    loop {
        let result = seventv_session(&mut cmds, &events, &mut channels, &mut badge_defs, &mut pending).await;
        match result {
            Ok(true) => return,
            Ok(false) => {}
            Err(e) => log::debug!("7tv events: {e:#}"),
        }
        if events.is_closed() {
            return;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

fn subscribe_msgs(channel: &str, op: u8) -> Vec<String> {
    ["entitlement.create", "entitlement.delete", "cosmetic.create"]
        .iter()
        .map(|t| {
            let condition = json!({"ctx": "channel", "platform": "TWITCH", "id": channel});
            json!({"op": op, "d": {"type": t, "condition": condition}}).to_string()
        })
        .collect()
}

async fn seventv_session(
    cmds: &mut mpsc::UnboundedReceiver<SevenTvCommand>,
    events: &mpsc::UnboundedSender<SevenTvEvent>,
    channels: &mut Vec<String>,
    badge_defs: &mut HashMap<String, Arc<Badge>>,
    pending: &mut Vec<(String, String)>,
) -> Result<bool> {
    let (ws, _) = tokio_tungstenite::connect_async("wss://events.7tv.io/v3").await?;
    let (mut sink, mut stream) = ws.split();
    for c in channels.iter() {
        for m in subscribe_msgs(c, 35) {
            sink.send(WsMessage::text(m)).await?;
        }
    }
    let mut heartbeat = Duration::from_secs(45);
    let mut last_msg = tokio::time::Instant::now();
    let mut check = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            _ = check.tick() => {
                if last_msg.elapsed() > heartbeat * 3 {
                    anyhow::bail!("heartbeat timeout");
                }
            }
            cmd = cmds.next() => {
                match cmd {
                    None => return Ok(true),
                    Some(SevenTvCommand::Subscribe(c)) => {
                        if !channels.contains(&c) {
                            for m in subscribe_msgs(&c, 35) {
                                sink.send(WsMessage::text(m)).await?;
                            }
                            channels.push(c);
                        }
                    }
                    Some(SevenTvCommand::Unsubscribe(c)) => {
                        if let Some(i) = channels.iter().position(|x| *x == c) {
                            channels.remove(i);
                            for m in subscribe_msgs(&c, 36) {
                                sink.send(WsMessage::text(m)).await?;
                            }
                        }
                    }
                }
            }
            frame = stream.next() => {
                let Some(frame) = frame else { anyhow::bail!("closed") };
                last_msg = tokio::time::Instant::now();
                let WsMessage::Text(text) = frame? else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                match v["op"].as_u64() {
                    Some(1) => {
                        if let Some(ms) = v["d"]["heartbeat_interval"].as_u64() {
                            heartbeat = Duration::from_millis(ms);
                        }
                    }
                    Some(0) => handle_dispatch(&v["d"], events, badge_defs, pending),
                    Some(4) => return Ok(false),
                    _ => {}
                }
            }
        }
    }
}

fn handle_dispatch(
    d: &Value,
    events: &mpsc::UnboundedSender<SevenTvEvent>,
    badge_defs: &mut HashMap<String, Arc<Badge>>,
    pending: &mut Vec<(String, String)>,
) {
    let kind = d["type"].as_str().unwrap_or_default();
    let body = &d["body"];
    match kind {
        "cosmetic.create" => {
            let obj = &body["object"];
            if obj["kind"].as_str() != Some("BADGE") {
                return;
            }
            let data = &obj["data"];
            let Some(id) = data["id"].as_str().or(obj["id"].as_str()) else { return };
            let host = data["host"]["url"].as_str().unwrap_or_default();
            let badge = Arc::new(Badge {
                provider: BadgeProvider::SevenTv,
                key: "7tv".into(),
                title: data["tooltip"].as_str().or(data["name"].as_str()).unwrap_or("7TV").to_string(),
                url: format!("https:{host}/2x.webp"),
                background: None,
            });
            badge_defs.insert(id.to_string(), badge.clone());
            pending.retain(|(uid, bid)| {
                if bid == id {
                    let _ = events.unbounded_send(SevenTvEvent::UserBadge {
                        twitch_user_id: uid.clone(),
                        badge: badge.clone(),
                    });
                    false
                } else {
                    true
                }
            });
        }
        "entitlement.create" | "entitlement.delete" => {
            let obj = &body["object"];
            if obj["kind"].as_str() != Some("BADGE") {
                return;
            }
            let Some(badge_id) = obj["ref_id"].as_str() else { return };
            let twitch_ids: Vec<String> = obj["user"]["connections"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["platform"].as_str() == Some("TWITCH"))
                .filter_map(|c| c["id"].as_str().map(|s| s.to_string()))
                .collect();
            for uid in twitch_ids {
                if kind == "entitlement.delete" {
                    let _ = events.unbounded_send(SevenTvEvent::RemoveUserBadge { twitch_user_id: uid });
                } else if let Some(b) = badge_defs.get(badge_id) {
                    let _ = events.unbounded_send(SevenTvEvent::UserBadge {
                        twitch_user_id: uid,
                        badge: b.clone(),
                    });
                } else {
                    pending.push((uid, badge_id.to_string()));
                    if pending.len() > 5000 {
                        pending.drain(..1000);
                    }
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn badge(title: &str) -> Arc<Badge> {
        Arc::new(Badge {
            provider: BadgeProvider::Ffz,
            key: "ffz".into(),
            title: title.into(),
            url: String::new(),
            background: None,
        })
    }

    fn titles(map: &UserBadgeMap, uid: &str) -> Vec<String> {
        map.get(uid).map(|b| b.title.clone()).collect()
    }

    #[test]
    fn user_badge_lookup() {
        let mut map = UserBadgeMap::default();
        let a = map.add_badge(badge("a"));
        let b = map.add_badge(badge("b"));
        let c = map.add_badge(badge("c"));
        map.give("500", b);
        map.give("12", c);
        map.give("500", a);
        map.give("4294967296", a);
        map.give("0500", c);
        map.give("500", c);
        let map = map.finish();

        assert_eq!(titles(&map, "500"), ["b", "a", "c"]);
        assert_eq!(titles(&map, "12"), ["c"]);
        assert_eq!(titles(&map, "4294967296"), ["a"]);
        assert_eq!(titles(&map, "0500"), ["c"]);
        assert!(titles(&map, "13").is_empty());
        assert!(titles(&map, "").is_empty());
        assert!(titles(&map, "nobody").is_empty());
        assert_eq!(map.len(), 4);
    }
}
