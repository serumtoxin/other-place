//! Ad blocking, ported from the "vaft" script in pixeltris/TwitchAdSolutions
//! (MIT License, Copyright (c) 2020-present TwitchAdSolutions Contributors;
//! the full text is in `THIRD-PARTY.md`).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::access::{self, AccessToken, TokenError};
use crate::hls::{self, Variant};

pub const AD_SIGNIFIERS: &[&str] = &[
    "stitched-ad",
    "EXT-X-CUE-OUT",
    "twitch-stitched",
    "EXT-X-DATERANGE:CLASS=\"twitch-maf-ad\"",
    "EXT-X-DATERANGE:CLASS=\"twitch-trigger\"",
];
pub const BACKUP_PLAYER_TYPES: [&str; 4] = ["site", "popout", "mobile_web", "embed"];
pub const FALLBACK_PLAYER_TYPE: &str = "autoplay";
pub const FORCE_ACCESS_TOKEN_PLAYER_TYPE: &str = "embed";

const WHOLE_BREAK_SESSION_TYPES: [&str; 2] = ["autoplay", "picture-by-picture"];
const BACKUP_SESSION_MAX_AD_AGE: Duration = Duration::from_secs(60);
const FRESH_PROBE_INTERVAL: Duration = Duration::from_secs(15);
const COLD_START_WINDOW: Duration = Duration::from_secs(90);
const FAILED_BACKUP_LOCKOUT: Duration = Duration::from_secs(5);
const ARCHIVE_RETRY_COOLDOWN: Duration = Duration::from_secs(120);
const AD_END_MAX_WAIT: Duration = Duration::from_secs(12);
const SIGNED_OUT_FAILURE_LIMIT: u32 = 3;
const MAIN_LIVE_MARKER_MIN_LIVE: usize = 4;
const BACKUP_LIVE_MARKER_MIN_LIVE: usize = 2;
const CLEAN_POLLS_TO_END_BREAK: u32 = 3;
const ARCHIVE_WINDOW_SEGMENTS: usize = 2;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdStatus {
    pub showing_ad: bool,
    pub is_midroll: bool,
    pub backup_player_type: Option<String>,
    pub stripping_segments: bool,
    pub stripped_segments: u32,
    pub all_backups_ad_laden: bool,
    pub using_archive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackupCandidate {
    pub raw: &'static str,
    pub player_type: &'static str,
    pub platform: &'static str,
    pub has_platform_suffix: bool,
}

pub fn parse_backup_candidate(candidate: &'static str) -> BackupCandidate {
    if let Some((prefix, suffix)) = candidate.rsplit_once('-') {
        if !prefix.is_empty() {
            let platform = match suffix.to_ascii_lowercase().as_str() {
                "ps4" => Some("ps4"),
                "ps5" => Some("ps5"),
                "android" => Some("android"),
                "ios" => Some("ios"),
                "web" => Some("web"),
                _ => None,
            };
            if let Some(platform) = platform {
                return BackupCandidate {
                    raw: candidate,
                    player_type: prefix,
                    platform,
                    has_platform_suffix: true,
                };
            }
        }
    }
    BackupCandidate {
        raw: candidate,
        player_type: candidate,
        platform: if candidate == "autoplay" { "android" } else { "web" },
        has_platform_suffix: false,
    }
}

#[derive(Clone, Debug)]
struct TargetVariant {
    resolution: String,
    frame_rate: Option<f32>,
    group: String,
    codecs: String,
}

#[derive(Default)]
struct BackupSessionCache {
    masters: HashMap<&'static str, String>,
    ad_since: HashMap<&'static str, Instant>,
    replaced_at: HashMap<&'static str, Instant>,
}

enum MasterFetchResult {
    Ok(String),
    Unusable(String),
    Transient(String),
}

trait BackupFetcher {
    fn fetch_master(
        &mut self,
        channel: &str,
        usher_params: &[(String, String)],
        device_id: Option<&str>,
        candidate: BackupCandidate,
        auth: &[access::PlaybackAuth],
        signed_out: bool,
    ) -> MasterFetchResult;

    fn fetch_media(&mut self, url: &str) -> Option<String>;

    /// Fetches the channel's currently `RECORDING` archive VOD master playlist
    /// and returns `(master_url, master_text)` when available.
    fn fetch_archive_master(
        &mut self,
        channel: &str,
        usher_params: &[(String, String)],
        device_id: &str,
        auth: &[access::PlaybackAuth],
    ) -> Option<(String, String)>;
}

struct ReqwestFetcher<'a> {
    client: &'a reqwest::blocking::Client,
}

impl BackupFetcher for ReqwestFetcher<'_> {
    fn fetch_master(
        &mut self,
        channel: &str,
        usher_params: &[(String, String)],
        device_id: Option<&str>,
        candidate: BackupCandidate,
        auth: &[access::PlaybackAuth],
        signed_out: bool,
    ) -> MasterFetchResult {
        let auth_slice = if signed_out { &[] } else { auth };
        let token: AccessToken = match access::fetch_backup_access_token(
            self.client,
            device_id,
            channel,
            candidate.player_type,
            candidate.platform,
            auth_slice,
        ) {
            Ok(t) => t,
            Err(TokenError::MissingToken) => {
                return MasterFetchResult::Unusable(format!("no token for {}", candidate.raw));
            }
            Err(TokenError::Http(code)) => {
                return MasterFetchResult::Transient(format!("token HTTP {code} for {}", candidate.raw));
            }
            Err(TokenError::Transport(e)) => {
                return MasterFetchResult::Transient(format!("token error for {}: {e}", candidate.raw));
            }
        };
        let play_session = signed_out.then(access::random_play_session_id);
        let pt_override = candidate.has_platform_suffix.then_some(candidate.player_type);
        let url = access::live_backup_master_url(
            channel,
            usher_params,
            &token,
            play_session.as_deref(),
            pt_override,
        );
        let resp = match self.client.get(url).send() {
            Ok(r) => r,
            Err(e) => return MasterFetchResult::Transient(format!("usher error for {}: {e}", candidate.raw)),
        };
        let status = resp.status();
        if status.is_success() {
            match resp.text() {
                Ok(text) => MasterFetchResult::Ok(text),
                Err(e) => MasterFetchResult::Transient(format!("usher body error for {}: {e}", candidate.raw)),
            }
        } else if status.is_client_error() {
            MasterFetchResult::Unusable(format!("usher HTTP {} for {}", status.as_u16(), candidate.raw))
        } else {
            MasterFetchResult::Transient(format!("usher HTTP {} for {}", status.as_u16(), candidate.raw))
        }
    }

    fn fetch_media(&mut self, url: &str) -> Option<String> {
        self.client
            .get(url)
            .send()
            .ok()
            .filter(|r| r.status().is_success())
            .and_then(|r| r.text().ok())
    }

    fn fetch_archive_master(
        &mut self,
        channel: &str,
        usher_params: &[(String, String)],
        device_id: &str,
        auth: &[access::PlaybackAuth],
    ) -> Option<(String, String)> {
        let vod_id = access::live_recording_archive_id(self.client, channel).ok()??;
        let tok = access::vod_access_token(self.client, device_id, &vod_id, auth).ok()?;
        let url = access::vod_master_url(&vod_id, usher_params, &tok);
        let resp = self.client.get(&url).send().ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let text = resp.text().ok()?;
        Some((url, text))
    }
}

