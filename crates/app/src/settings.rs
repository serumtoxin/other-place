use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub appearance: AppearanceSettings,
    pub chat: ChatSettings,
    pub player: PlayerSettings,
    pub layout: LayoutSettings,
    pub following: FollowingSettings,
    pub notifications: NotificationSettings,
    pub browse: BrowseSettings,
    pub watch_tabs: WatchTabs,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WatchTabs {
    pub tabs: Vec<SavedWatchTab>,
    pub shown: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SavedWatchTab {
    pub streams: Vec<SavedStream>,
    pub active: usize,
    pub spotlight: bool,
    pub main: bool,
    pub split: MultistreamLayout,
}

/// How the tiles of a multi-stream tab are arranged.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MultistreamLayout {
    /// Streams next to each other, left to right.
    #[default]
    SideBySide,
    /// Streams one above the other, top to bottom.
    Stacked,
}

impl MultistreamLayout {
    pub fn flipped(self) -> Self {
        match self {
            Self::SideBySide => Self::Stacked,
            Self::Stacked => Self::SideBySide,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SavedStream {
    pub kind: crate::userdata::HistoryKind,
    pub id: String,
    pub channel_login: String,
    pub channel_name: String,
    pub title: String,
    pub start: f64,
}

impl Default for SavedStream {
    fn default() -> Self {
        Self { kind: crate::userdata::HistoryKind::Stream, id: String::new(), channel_login: String::new(), channel_name: String::new(), title: String::new(), start: 0. }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BrowseSettings {
    pub category_sort: String,
}

impl Default for BrowseSettings {
    fn default() -> Self {
        Self { category_sort: "VIEWER_COUNT".into() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NotificationSettings {
    pub channels: BTreeMap<String, ChannelNotify>,
    pub system: bool,
    pub sound: String,
    pub check_updates: bool,
    pub menu_bar: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self { channels: BTreeMap::new(), system: true, sound: "Glass".into(), check_updates: true, menu_bar: true }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ChannelNotify {
    pub name: String,
    pub live: bool,
    pub game_changes: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FollowingSettings {
    pub sort_by_viewers: bool,
    pub intro_seen: bool,
    pub favorites: Vec<String>,
    pub folders: Vec<FollowFolder>,
    pub order: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FollowFolder {
    pub id: u64,
    pub name: String,
    pub channels: Vec<String>,
    pub collapsed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowSection {
    Favorites,
    Folder(u64),
    Rest,
}

impl FollowingSettings {
    fn list_mut(&mut self, section: FollowSection) -> Option<&mut Vec<String>> {
        match section {
            FollowSection::Favorites => Some(&mut self.favorites),
            FollowSection::Rest => Some(&mut self.order),
            FollowSection::Folder(id) => self.folders.iter_mut().find(|f| f.id == id).map(|f| &mut f.channels),
        }
    }

    pub fn section_of(&self, id: &str) -> FollowSection {
        if self.favorites.iter().any(|c| c == id) {
            return FollowSection::Favorites;
        }
        self.folders
            .iter()
            .find(|f| f.channels.iter().any(|c| c == id))
            .map_or(FollowSection::Rest, |f| FollowSection::Folder(f.id))
    }

    fn remove(&mut self, id: &str) {
        self.favorites.retain(|c| c != id);
        self.order.retain(|c| c != id);
        for f in &mut self.folders {
            f.channels.retain(|c| c != id);
        }
    }

    pub fn move_to(&mut self, id: &str, section: FollowSection, before: Option<&str>) {
        if before == Some(id) {
            return;
        }
        self.remove(id);
        if let Some(list) = self.list_mut(section) {
            let at = before.and_then(|b| list.iter().position(|c| c == b)).unwrap_or(list.len());
            list.insert(at, id.to_string());
        } else {
            self.order.push(id.to_string());
        }
    }

    pub fn toggle_favorite(&mut self, id: &str) {
        if self.section_of(id) == FollowSection::Favorites {
            self.move_to(id, FollowSection::Rest, None);
        } else {
            self.move_to(id, FollowSection::Favorites, None);
        }
    }

    pub fn add_folder(&mut self, name: &str) -> u64 {
        let id = self.folders.iter().map(|f| f.id).max().unwrap_or(0) + 1;
        self.folders.push(FollowFolder { id, name: name.to_string(), channels: Vec::new(), collapsed: false });
        id
    }

    pub fn delete_folder(&mut self, id: u64) {
        if let Some(i) = self.folders.iter().position(|f| f.id == id) {
            let f = self.folders.remove(i);
            self.order.extend(f.channels);
        }
    }

    pub fn rank(&self, id: &str) -> (usize, usize) {
        let pos = |l: &[String]| l.iter().position(|c| c == id).unwrap_or(usize::MAX);
        match self.section_of(id) {
            FollowSection::Favorites => (0, pos(&self.favorites)),
            FollowSection::Folder(fid) => {
                let i = self.folders.iter().position(|f| f.id == fid).unwrap_or(0);
                (1 + i, pos(&self.folders[i].channels))
            }
            FollowSection::Rest => (usize::MAX, pos(&self.order)),
        }
    }

    pub fn folder_mut(&mut self, id: u64) -> Option<&mut FollowFolder> {
        self.folders.iter_mut().find(|f| f.id == id)
    }

    pub fn arrange(&self, section: FollowSection, ids: &mut Vec<String>, viewers: &dyn Fn(&str) -> u64) {
        let list: &[String] = match section {
            FollowSection::Favorites => &self.favorites,
            FollowSection::Rest => &self.order,
            FollowSection::Folder(id) => self.folders.iter().find(|f| f.id == id).map_or(&[], |f| &f.channels),
        };
        let rank = |id: &str| list.iter().position(|c| c == id);
        ids.sort_by(|a, b| match (rank(a), rank(b)) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => viewers(b).cmp(&viewers(a)),
        });
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: AppearanceSettings::default(),
            chat: ChatSettings::default(),
            player: PlayerSettings::default(),
            layout: LayoutSettings::default(),
            following: FollowingSettings::default(),
            notifications: NotificationSettings::default(),
            browse: BrowseSettings::default(),
            watch_tabs: WatchTabs::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppearanceSettings {
    pub color_mode: String,
    pub theme_modes: BTreeMap<String, String>,
    pub theme: String,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self { color_mode: "system".into(), theme_modes: BTreeMap::new(), theme: "ink".into() }
    }
}

impl AppearanceSettings {
    pub fn mode_for(&self, theme: &str) -> crate::theme::ColorMode {
        crate::theme::ColorMode::from_id(self.theme_modes.get(theme).unwrap_or(&self.color_mode))
    }

    pub fn mode(&self) -> crate::theme::ColorMode {
        self.mode_for(&self.theme)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ChatSettings {
    pub font_family: String,
    pub font_size: f32,
    pub emote_scale: f32,
    pub show_timestamps: bool,
    pub timestamp_24h: bool,
    pub show_badges: bool,
    pub hidden_badges: BTreeSet<String>,
    pub seventv_emotes: bool,
    pub bttv_emotes: bool,
    pub ffz_emotes: bool,
    pub animated_emotes: bool,
    pub autocomplete: bool,
    pub autocomplete_min_chars: usize,
    pub max_messages: usize,
    pub load_recent_messages: bool,
    pub alternate_background: bool,
    pub highlight_mentions: bool,
    pub show_deleted_messages: bool,
    pub width: f32,
    pub height: Option<f32>,
    pub tabs: Vec<ChatTab>,
    pub follow_focused_stream: bool,
    pub combine_multistream_chat: bool,
    pub follow_watch_tab: bool,
    pub reuse_open_chats: bool,
    pub favorite_emotes: Vec<twitch::emotes::Emote>,
    pub show_unlisted_7tv: bool,
    pub autocomplete_favorites_first: bool,
    pub filters: ChatFilters,
    pub mark_style: MarkStyle,
    pub mention_sound: String,
    pub first_chatter_alert: bool,
    pub first_chatter_sound: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(default)]
pub struct MarkStyle {
    pub tint: bool,
    pub stripe: bool,
    pub label: bool,
    pub name_border: bool,
    pub name_color: bool,
}

impl Default for MarkStyle {
    fn default() -> Self {
        Self { tint: true, stripe: true, label: false, name_border: false, name_color: false }
    }
}

pub const SOUNDS: &[&str] = &["none", "Ping", "Glass", "Pop", "Tink", "Hero", "Funk", "Submarine", "Purr", "Bottle", "Morse"];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ChatFilters {
    pub blocked_phrases: Vec<String>,
}

impl ChatFilters {
    pub fn hides(&self, _login: &str, text: &str) -> bool {
        if self.blocked_phrases.is_empty() {
            return false;
        }
        let text = text.to_lowercase();
        self.blocked_phrases.iter().any(|p| !p.trim().is_empty() && text.contains(&p.trim().to_lowercase()))
    }

}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ChatTab {
    pub id: u64,
    pub channels: Vec<String>,
    pub name: Option<String>,
}

impl ChatTab {
    pub fn label(&self) -> String {
        self.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| self.channels.join(" + "))
    }
}

impl Default for ChatSettings {
    fn default() -> Self {
        Self {
            font_family: String::new(),
            font_size: 13.0,
            emote_scale: 1.0,
            show_timestamps: true,
            timestamp_24h: true,
            show_badges: true,
            hidden_badges: BTreeSet::new(),
            seventv_emotes: true,
            bttv_emotes: true,
            ffz_emotes: true,
            animated_emotes: true,
            autocomplete: true,
            autocomplete_min_chars: 2,
            max_messages: 250,
            load_recent_messages: true,
            alternate_background: true,
            highlight_mentions: true,
            show_deleted_messages: true,
            width: 340.0,
            height: None,
            tabs: Vec::new(),
            follow_focused_stream: true,
            combine_multistream_chat: false,
            follow_watch_tab: true,
            reuse_open_chats: true,
            favorite_emotes: Vec::new(),
            autocomplete_favorites_first: true,
            show_unlisted_7tv: false,
            filters: ChatFilters::default(),
            mark_style: MarkStyle::default(),
            mention_sound: "Ping".into(),
            first_chatter_alert: true,
            first_chatter_sound: "Pop".into(),
        }
    }
}

pub struct BadgeGroup {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub twitch_sets: &'static [&'static str],
}

pub const BADGE_GROUPS: &[BadgeGroup] = &[
    BadgeGroup { key: "twitch:broadcaster", label: "Broadcaster", description: "Twitch", twitch_sets: &["broadcaster"] },
    BadgeGroup { key: "twitch:moderator", label: "Moderator", description: "Twitch", twitch_sets: &["moderator", "lead_moderator"] },
    BadgeGroup { key: "twitch:staff", label: "Staff / Admin", description: "Twitch", twitch_sets: &["staff", "admin", "global_mod"] },
    BadgeGroup { key: "twitch:vip", label: "VIP", description: "Twitch", twitch_sets: &["vip"] },
    BadgeGroup { key: "twitch:subscriber", label: "Subscriber / Founder", description: "Twitch", twitch_sets: &["subscriber", "founder"] },
    BadgeGroup { key: "twitch:bits", label: "Bits / Cheers", description: "Twitch", twitch_sets: &["bits", "bits-leader", "bits-charity"] },
    BadgeGroup { key: "twitch:gifter", label: "Sub gifter", description: "Twitch", twitch_sets: &["sub-gifter", "sub-gift-leader"] },
    BadgeGroup { key: "twitch:predictions", label: "Predictions", description: "Twitch", twitch_sets: &["predictions"] },
    BadgeGroup { key: "twitch:partner", label: "Verified / Partner", description: "Twitch", twitch_sets: &["partner", "ambassador"] },
    BadgeGroup { key: "twitch:prime", label: "Prime / Turbo", description: "Twitch", twitch_sets: &["premium", "turbo"] },
    BadgeGroup { key: "twitch:other", label: "Other Twitch badges", description: "Events, game badges, etc.", twitch_sets: &[] },
    BadgeGroup { key: "provider:7tv", label: "7TV", description: "7TV cosmetic badges", twitch_sets: &[] },
    BadgeGroup { key: "provider:ffz", label: "FrankerFaceZ", description: "FFZ supporter/bot badges", twitch_sets: &[] },
    BadgeGroup { key: "provider:bttv", label: "BetterTTV", description: "BTTV badges", twitch_sets: &[] },
    BadgeGroup { key: "provider:chatterino", label: "Chatterino", description: "Chatterino badges", twitch_sets: &[] },
];

pub fn twitch_badge_group(set_id: &str) -> &'static str {
    BADGE_GROUPS
        .iter()
        .find(|g| g.twitch_sets.contains(&set_id))
        .map(|g| g.key)
        .unwrap_or("twitch:other")
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PlayerSettings {
    pub volume: f32,
    pub muted: bool,
    pub adblock: bool,
    pub low_latency: bool,
    pub quality: Option<String>,
    pub show_stats: bool,
    #[serde(skip_serializing)]
    pub web_token: String,
    pub normalize: String,
    pub tv_static_sound: bool,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            volume: 0.8,
            muted: false,
            adblock: false,
            low_latency: true,
            quality: None,
            show_stats: false,
            web_token: String::new(),
            normalize: "off".into(),
            tv_static_sound: true,
        }
    }
}

/// Where the docked chat panel sits relative to the main content.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChatPosition {
    /// Docked to the right of the video/content.
    #[default]
    Side,
    /// Docked below the video/content (vertical layout).
    Bottom,
    /// Automatically moves below when the window is narrow or tall.
    Auto,
}

impl ChatPosition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Side => "side",
            Self::Bottom => "bottom",
            Self::Auto => "auto",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "bottom" => Self::Bottom,
            "auto" => Self::Auto,
            _ => Self::Side,
        }
    }

    pub fn is_vertical(self, width: f32, height: f32) -> bool {
        match self {
            Self::Side => false,
            Self::Bottom => true,
            Self::Auto => height >= 600.0 && (width < height * 1.05 || width < 860.0),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LayoutSettings {
    pub sidebar_collapsed: bool,
    pub sidebar_hidden: bool,
    pub chat_visible: bool,
    pub chat_position: ChatPosition,
    pub overlay_chat_theater: bool,
    pub overlay_chat_fullscreen: bool,
    pub overlay_rect: [f32; 4],
    pub overlay_opacity: f32,
}

impl LayoutSettings {
    pub fn is_vertical(&self, width: f32, height: f32) -> bool {
        self.chat_position.is_vertical(width, height) || width < crate::root::chat_below_width()
    }
}

impl Default for LayoutSettings {
    fn default() -> Self {
        Self {
            sidebar_collapsed: false,
            sidebar_hidden: false,
            chat_visible: true,
            chat_position: ChatPosition::Side,
            overlay_chat_theater: false,
            overlay_chat_fullscreen: false,
            overlay_rect: [0.72, 0.06, 0.26, 0.6],
            overlay_opacity: 0.55,
        }
    }
}

#[cfg(test)]
mod following_tests {
    use super::*;

    #[test]
    fn move_and_favorite() {
        let mut f = FollowingSettings { order: vec!["a".into(), "b".into(), "c".into()], ..Default::default() };
        f.move_to("c", FollowSection::Rest, Some("a"));
        assert_eq!(f.order, ["c", "a", "b"]);
        f.toggle_favorite("a");
        assert_eq!(f.favorites, ["a"]);
        assert_eq!(f.order, ["c", "b"]);
        let id = f.add_folder("x");
        f.move_to("b", FollowSection::Folder(id), None);
        assert_eq!(f.section_of("b"), FollowSection::Folder(id));
        f.delete_folder(id);
        assert_eq!(f.order, ["c", "b"]);
        f.toggle_favorite("a");
        assert_eq!(f.section_of("a"), FollowSection::Rest);
        f.move_to("c", FollowSection::Rest, Some("c"));
        assert_eq!(f.order, ["c", "b", "a"]);
    }
}

#[cfg(test)]
mod watch_tab_tests {
    use super::*;

    #[test]
    fn appearance_from_0_2_1_and_older_files_loads() {
        let saved: Settings = serde_json::from_str(
            r#"{"appearance":{"color_mode":"dark","theme_modes":{"ink":"dark"},"theme":"ink"}}"#,
        )
        .unwrap();
        assert_eq!(saved.appearance.theme, "ink");
        assert_eq!(saved.appearance.mode().id(), "dark");
        let older: Settings = serde_json::from_str(r#"{"appearance":{"color_mode":"light"}}"#).unwrap();
        assert_eq!(older.appearance.theme, "ink");
        assert_eq!(older.appearance.mode().id(), "light");
        let unknown: Settings =
            serde_json::from_str(r#"{"appearance":{"color_mode":"light","theme":"retired-palette"}}"#).unwrap();
        assert_eq!(crate::theme::known_id(&unknown.appearance.theme), "ink");
    }

    #[test]
    fn old_tabs_restore_as_side_by_side() {
        let tab: SavedWatchTab = serde_json::from_str(r#"{"streams":[],"active":0,"spotlight":false,"main":false}"#).unwrap();
        assert_eq!(tab.split, MultistreamLayout::SideBySide);
        assert_eq!(MultistreamLayout::Stacked.flipped(), MultistreamLayout::SideBySide);
        let stacked: SavedWatchTab = serde_json::from_str(r#"{"split":"stacked"}"#).unwrap();
        assert_eq!(stacked.split, MultistreamLayout::Stacked);
    }

    #[test]
    fn chat_position_auto_and_serde() {
        let old: LayoutSettings = serde_json::from_str(r#"{"chat_visible":true}"#).unwrap();
        assert_eq!(old.chat_position, ChatPosition::Side);
        assert!(!ChatPosition::Side.is_vertical(720., 900.));
        assert!(ChatPosition::Bottom.is_vertical(1440., 880.));
        // Half-monitor and portrait windows go vertical in Auto mode.
        assert!(ChatPosition::Auto.is_vertical(720., 875.));
        assert!(ChatPosition::Auto.is_vertical(960., 1040.));
        assert!(ChatPosition::Auto.is_vertical(1080., 1920.));
        // Standard landscape windows stay horizontal in Auto mode.
        assert!(!ChatPosition::Auto.is_vertical(1440., 880.));
        assert!(!ChatPosition::Auto.is_vertical(1280., 720.));
        // Short windows don't crush vertically.
        assert!(!ChatPosition::Auto.is_vertical(800., 520.));
    }
}
