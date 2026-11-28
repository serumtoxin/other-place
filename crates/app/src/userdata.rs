use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum UserTag {
    Friend,
    Known,
    Watch,
}

impl UserTag {
    pub const ALL: [UserTag; 3] = [UserTag::Friend, UserTag::Known, UserTag::Watch];

    pub fn label(&self) -> &'static str {
        match self {
            UserTag::Friend => "Friend",
            UserTag::Known => "Known",
            UserTag::Watch => "Watch",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UserMark {
    pub login: String,
    pub display_name: String,
    pub tag: Option<UserTag>,
    pub note: String,
}

impl UserMark {
    pub fn is_empty(&self) -> bool {
        self.tag.is_none() && self.note.trim().is_empty()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UserMarks {
    pub users: HashMap<String, UserMark>,
}

impl UserMarks {
    pub fn key(user_id: &str, login: &str) -> String {
        if user_id.is_empty() {
            format!("login:{}", login.to_lowercase())
        } else {
            user_id.to_string()
        }
    }

    pub fn get(&self, user_id: &str, login: &str) -> Option<&UserMark> {
        self.users
            .get(&Self::key(user_id, login))
            .or_else(|| self.users.get(&format!("login:{}", login.to_lowercase())))
    }

    pub fn update(&mut self, user_id: &str, login: &str, display_name: &str, f: impl FnOnce(&mut UserMark)) {
        let key = Self::key(user_id, login);
        let mark = self.users.entry(key.clone()).or_default();
        mark.login = login.to_lowercase();
        mark.display_name = display_name.to_string();
        f(mark);
        if mark.is_empty() {
            self.users.remove(&key);
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum HistoryKind {
    Stream,
    Vod,
    Clip,
}

impl HistoryKind {
    pub fn label(&self) -> &'static str {
        match self {
            HistoryKind::Stream => "Streams",
            HistoryKind::Vod => "VODs",
            HistoryKind::Clip => "Clips",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct HistoryEntry {
    pub kind: HistoryKind,
    pub id: String,
    pub channel_login: String,
    pub channel_name: String,
    pub title: String,
    pub thumbnail: String,
    #[serde(default)]
    pub game: String,
    pub watched_at: i64,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub watched_until: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Snippet {
    pub id: String,
    pub channel: String,
    pub login: String,
    pub display_name: String,
    #[serde(default)]
    pub color: Option<String>,
    pub text: String,
    pub sent_at_ms: i64,
    pub saved_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct History {
    pub entries: Vec<HistoryEntry>,
    #[serde(alias = "bookmarks")]
    pub snippets: Vec<Snippet>,
    pub vod_bookmarks: Vec<VodBookmark>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VodBookmark {
    pub id: i64,
    pub vod_id: String,
    pub channel_login: String,
    pub channel_name: String,
    pub title: String,
    pub thumbnail: String,
    pub time: f64,
    pub note: String,
    pub created_at: i64,
}

impl VodBookmark {
    pub fn url(&self) -> String {
        let t = self.time as u64;
        format!("https://www.twitch.tv/videos/{}?t={}h{}m{}s", self.vod_id, t / 3600, t / 60 % 60, t % 60)
    }
}

const MAX_PER_KIND: usize = 500;

impl History {
    pub fn record(&mut self, entry: HistoryEntry) {
        let existing = self
            .entries
            .iter()
            .position(|e| e.kind == entry.kind && e.id == entry.id);
        let mut entry = entry;
        if let Some(i) = existing {
            let old = self.entries.remove(i);
            if entry.position == 0.0 {
                entry.position = old.position;
            }
            if entry.thumbnail.is_empty() {
                entry.thumbnail = old.thumbnail;
            }
            if entry.watched_until.is_none() {
                entry.watched_until = old.watched_until;
            }
        }
        self.entries.insert(0, entry);
        let kind = self.entries[0].kind;
        let count = self.entries.iter().filter(|e| e.kind == kind).count();
        if count > MAX_PER_KIND {
            if let Some(i) = self.entries.iter().rposition(|e| e.kind == kind) {
                self.entries.remove(i);
            }
        }
    }

    pub fn update_position(&mut self, kind: HistoryKind, id: &str, position: f64, duration: Option<f64>) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.kind == kind && e.id == id) {
            e.position = position;
            if duration.is_some() {
                e.duration = duration;
            }
        }
    }

    pub fn position(&self, kind: HistoryKind, id: &str) -> Option<f64> {
        self.entries
            .iter()
            .find(|e| e.kind == kind && e.id == id)
            .map(|e| e.position)
            .filter(|p| *p > 5.0)
    }

    pub fn watched_until(&self, vod_id: &str) -> Option<f64> {
        self.entries.iter().find(|e| e.kind == HistoryKind::Vod && e.id == vod_id).and_then(|e| e.watched_until)
    }

    pub fn remove(&mut self, kind: HistoryKind, id: &str) {
        self.entries.retain(|e| !(e.kind == kind && e.id == id));
    }

    pub fn clear(&mut self, kind: HistoryKind) {
        self.entries.retain(|e| e.kind != kind);
    }
}