struct FoundBackup {
    player_type: &'static str,
    m3u8: String,
    clean: bool,
    signed_out: bool,
    switched_login: bool,
    committed_after_own_ads: Option<Duration>,
    is_archive: bool,
}

pub struct AdBlocker {
    enabled: bool,
    channel: String,
    usher_params: Vec<(String, String)>,
    device_id: String,
    signed_out_device_id: String,
    auth: Vec<access::PlaybackAuth>,
    target: Option<TargetVariant>,
    created_at: Instant,

    sessions: BackupSessionCache,
    parked_sessions: Option<BackupSessionCache>,
    failed_backups: HashMap<(bool, &'static str), Instant>,

    // Cached live RECORDING archive variant URL (fallback when every live backup carries ads).
    archive_variant_url: Option<String>,
    archive_unavailable_at: Option<Instant>,

    signed_in_backup_fallback: bool,
    signed_out_backup_failures: u32,
    signed_in_backup_mode: bool,
    backup_login_mode_at_break_start: bool,
    backup_login_won_at_once: bool,

    ad_break_started_at: Option<Instant>,
    pending_ad_end_at: Option<Instant>,
    clean_playlist_count: u32,
    last_fresh_probe_at: Option<Instant>,
    last_poll_had_ads: bool,

    active_backup_player_type: Option<&'static str>,
    active_backup_signed_out: Option<bool>,
    active_backup_was_clean: bool,
    pinned_backup_player_type: Option<&'static str>,
    last_break_pbp_won: bool,

    logged_backup_ads: HashSet<&'static str>,
    logged_signed_in_backup_ads: HashSet<&'static str>,
    logged_live_marker_main: bool,
    logged_live_marker_backup: bool,
    logged_login_switch: bool,
    logged_login_kept: bool,
    logged_login_won: bool,

    pub status: AdStatus,
}

impl AdBlocker {
    pub fn new(
        enabled: bool,
        channel: &str,
        usher_params: Vec<(String, String)>,
        device_id: String,
        auth: Vec<access::PlaybackAuth>,
    ) -> Self {
        Self::new_at(enabled, channel, usher_params, device_id, auth, Instant::now())
    }

    fn new_at(
        enabled: bool,
        channel: &str,
        usher_params: Vec<(String, String)>,
        device_id: String,
        auth: Vec<access::PlaybackAuth>,
        now: Instant,
    ) -> Self {
        // When a web_token is configured, signed-in autoplay/pbp/android/ios backups are
        // clean on ~96% of midrolls (vs ~22% signed-out); start signed-in and still try
        // signed-out automatically if signed-in backups carry ads.
        let start_signed_in = !auth.is_empty();
        Self {
            enabled,
            channel: channel.to_string(),
            usher_params,
            device_id,
            signed_out_device_id: access::random_device_id(),
            auth,
            target: None,
            created_at: now,
            sessions: BackupSessionCache::default(),
            parked_sessions: None,
            failed_backups: HashMap::new(),
            archive_variant_url: None,
            archive_unavailable_at: None,
            signed_in_backup_fallback: false,
            signed_out_backup_failures: 0,
            signed_in_backup_mode: start_signed_in,
            backup_login_mode_at_break_start: start_signed_in,
            backup_login_won_at_once: false,
            ad_break_started_at: None,
            pending_ad_end_at: None,
            clean_playlist_count: 0,
            last_fresh_probe_at: None,
            last_poll_had_ads: false,
            active_backup_player_type: None,
            active_backup_signed_out: None,
            active_backup_was_clean: false,
            pinned_backup_player_type: None,
            last_break_pbp_won: false,
            logged_backup_ads: HashSet::new(),
            logged_signed_in_backup_ads: HashSet::new(),
            logged_live_marker_main: false,
            logged_live_marker_backup: false,
            logged_login_switch: false,
            logged_login_kept: false,
            logged_login_won: false,
            status: AdStatus::default(),
        }
    }

    pub fn set_target_variant(&mut self, variant: &Variant) {
        self.target = variant.resolution_string().map(|resolution| TargetVariant {
            resolution,
            frame_rate: variant.frame_rate,
            group: variant.group.clone(),
            codecs: variant.codecs.clone(),
        });
    }

    pub fn serving_main_live(&self) -> bool {
        !self.last_poll_had_ads
    }

    pub fn process(&mut self, client: &reqwest::blocking::Client, text: String) -> String {
        let mut fetcher = ReqwestFetcher { client };
        self.process_with(&mut fetcher, text, Instant::now())
    }

    fn process_with<F: BackupFetcher>(&mut self, fetcher: &mut F, text: String, now: Instant) -> String {
        if !self.enabled {
            self.last_poll_had_ads = false;
            return text;
        }

        let raw_ad_tags = has_ad_tags(&text);
        let mut have_ad_tags = raw_ad_tags;
        let mut ended_by_live_marker = false;
        if raw_ad_tags {
            let (over, trailing) = get_live_marker_ad_over(&text, MAIN_LIVE_MARKER_MIN_LIVE);
            if over {
                have_ad_tags = false;
                ended_by_live_marker = true;
                if !self.logged_live_marker_main {
                    self.logged_live_marker_main = true;
                    log::info!(
                        "main playlist marked live after last ad ({trailing} trailing live segments) — ending break early"
                    );
                }
            }
        }
        if !ended_by_live_marker {
            self.logged_live_marker_main = false;
        }

        if !have_ad_tags {
            self.last_poll_had_ads = false;
            let clean_text = if raw_ad_tags { strip_held_ad_segments(&text) } else { text };
            if self.status.showing_ad {
                let pending_since = *self.pending_ad_end_at.get_or_insert(now);
                self.clean_playlist_count += 1;
                let has_live_segments = clean_text.contains(",live");
                let slow_path_ready = now.saturating_duration_since(pending_since) >= AD_END_MAX_WAIT;
                self.status.all_backups_ad_laden = false;
                self.status.stripping_segments = false;
                self.status.using_archive = false;
                if self.clean_playlist_count >= CLEAN_POLLS_TO_END_BREAK
                    || !has_live_segments
                    || slow_path_ready
                {
                    self.finish_ad_break(now);
                }
            }
            return clean_text;
        }

        self.last_poll_had_ads = true;
        if let Some(pending_since) = self.pending_ad_end_at {
            if now.saturating_duration_since(pending_since) >= AD_END_MAX_WAIT {
                self.pending_ad_end_at = None;
            }
        }
        self.clean_playlist_count = 0;

        self.status.is_midroll = text.contains("\"MIDROLL\"") || text.contains("\"midroll\"");
        if !self.status.showing_ad {
            log::info!(
                "ads detected ({}), looking for an ad-free backup stream",
                if self.status.is_midroll { "midroll" } else { "preroll" }
            );
            self.status.showing_ad = true;
            self.status.all_backups_ad_laden = false;
            self.status.using_archive = false;
            self.ad_break_started_at = Some(now);
            self.backup_login_mode_at_break_start = self.signed_in_backup_mode;
            self.backup_login_won_at_once = false;
        }

        let mut result = text;
        let mut is_archive = false;
        if let Some(found) = self.find_backup(fetcher, now) {
            is_archive = found.is_archive;
            let backup_changed = self.active_backup_player_type != Some(found.player_type)
                || self.active_backup_signed_out != Some(found.signed_out);

            self.active_backup_was_clean = found.clean && !found.is_archive;
            self.status.all_backups_ad_laden = !found.clean;
            self.status.using_archive = found.is_archive;
            self.status.backup_player_type = Some(found.player_type.to_string());

            if found.switched_login && found.clean && !found.is_archive {
                self.backup_login_won_at_once = found.committed_after_own_ads.is_none();
                if !self.logged_login_won {
                    self.logged_login_won = true;
                    let won_kind = if self.signed_in_backup_mode { "signed-in" } else { "signed-out" };
                    if let Some(ad_age) = found.committed_after_own_ads {
                        log::info!(
                            "{won_kind} backup '{}' turned clean after {}s of ads — using for this break only",
                            found.player_type,
                            ad_age.as_secs()
                        );
                    } else {
                        log::info!(
                            "{won_kind} backup '{}' is clean — starting future breaks {won_kind}",
                            found.player_type
                        );
                    }
                }
            }

            if backup_changed {
                self.active_backup_player_type = Some(found.player_type);
                self.active_backup_signed_out = Some(found.signed_out);
                if found.is_archive {
                    log::info!("blocking ads using live archive (360p)");
                } else {
                    let token_note = if found.signed_out { "signed-out" } else { "signed-in" };
                    if found.clean {
                        log::info!(
                            "blocking ads using backup '{}' ({token_note})",
                            found.player_type
                        );
                        let candidate = parse_backup_candidate(found.player_type);
                        if found.player_type != "site-PS4" {
                            self.last_break_pbp_won = found.player_type == "picture-by-picture";
                        }
                        if found.player_type != "autoplay"
                            && found.player_type != "picture-by-picture"
                            && !candidate.has_platform_suffix
                        {
                            self.pinned_backup_player_type = Some(found.player_type);
                        }
                    } else {
                        log::info!(
                            "all backups carry ads — holding on '{}' and stripping ad segments ({token_note})",
                            found.player_type
                        );
                    }
                }
            }
            result = found.m3u8;
        } else {
            self.status.all_backups_ad_laden = true;
            self.status.using_archive = false;
            self.active_backup_was_clean = false;
        }

        if is_archive {
            self.status.stripping_segments = false;
            self.status.stripped_segments = 0;
            return result;
        }
        strip_ad_segments(&result, &mut self.status)
    }

    fn finish_ad_break(&mut self, now: Instant) {
        let dur = self
            .ad_break_started_at
            .map(|s| now.saturating_duration_since(s).as_secs_f32())
            .unwrap_or(0.0);
        log::info!("finished blocking ads ({dur:.1}s)");

        if self.signed_in_backup_mode != self.backup_login_mode_at_break_start
            && !self.backup_login_won_at_once
        {
            self.switch_backup_login();
        }

        let ad_types: Vec<&'static str> = self.sessions.ad_since.keys().copied().collect();
        for pt in ad_types {
            self.sessions.masters.remove(pt);
        }
        self.sessions.ad_since.clear();
        self.sessions.replaced_at.clear();
        self.parked_sessions = None;
        self.failed_backups.clear();
        self.ad_break_started_at = None;
        self.pending_ad_end_at = None;
        self.clean_playlist_count = 0;
        self.active_backup_player_type = None;
        self.active_backup_signed_out = None;
        self.active_backup_was_clean = false;
        self.logged_backup_ads.clear();
        self.logged_signed_in_backup_ads.clear();
        self.logged_live_marker_main = false;
        self.logged_live_marker_backup = false;
        self.logged_login_switch = false;
        self.logged_login_kept = false;
        self.logged_login_won = false;
        self.status = AdStatus::default();
    }

    fn use_signed_out_backup_token(&self) -> bool {
        self.auth.is_empty() || (!self.signed_in_backup_fallback && !self.signed_in_backup_mode)
    }

    fn may_try_other_backup_login(&self) -> bool {
        !self.auth.is_empty() && !self.signed_in_backup_fallback
    }

    fn switch_backup_login(&mut self) -> bool {
        let parked = self.parked_sessions.take().unwrap_or_default();
        let prev = std::mem::replace(&mut self.sessions, parked);
        self.parked_sessions = Some(prev);
        self.signed_in_backup_mode = !self.signed_in_backup_mode;
        self.signed_in_backup_mode
    }

    fn note_signed_out_backup_result(&mut self, usable: bool, reason: &str) -> bool {
        if self.auth.is_empty() || !self.use_signed_out_backup_token() {
            return false;
        }
        if usable {
            self.signed_out_backup_failures = 0;
            return false;
        }
        self.signed_out_backup_failures += 1;
        if self.signed_out_backup_failures < SIGNED_OUT_FAILURE_LIMIT {
            return false;
        }
        self.signed_in_backup_fallback = true;
        self.sessions = BackupSessionCache::default();
        log::info!(
            "signed-out backups failed {} times in a row ({reason}) — falling back to signed-in backups",
            self.signed_out_backup_failures
        );
        true
    }

    fn should_keep_ad_laden_session(&self, player_type: &str, now: Instant) -> bool {
        let ad_since = self.sessions.ad_since.get(player_type).copied().unwrap_or(now);
        if now.saturating_duration_since(ad_since) < BACKUP_SESSION_MAX_AD_AGE {
            return true;
        }
        if let Some(break_start) = self.ad_break_started_at {
            if ad_since < break_start {
                return false;
            }
        }
        let cold_start = now.saturating_duration_since(self.created_at) < COLD_START_WINDOW;
        if self.status.is_midroll && !cold_start && WHOLE_BREAK_SESSION_TYPES.contains(&player_type) {
            return true;
        }
        self.last_fresh_probe_at
            .is_some_and(|t| now.saturating_duration_since(t) < FRESH_PROBE_INTERVAL)
    }

    fn build_candidate_order(&mut self, now: Instant) -> Vec<&'static str> {
        let mut order: Vec<&'static str> = Vec::with_capacity(11);
        order.extend_from_slice(&BACKUP_PLAYER_TYPES);
        order.push("autoplay");
        order.push("picture-by-picture");

        if let Some(pinned) = self.pinned_backup_player_type {
            if let Some(idx) = order.iter().position(|&t| t == pinned) {
                if idx > 0 {
                    order.remove(idx);
                    order.insert(0, pinned);
                }
            }
        }

        // Low-quality-first: try 360p autoplay before full-quality web backups.
        if let Some(idx) = order.iter().position(|&t| t == "autoplay") {
            if idx > 0 {
                order.remove(idx);
                order.insert(0, "autoplay");
            }
        }

        // If picture-by-picture won the previous break, try it right after autoplay.
        if self.last_break_pbp_won {
            if let Some(pbp_idx) = order.iter().position(|&t| t == "picture-by-picture") {
                let target_idx = order
                    .iter()
                    .position(|&t| t == "autoplay")
                    .map(|i| i + 1)
                    .unwrap_or(0);
                if pbp_idx > target_idx {
                    order.remove(pbp_idx);
                    order.insert(target_idx, "picture-by-picture");
                }
            }
        }

        // Mobile platform backups (site-android, site-ios) right after autoplay/pbp; pbp-android last.
        let mut mobile_idx = order
            .iter()
            .position(|&t| t == "autoplay")
            .map(|i| i + 1)
            .unwrap_or(0);
        if order.get(mobile_idx) == Some(&"picture-by-picture") {
            mobile_idx += 1;
        }
        order.insert(mobile_idx, "site-android");
        order.insert(mobile_idx + 1, "site-ios");
        order.push("picture-by-picture-android");

        // On prerolls or cold-start ads (within 90s), try embed (no device ID) and site-PS4 first.
        let cold_start = !self.status.is_midroll
            || now.saturating_duration_since(self.created_at) < COLD_START_WINDOW;
        if cold_start {
            if let Some(idx) = order.iter().position(|&t| t == "embed") {
                order.remove(idx);
            }
            order.insert(0, "embed");
            order.insert(1, "site-PS4");
        }

        // Contamination reorder: try untried types before ones already seen with ads this break.
        if !self.logged_backup_ads.is_empty() {
            let (contam, clean): (Vec<_>, Vec<_>) =
                order.into_iter().partition(|t| self.logged_backup_ads.contains(t));
            order = clean;
            order.extend(contam);
        }

        // Keep an active clean backup at index 0 so we stay on it while it stays clean.
        if let Some(active) = self.active_backup_player_type.filter(|_| self.active_backup_was_clean) {
            if let Some(idx) = order.iter().position(|&t| t == active) {
                if idx > 0 {
                    order.remove(idx);
                    order.insert(0, active);
                }
            }
        }

        order
    }

    fn fetch_archive_fallback<F: BackupFetcher>(
        &mut self,
        fetcher: &mut F,
        target: &TargetVariant,
        now: Instant,
    ) -> Option<String> {
        if let Some(unavail_at) = self.archive_unavailable_at {
            if now.saturating_duration_since(unavail_at) < ARCHIVE_RETRY_COOLDOWN {
                return None;
            }
        }

        for attempt in 0..2 {
            let variant_url = match self.archive_variant_url.clone() {
                Some(u) => u,
                None => {
                    let Some((master_url, master)) = fetcher.fetch_archive_master(
                        &self.channel,
                        &self.usher_params,
                        &self.device_id,
                        &self.auth,
                    ) else {
                        self.archive_unavailable_at = Some(now);
                        return None;
                    };
                    let variants = hls::parse_master(&master, &master_url);
                    // Prefer 360p (low quality while ads are blocked) with matching codec family.
                    let lq_target = TargetVariant {
                        resolution: "640x360".into(),
                        frame_rate: Some(30.0),
                        group: "360p30".into(),
                        codecs: target.codecs.clone(),
                    };
                    let Some(u) = closest_variant(&variants, &lq_target, true)
                        .or_else(|| closest_variant(&variants, target, true))
                    else {
                        self.archive_unavailable_at = Some(now);
                        return None;
                    };
                    self.archive_variant_url = Some(u.clone());
                    u
                }
            };

            if let Some(media) = fetcher.fetch_media(&variant_url) {
                if let Some(window) = build_archive_window(&media, &variant_url, ARCHIVE_WINDOW_SEGMENTS) {
                    self.archive_unavailable_at = None;
                    return Some(window);
                }
            }

            self.archive_variant_url = None;
            if attempt == 1 {
                self.archive_unavailable_at = Some(now);
            }
        }
        None
    }

    fn find_backup<F: BackupFetcher>(&mut self, fetcher: &mut F, now: Instant) -> Option<FoundBackup> {
        let target = self.target.clone()?;
        let candidates = self.build_candidate_order(now);

        let mut last_resort_type: Option<&'static str> = None;
        let mut last_resort_m3u8: Option<String> = None;
        let mut active_resort_m3u8: Option<String> = None;

        let mut login_switched = false;
        let mut fallback_restarted = false;
        let mut home_resort: Option<(Option<&'static str>, Option<String>, Option<String>)> = None;

        let mut idx = 0;
        while idx <= candidates.len() {
            if idx == candidates.len() {
                if login_switched || !self.may_try_other_backup_login() {
                    break;
                }
                home_resort = Some((
                    last_resort_type.take(),
                    last_resort_m3u8.take(),
                    active_resort_m3u8.take(),
                ));
                let now_signed_in = self.switch_backup_login();
                login_switched = true;
                if !self.logged_login_switch {
                    self.logged_login_switch = true;
                    log::info!(
                        "no clean {} backup — trying {} backups",
                        if now_signed_in { "signed-out" } else { "signed-in" },
                        if now_signed_in { "signed-in" } else { "signed-out" }
                    );
                }
                idx = 0;
                continue;
            }

            let player_type = candidates[idx];
            idx += 1;

            let candidate = parse_backup_candidate(player_type);
            let backup_signed_out = self.use_signed_out_backup_token();
            if let Some(&failed_at) = self.failed_backups.get(&(backup_signed_out, player_type)) {
                if now.saturating_duration_since(failed_at) < FAILED_BACKUP_LOCKOUT {
                    continue;
                }
            }

            let mut keep_ad_laden_session = false;
            let mut switched_to_fallback = false;
            for _attempt in 0..2 {
                let backup_signed_out = self.use_signed_out_backup_token();
                let mut is_fresh = false;
                let master = match self.sessions.masters.get(player_type) {
                    Some(m) => m.clone(),
                    None => {
                        is_fresh = true;
                        // Omit X-Device-Id for `embed` so Twitch issues a device_id=null token.
                        let device_id = if candidate.player_type == "embed" {
                            None
                        } else if backup_signed_out {
                            Some(self.signed_out_device_id.as_str())
                        } else {
                            Some(self.device_id.as_str())
                        };
                        match fetcher.fetch_master(
                            &self.channel,
                            &self.usher_params,
                            device_id,
                            candidate,
                            &self.auth,
                            backup_signed_out,
                        ) {
                            MasterFetchResult::Ok(m) => {
                                self.sessions.masters.insert(player_type, m.clone());
                                self.sessions.ad_since.remove(player_type);
                                m
                            }
                            MasterFetchResult::Unusable(reason) => {
                                log::debug!("backup master unusable ({reason})");
                                self.failed_backups.insert((backup_signed_out, player_type), now);
                                if backup_signed_out
                                    && self.note_signed_out_backup_result(false, &reason)
                                {
                                    switched_to_fallback = true;
                                }
                                break;
                            }
                            MasterFetchResult::Transient(reason) => {
                                log::debug!("backup master failed ({reason})");
                                self.failed_backups.insert((backup_signed_out, player_type), now);
                                break;
                            }
                        }
                    }
                };

                let variants = hls::parse_master(&master, "https://usher.ttvnw.net/");
                if let Some(url) = closest_variant(&variants, &target, candidate.has_platform_suffix) {
                    if let Some(m3u8) = fetcher.fetch_media(&url) {
                        let usable = m3u8.contains("#EXTINF");
                        if is_fresh
                            && backup_signed_out
                            && self.note_signed_out_backup_result(
                                usable,
                                &format!("no segments in {player_type}"),
                            )
                        {
                            switched_to_fallback = true;
                            break;
                        }
                        if usable {
                            let m3u8_has_ads = backup_playlist_has_ads(&m3u8);
                            if !m3u8_has_ads && has_ad_tags(&m3u8) && !self.logged_live_marker_backup {
                                self.logged_live_marker_backup = true;
                                log::info!("backup '{player_type}' is past its ad (marked live)");
                            }
                            self.sessions.replaced_at.remove(player_type);
                            if !m3u8_has_ads {
                                let committed_after_own_ads = self
                                    .sessions
                                    .ad_since
                                    .remove(player_type)
                                    .map(|t| now.saturating_duration_since(t));
                                return Some(FoundBackup {
                                    player_type,
                                    m3u8,
                                    clean: true,
                                    signed_out: backup_signed_out,
                                    switched_login: login_switched,
                                    committed_after_own_ads,
                                    is_archive: false,
                                });
                            }

                            self.sessions.ad_since.entry(player_type).or_insert(now);
                            if self.signed_in_backup_mode {
                                self.logged_backup_ads.insert(player_type);
                                if self.logged_signed_in_backup_ads.insert(player_type) {
                                    log::info!("backup '{player_type}' (signed in) also has ads");
                                }
                            } else if self.logged_backup_ads.insert(player_type) {
                                log::info!("backup '{player_type}' also has ads");
                            }

                            // Prefer `autoplay` (or first non-pbp candidate) as the last-resort hold.
                            if player_type != "picture-by-picture"
                                && player_type != "picture-by-picture-android"
                            {
                                if last_resort_type.is_none() || player_type == FALLBACK_PLAYER_TYPE {
                                    last_resort_type = Some(player_type);
                                    last_resort_m3u8 = Some(m3u8.clone());
                                }
                                if self.active_backup_player_type == Some(player_type) {
                                    active_resort_m3u8 = Some(m3u8);
                                }
                            }

                            if self.should_keep_ad_laden_session(player_type, now) {
                                keep_ad_laden_session = true;
                            } else {
                                self.sessions.replaced_at.insert(player_type, now);
                                self.last_fresh_probe_at = Some(now);
                            }
                        }
                    }
                }

                if keep_ad_laden_session {
                    break;
                }
                self.sessions.masters.remove(player_type);
                if is_fresh {
                    break;
                }
            }

            if switched_to_fallback && !fallback_restarted {
                fallback_restarted = true;
                idx = 0;
            }
        }

        if login_switched {
            let back_to_signed_in = self.switch_backup_login();
            if let Some((ht, hm, ha)) = home_resort {
                last_resort_type = ht;
                last_resort_m3u8 = hm;
                active_resort_m3u8 = ha;
            }
            if !self.logged_login_kept {
                self.logged_login_kept = true;
                log::info!(
                    "{} backups have ads too — staying {}",
                    if back_to_signed_in { "signed-out" } else { "signed-in" },
                    if back_to_signed_in { "signed-in" } else { "signed-out" }
                );
            }
        }

        // Every live backup carried ads: fall back to the channel's live RECORDING archive VOD (360p, zero ads).
        if let Some(archive_m3u8) = self.fetch_archive_fallback(fetcher, &target, now) {
            return Some(FoundBackup {
                player_type: "archive",
                m3u8: archive_m3u8,
                clean: true,
                signed_out: self.use_signed_out_backup_token(),
                switched_login: false,
                committed_after_own_ads: None,
                is_archive: true,
            });
        }

        let signed_out = self.use_signed_out_backup_token();
        if let (Some(pt), Some(m3u8)) = (self.active_backup_player_type, active_resort_m3u8) {
            return Some(FoundBackup {
                player_type: pt,
                m3u8,
                clean: false,
                signed_out,
                switched_login: false,
                committed_after_own_ads: None,
                is_archive: false,
            });
        }
        if let (Some(pt), Some(m3u8)) = (last_resort_type, last_resort_m3u8) {
            return Some(FoundBackup {
                player_type: pt,
                m3u8,
                clean: false,
                signed_out,
                switched_login: false,
                committed_after_own_ads: None,
                is_archive: false,
            });
        }
        None
    }
}

/// Extracts the last `window_segments` segments from a live `RECORDING` archive VOD playlist,
/// resolving `#EXT-X-MAP` and segment URIs to absolute URLs, stripping `#EXT-X-ENDLIST` /
/// `#EXT-X-PLAYLIST-TYPE` / `#EXT-X-PROGRAM-DATE-TIME`, and tagging `#EXTINF` lines with `,live`.
pub fn build_archive_window(text: &str, base_url: &str, window_segments: usize) -> Option<String> {
    struct Seg {
        extinf: String,
        uri: String,
        map: Option<String>,
        discontinuity: bool,
    }

    let mut header: Vec<String> = Vec::new();
    let mut segments: Vec<Seg> = Vec::new();
    let mut pending_extinf: Option<String> = None;
    let mut pending_disc = false;
    let mut current_map: Option<String> = None;
    let mut started = false;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with("#EXT-X-ENDLIST")
            || line.starts_with("#EXT-X-PLAYLIST-TYPE:")
            || line.starts_with("#EXT-X-PROGRAM-DATE-TIME:")
        {
            continue;
        }
        if line.starts_with("#EXT-X-MAP:") {
            started = true;
            current_map = Some(resolve_map_line(line, base_url));
            continue;
        }
        if line.starts_with("#EXT-X-DISCONTINUITY") && !line.contains("SEQUENCE") {
            started = true;
            pending_disc = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            started = true;
            let extinf = if let Some((dur, title)) = rest.split_once(',') {
                if title.trim().is_empty() {
                    format!("#EXTINF:{dur},live")
                } else {
                    line.to_string()
                }
            } else {
                format!("#EXTINF:{rest},live")
            };
            pending_extinf = Some(extinf);
            continue;
        }
        if !line.starts_with('#') {
            started = true;
            let extinf = pending_extinf.take().unwrap_or_else(|| "#EXTINF:10.000,live".into());
            segments.push(Seg {
                extinf,
                uri: hls::resolve_url(base_url, line),
                map: current_map.clone(),
                discontinuity: std::mem::take(&mut pending_disc),
            });
            continue;
        }
        if !started {
            header.push(line.to_string());
        }
    }

    if segments.is_empty() {
        return None;
    }

    let start = segments.len().saturating_sub(window_segments.max(1));
    let mut out = Vec::with_capacity(header.len() + (segments.len() - start) * 3 + 2);
    for h in header {
        if !h.starts_with("#EXT-X-MEDIA-SEQUENCE:") {
            out.push(h);
        }
    }
    out.push(format!("#EXT-X-MEDIA-SEQUENCE:{start}"));

    let mut emitted_map: Option<&str> = None;
    for seg in &segments[start..] {
        if let Some(map) = seg.map.as_deref() {
            if emitted_map != Some(map) {
                out.push(map.to_string());
                emitted_map = Some(map);
            }
        }
        if seg.discontinuity {
            out.push("#EXT-X-DISCONTINUITY".into());
        }
        out.push(seg.extinf.clone());
        out.push(seg.uri.clone());
    }
    Some(out.join("\n"))
}

fn resolve_map_line(line: &str, base_url: &str) -> String {
    if let Some(start) = line.find("URI=\"") {
        let uri_start = start + 5;
        if let Some(end_rel) = line[uri_start..].find('"') {
            let uri_end = uri_start + end_rel;
            let resolved = hls::resolve_url(base_url, &line[uri_start..uri_end]);
            return format!("{}{resolved}{}", &line[..uri_start], &line[uri_end..]);
        }
    }
    line.to_string()
}

pub fn has_ad_tags(text: &str) -> bool {
    AD_SIGNIFIERS.iter().any(|s| text.contains(s))
}

pub fn get_live_resume_secs(text: &str) -> Option<f64> {
    let mut last_ad_start: Option<f64> = None;
    let mut live_starts: Vec<f64> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with("#EXT-X-DATERANGE") {
            continue;
        }
        let attrs = hls::parse_attributes(line);
        let Some(start) = attrs.get("START-DATE").and_then(|s| hls::parse_iso8601(s)) else {
            continue;
        };
        if !start.is_finite() {
            continue;
        }
        match attrs.get("CLASS").map(String::as_str) {
            Some("twitch-stream-source") => {
                // Twitch sends X-TV-TWITCH-STREAM-SOURCE="live" in production playlists.
                let src = attrs
                    .get("X-TV-TWITCH-STREAM-SOURCE")
                    .or_else(|| attrs.get("STREAM-SOURCE"))
                    .map(String::as_str);
                if src == Some("live") {
                    live_starts.push(start);
                }
            }
            Some("twitch-stitched-ad") => {
                if attrs
                    .get("DURATION")
                    .and_then(|d| d.parse::<f64>().ok())
                    .is_some_and(f64::is_finite)
                {
                    last_ad_start = Some(last_ad_start.map_or(start, |prev| prev.max(start)));
                }
            }
            _ => {}
        }
    }
    let last_ad = last_ad_start?;
    live_starts
        .into_iter()
        .filter(|&ls| ls > last_ad)
        .min_by(|a, b| a.total_cmp(b))
}

pub fn get_live_marker_ad_over(text: &str, min_trailing_live: usize) -> (bool, usize) {
    if get_live_resume_secs(text).is_none() {
        return (false, 0);
    }
    let mut trailing_live = 0usize;
    for line in text.lines().rev() {
        let line = line.trim();
        if !line.starts_with("#EXTINF") {
            continue;
        }
        if !line.contains(",live") {
            break;
        }
        trailing_live += 1;
    }
    (trailing_live >= min_trailing_live, trailing_live)
}

pub fn backup_playlist_has_ads(text: &str) -> bool {
    if !has_ad_tags(text) {
        return false;
    }
    !get_live_marker_ad_over(text, BACKUP_LIVE_MARKER_MIN_LIVE).0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CodecFamily {
    Avc,
    Hevc,
    Av1,
    Unknown,
}

fn video_codec_family(codecs: &str) -> CodecFamily {
    for part in codecs.split(',') {
        let p = part.trim().to_ascii_lowercase();
        if p.starts_with("avc") || p.starts_with("h264") {
            return CodecFamily::Avc;
        }
        if p.starts_with("hev") || p.starts_with("hvc") {
            return CodecFamily::Hevc;
        }
        if p.starts_with("av0") {
            return CodecFamily::Av1;
        }
    }
    CodecFamily::Unknown
}

fn closest_variant(variants: &[Variant], target: &TargetVariant, same_codec_only: bool) -> Option<String> {
    let parse = |r: &str| -> Option<(u64, u64)> {
        let (w, h) = r.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    };
    let (tw, th) = parse(&target.resolution)?;
    let target_px = tw * th;
    let target_family = if same_codec_only {
        video_codec_family(&target.codecs)
    } else {
        CodecFamily::Unknown
    };

    let mut matched: Option<&Variant> = None;
    let mut group_match: Option<&Variant> = None;
    let mut closest: Option<(&Variant, u64)> = None;

    for v in variants {
        let Some((w, h)) = v.resolution else { continue };
        if target_family != CodecFamily::Unknown {
            let fam = video_codec_family(&v.codecs);
            if fam != CodecFamily::Unknown && fam != target_family {
                continue;
            }
        }
        if same_codec_only && group_match.is_none() && !target.group.is_empty() && v.group == target.group {
            group_match = Some(v);
        }
        if v.resolution_string().as_deref() == Some(target.resolution.as_str()) {
            let fr_match = match (v.frame_rate, target.frame_rate) {
                (Some(a), Some(b)) => (a - b).abs() < 1.0,
                _ => false,
            };
            if fr_match {
                return Some(v.url.clone());
            }
            if matched.is_none() {
                matched = Some(v);
            }
        }
        let diff = (w as u64 * h as u64).abs_diff(target_px);
        if closest.is_none_or(|(_, best)| diff < best) {
            closest = Some((v, diff));
        }
    }
    if let Some(v) = matched {
        return Some(v.url.clone());
    }
    if same_codec_only {
        if let Some(v) = group_match {
            return Some(v.url.clone());
        }
        if closest.is_none() {
            return closest_variant(variants, target, false);
        }
    }
    closest.map(|(v, _)| v.url.clone())
}

pub fn strip_held_ad_segments(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.starts_with("#EXTINF") && !line.contains(",live") && i + 1 < lines.len() {
            if out.last().is_some_and(|l| l.starts_with("#EXT-X-PROGRAM-DATE-TIME:")) {
                out.pop();
            }
            i += 2;
            continue;
        }
        out.push(line);
        i += 1;
    }
    out.join("\n")
}

pub fn strip_ad_segments(text: &str, status: &mut AdStatus) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut stripped = false;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.starts_with("#EXTINF") && !line.contains(",live") && i + 1 < lines.len() {
            if out.last().is_some_and(|l| l.starts_with("#EXT-X-PROGRAM-DATE-TIME:")) {
                out.pop();
            }
            stripped = true;
            status.stripped_segments += 1;
            i += 2;
            continue;
        }
        if has_ad_tags(line) {
            stripped = true;
        }
        out.push(line);
        i += 1;
    }
    if stripped {
        out.retain(|l| !l.starts_with("#EXT-X-TWITCH-PREFETCH:"));
    } else {
        status.stripped_segments = 0;
    }
    status.stripping_segments = stripped;
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean_media(tag: &str) -> String {
        format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2.000,live\nhttps://cdn.example/{tag}-1.ts\n")
    }

    fn ad_media(midroll: bool, tag: &str) -> String {
        let roll = if midroll { "\"MIDROLL\"" } else { "\"PREROLL\"" };
        format!(
            "#EXTM3U\n#EXT-X-DATERANGE:ID=\"stitched-ad-1\",CLASS=\"twitch-stitched-ad\",START-DATE=\"2026-12-13T12:00:00.000Z\",DURATION=30.0,X-TV-TWITCH-AD-ROLL-TYPE={roll}\n#EXTINF:2.000,Amazon|123\nhttps://cdn.example/{tag}-ad.ts\n"
        )
    }

    fn live_marker_over_media(trailing_live: usize) -> String {
        let mut s = String::from(
            "#EXTM3U\n\
#EXT-X-DATERANGE:ID=\"stitched-ad-1\",CLASS=\"twitch-stitched-ad\",START-DATE=\"2026-12-13T12:00:00.000Z\",DURATION=30.0\n\
#EXT-X-DATERANGE:ID=\"source-1\",CLASS=\"twitch-stream-source\",START-DATE=\"2026-12-13T12:00:30.000Z\",END-ON-NEXT=YES,X-TV-TWITCH-STREAM-SOURCE=\"live\"\n\
#EXT-X-PROGRAM-DATE-TIME:2026-12-13T12:00:28.000Z\n\
#EXTINF:2.000,Amazon|123\n\
https://cdn.example/held-ad.ts\n",
        );
        for i in 0..trailing_live {
            s.push_str(&format!(
                "#EXT-X-PROGRAM-DATE-TIME:2026-12-13T12:00:{:02}.000Z\n#EXTINF:2.000,live\nhttps://cdn.example/live-{i}.ts\n",
                30 + i * 2
            ));
        }
        s.push_str("#EXT-X-TWITCH-PREFETCH:https://cdn.example/prefetch.ts\n");
        s
    }

    fn target_1080() -> Variant {
        Variant {
            name: "1080p60".into(),
            group: "chunked".into(),
            url: "https://cdn.example/main.m3u8".into(),
            bandwidth: 6_000_000,
            resolution: Some((1920, 1080)),
            frame_rate: Some(60.0),
            codecs: "avc1.64002A,mp4a.40.2".into(),
        }
    }

    fn sample_auth() -> Vec<access::PlaybackAuth> {
        vec![access::PlaybackAuth {
            client_id: access::WEB_CLIENT_ID.into(),
            token: "secret-oauth-token".into(),
        }]
    }

    #[derive(Default)]
    struct MockFetcher {
        master_calls: Vec<(&'static str, &'static str, bool, Option<String>)>,
        media_calls: Vec<String>,
        master_handler: Option<Box<dyn FnMut(BackupCandidate, bool) -> MasterFetchResult>>,
        media_handler: Option<Box<dyn FnMut(&str) -> Option<String>>>,
        archive_master: Option<(String, String)>,
    }

    impl BackupFetcher for MockFetcher {
        fn fetch_master(
            &mut self,
            _channel: &str,
            _usher_params: &[(String, String)],
            device_id: Option<&str>,
            candidate: BackupCandidate,
            _auth: &[access::PlaybackAuth],
            signed_out: bool,
        ) -> MasterFetchResult {
            self.master_calls.push((
                candidate.raw,
                candidate.platform,
                signed_out,
                device_id.map(str::to_string),
            ));
            if let Some(h) = self.master_handler.as_mut() {
                return h(candidate, signed_out);
            }
            let url = format!(
                "https://mock/{}/{}/stream.m3u8",
                if signed_out { "out" } else { "in" },
                candidate.raw
            );
            let res = if candidate.raw == "autoplay" || candidate.raw.starts_with("picture-by-picture") {
                "640x360"
            } else {
                "1920x1080"
            };
            MasterFetchResult::Ok(format!(
                "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION={res},CODECS=\"avc1.64002A,mp4a.40.2\",VIDEO=\"chunked\",FRAME-RATE=30.000\n{url}\n"
            ))
        }

        fn fetch_media(&mut self, url: &str) -> Option<String> {
            self.media_calls.push(url.to_string());
            if let Some(h) = self.media_handler.as_mut() {
                return h(url);
            }
            Some(clean_media("default"))
        }

        fn fetch_archive_master(
            &mut self,
            _channel: &str,
            _usher_params: &[(String, String)],
            _device_id: &str,
            _auth: &[access::PlaybackAuth],
        ) -> Option<(String, String)> {
            self.archive_master.clone()
        }
    }

    #[test]
    fn strips_ads() {
        let text = "#EXTM3U\n#EXT-X-DATERANGE:ID=\"stitched-ad-1\",CLASS=\"twitch-stitched-ad\"\n#EXTINF:2.000,Amazon|123\nhttps://a/ad.ts\n#EXTINF:2.000,live\nhttps://a/1.ts\n#EXT-X-TWITCH-PREFETCH:https://a/2.ts";
        let mut status = AdStatus::default();
        let out = strip_ad_segments(text, &mut status);
        assert!(!out.contains("ad.ts"));
        assert!(out.contains("1.ts"));
        assert!(!out.contains("PREFETCH"));
        assert!(status.stripping_segments);
    }

    #[test]
    fn midroll_tries_360p_autoplay_first() {
        let t0 = Instant::now();
        let mut ab = AdBlocker::new_at(true, "ch", vec![], "main-dev".into(), sample_auth(), t0);
        ab.set_target_variant(&target_1080());

        let mut fetcher = MockFetcher::default();
        let _ = ab.process_with(&mut fetcher, ad_media(true, "main"), t0 + Duration::from_secs(120));
        assert_eq!(ab.status.backup_player_type.as_deref(), Some("autoplay"));
        assert_eq!(fetcher.master_calls.len(), 1);
        assert_eq!(fetcher.master_calls[0].0, "autoplay");
        assert!(!fetcher.master_calls[0].2); // signed-in first when auth present
    }

    #[test]
    fn preroll_tries_embed_without_device_id_first() {
        let t0 = Instant::now();
        let mut ab = AdBlocker::new_at(true, "ch", vec![], "main-dev".into(), vec![], t0);
        ab.set_target_variant(&target_1080());

        let mut fetcher = MockFetcher::default();
        let _ = ab.process_with(&mut fetcher, ad_media(false, "main"), t0 + Duration::from_secs(2));
        assert_eq!(ab.status.backup_player_type.as_deref(), Some("embed"));
        assert_eq!(fetcher.master_calls[0].0, "embed");
        assert_eq!(fetcher.master_calls[0].3, None); // no X-Device-Id!
    }

    #[test]
    fn falls_back_to_live_archive_when_all_live_backups_have_ads() {
        let t0 = Instant::now();
        let mut ab = AdBlocker::new_at(true, "ch", vec![], "main-dev".into(), vec![], t0);
        ab.set_target_variant(&target_1080());

        let archive_master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=6000000,RESOLUTION=1920x1080,CODECS=\"avc1.64002A,mp4a.40.2\",VIDEO=\"chunked\",FRAME-RATE=60.000
https://vod.example/1080/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4D401F,mp4a.40.2\",VIDEO=\"360p30\",FRAME-RATE=30.000
https://vod.example/360/index.m3u8
";
        let archive_media = "\
#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:10
#EXT-X-PLAYLIST-TYPE:EVENT
#EXT-X-MAP:URI=\"init.mp4\"
#EXT-X-PROGRAM-DATE-TIME:2026-12-13T12:00:00.000Z
#EXTINF:10.000,
0.m4s
#EXT-X-PROGRAM-DATE-TIME:2026-12-13T12:00:10.000Z
#EXTINF:10.000,
1.m4s
#EXT-X-PROGRAM-DATE-TIME:2026-12-13T12:00:20.000Z
#EXTINF:10.000,
2.m4s
#EXT-X-ENDLIST
";

        let mut fetcher = MockFetcher {
            archive_master: Some(("https://usher.ttvnw.net/vod/123.m3u8".into(), archive_master.into())),
            media_handler: Some(Box::new(move |url| {
                if url == "https://vod.example/360/index.m3u8" {
                    Some(archive_media.to_string())
                } else {
                    Some(ad_media(true, "ad"))
                }
            })),
            ..Default::default()
        };

        let out = ab.process_with(&mut fetcher, ad_media(true, "main"), t0 + Duration::from_secs(120));
        assert!(ab.status.using_archive);
        assert!(!ab.status.all_backups_ad_laden);
        assert_eq!(ab.status.backup_player_type.as_deref(), Some("archive"));
        assert!(!out.contains("0.m4s"));
        assert!(out.contains("https://vod.example/360/1.m4s"));
        assert!(out.contains("https://vod.example/360/2.m4s"));
        assert!(out.contains("URI=\"https://vod.example/360/init.mp4\""));
        assert!(!out.contains("#EXT-X-ENDLIST"));
        assert!(!out.contains("#EXT-X-PROGRAM-DATE-TIME"));
    }

    #[test]
    fn live_marker_matches_twitch_x_tv_attribute() {
        assert!(!backup_playlist_has_ads(&live_marker_over_media(2)));
        assert!(backup_playlist_has_ads(&live_marker_over_media(1)));

        let t0 = Instant::now();
        let mut ab = AdBlocker::new_at(true, "ch", vec![], "main-dev".into(), vec![], t0);
        ab.set_target_variant(&target_1080());
        let mut fetcher = MockFetcher::default();

        let _ = ab.process_with(&mut fetcher, ad_media(false, "main"), t0 + Duration::from_secs(2));
        assert!(ab.status.showing_ad);

        let out = ab.process_with(&mut fetcher, live_marker_over_media(4), t0 + Duration::from_secs(10));
        assert!(!out.contains("held-ad.ts"));
        assert!(out.contains("live-0.ts"));
        assert!(ab.serving_main_live());

        let _ = ab.process_with(&mut fetcher, live_marker_over_media(4), t0 + Duration::from_secs(12));
        let _ = ab.process_with(&mut fetcher, live_marker_over_media(4), t0 + Duration::from_secs(14));
        assert!(!ab.status.showing_ad);
    }

    #[test]
    fn switch_backup_login_keeps_only_when_clean_at_once() {
        let t0 = Instant::now();
        let mut ab = AdBlocker::new_at(true, "ch", vec![], "main-dev".into(), sample_auth(), t0);
        ab.set_target_variant(&target_1080());

        let signed_out_ready = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = signed_out_ready.clone();
        let mut fetcher = MockFetcher {
            media_handler: Some(Box::new(move |url| {
                if url.contains("/out/autoplay/") && flag.get() {
                    Some(clean_media("out-auto"))
                } else {
                    Some(ad_media(true, "ad"))
                }
            })),
            ..Default::default()
        };

        // Poll 1: signed-in and signed-out both have ads -> holds on autoplay (signed-in).
        let t1 = t0 + Duration::from_secs(120);
        let _ = ab.process_with(&mut fetcher, ad_media(true, "main"), t1);
        assert!(ab.signed_in_backup_mode);
        assert!(ab.status.all_backups_ad_laden);
        assert_eq!(ab.status.backup_player_type.as_deref(), Some("autoplay"));

        // Poll 2 (20s later): signed-out autoplay finishes its own ad -> used for this break only.
        signed_out_ready.set(true);
        let out = ab.process_with(&mut fetcher, ad_media(true, "main"), t1 + Duration::from_secs(20));
        assert!(out.contains("out-auto-1.ts"));
        assert!(!ab.signed_in_backup_mode);
        assert!(!ab.backup_login_won_at_once);

        // End break -> reverts to signed-in for next break.
        for i in 1..=3 {
            let _ = ab.process_with(&mut fetcher, clean_media("main"), t1 + Duration::from_secs(30 + i * 2));
        }
        assert!(!ab.status.showing_ad);
        assert!(ab.signed_in_backup_mode);
    }

    #[test]
    fn keeps_ad_laden_sessions_and_staggers_replacements() {
        let t0 = Instant::now();
        let mut ab = AdBlocker::new_at(true, "ch", vec![], "main-dev".into(), vec![], t0);
        ab.set_target_variant(&target_1080());

        let mut fetcher = MockFetcher {
            media_handler: Some(Box::new(|_| Some(ad_media(true, "ad")))),
            ..Default::default()
        };

        let t1 = t0 + Duration::from_secs(120);
        let _ = ab.process_with(&mut fetcher, ad_media(true, "main"), t1);
        let initial = fetcher.master_calls.len();
        assert_eq!(initial, 9);

        let _ = ab.process_with(&mut fetcher, ad_media(true, "main"), t1 + Duration::from_secs(30));
        assert_eq!(fetcher.master_calls.len(), initial);

        let _ = ab.process_with(&mut fetcher, ad_media(true, "main"), t1 + Duration::from_secs(61));
        assert_eq!(fetcher.master_calls.len(), initial + 1);
        assert_ne!(fetcher.master_calls.last().unwrap().0, "autoplay");

        let _ = ab.process_with(&mut fetcher, ad_media(true, "main"), t1 + Duration::from_secs(70));
        assert_eq!(fetcher.master_calls.len(), initial + 1);

        let _ = ab.process_with(&mut fetcher, ad_media(true, "main"), t1 + Duration::from_secs(77));
        assert_eq!(fetcher.master_calls.len(), initial + 2);
    }

    #[test]
    #[ignore = "live network test against Twitch"]
    fn live_midroll_switches_to_360p_autoplay_or_archive() {
        let client = access::http_client();
        let dev = access::random_device_id();
        let params = access::usher_params();
        let mut tested = 0;

        for ch in ["xqc", "jynxzi"] {
            let Ok(tok) = access::live_embed_access_token(&client, ch, &[]) else {
                continue;
            };
            let master_url = access::live_master_url(ch, &params, &tok);
            let Ok(master) = client.get(&master_url).send().and_then(|r| r.text()) else {
                continue;
            };
            let variants = hls::parse_master(&master, &master_url);
            let Some(v1080) = variants.iter().find(|v| !v.is_audio_only()) else {
                continue;
            };

            let mut ab = AdBlocker::new_at(
                true,
                ch,
                params.clone(),
                dev.clone(),
                vec![],
                Instant::now() - Duration::from_secs(120),
            );
            ab.set_target_variant(v1080);

            // Feed a synthetic midroll playlist to exercise the real live backup + archive path.
            let fake_midroll = ad_media(true, "synthetic-main");
            let out = ab.process(&client, fake_midroll);
            let pl = hls::parse_media(&out, &v1080.url);
            let live_segs: Vec<_> = pl.segments.iter().filter(|s| !s.prefetch && s.is_live_content()).collect();
            println!(
                "[{ch}] status={:?} live_segs={} first_url={:?}",
                ab.status,
                live_segs.len(),
                live_segs.first().map(|s| &s.url[..s.url.len().min(80)])
            );
            assert!(ab.status.showing_ad);
            assert!(
                !ab.status.all_backups_ad_laden,
                "[{ch}] expected clean 360p autoplay or archive backup, got {:?}",
                ab.status
            );
            assert!(
                matches!(ab.status.backup_player_type.as_deref(), Some("autoplay" | "archive" | "picture-by-picture")),
                "[{ch}] expected low-quality backup (autoplay/archive/pbp), got {:?}",
                ab.status.backup_player_type
            );
            assert!(!live_segs.is_empty(), "[{ch}] returned 0 live segments");

            // Fetch the segment, demux it, and verify it decodes at 360p (640x360).
            let seg = live_segs.last().unwrap();
            let bytes = client.get(&seg.url).send().unwrap().error_for_status().unwrap().bytes().unwrap();
            assert!(!bytes.is_empty(), "[{ch}] empty segment");
            let mut demux = crate::ts::TsDemuxer::new();
            let pes = demux.demux(&bytes);
            let mut dec = openh264::decoder::Decoder::new().unwrap();
            let mut dims = None;
            for (_, au) in crate::ts::video_access_units(&pes) {
                if let Ok(Some(yuv)) = dec.decode(&au) {
                    use openh264::formats::YUVSource;
                    dims = Some(yuv.dimensions());
                    break;
                }
            }
            println!("[{ch}] downloaded segment ({} bytes) -> decoded dims={dims:?}", bytes.len());
            assert_eq!(dims, Some((640, 360)), "[{ch}] expected 640x360 frame during adblock");
            tested += 1;
        }
        assert!(tested > 0, "no test channels were live");
    }
}
