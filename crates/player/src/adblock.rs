//! Ad blocking, ported from the "vaft" script in pixeltris/TwitchAdSolutions
//! (MIT License, Copyright (c) 2020-present TwitchAdSolutions Contributors;
//! the full text is in `THIRD-PARTY.md`).

use std::collections::HashMap;

use crate::access::{self, AccessToken};
use crate::hls::{self, Variant};

pub const AD_SIGNIFIER: &str = "stitched";
pub const BACKUP_PLAYER_TYPES: [&str; 3] = ["embed", "popout", "autoplay"];
pub const FALLBACK_PLAYER_TYPE: &str = "embed";
pub const FORCE_ACCESS_TOKEN_PLAYER_TYPE: &str = "popout";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdStatus {
    pub showing_ad: bool,
    pub is_midroll: bool,
    pub backup_player_type: Option<String>,
    pub stripping_segments: bool,
    pub stripped_segments: u32,
}

pub struct AdBlocker {
    enabled: bool,
    channel: String,
    usher_params: Vec<(String, String)>,
    device_id: String,
    auth: Vec<access::PlaybackAuth>,
    target: Option<(String, Option<f32>)>,
    backup_master_cache: HashMap<&'static str, String>,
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
        Self {
            enabled,
            channel: channel.to_string(),
            usher_params,
            device_id,
            auth,
            target: None,
            backup_master_cache: HashMap::new(),
            status: AdStatus::default(),
        }
    }

    pub fn set_target_variant(&mut self, variant: &Variant) {
        self.target = variant
            .resolution_string()
            .map(|r| (r, variant.frame_rate));
    }

    pub fn process(&mut self, client: &reqwest::blocking::Client, text: String) -> String {
        if !self.enabled {
            return text;
        }
        let has_ads = text.contains(AD_SIGNIFIER);
        if !has_ads {
            if self.status.showing_ad {
                log::info!("finished blocking ads");
            }
            self.status = AdStatus::default();
            return text;
        }

        self.status.is_midroll = text.contains("\"MIDROLL\"") || text.contains("\"midroll\"");
        if !self.status.showing_ad {
            log::info!(
                "ads detected ({}), looking for an ad-free backup stream",
                if self.status.is_midroll { "midroll" } else { "preroll" }
            );
            self.status.showing_ad = true;
        }

        let mut result = text;
        if let Some((player_type, backup)) = self.find_backup(client) {
            if self.status.backup_player_type.as_deref() != Some(player_type) {
                log::info!("blocking ads using backup player type '{player_type}'");
            }
            self.status.backup_player_type = Some(player_type.to_string());
            result = backup;
        }
        strip_ad_segments(&result, &mut self.status)
    }

    fn find_backup(&mut self, client: &reqwest::blocking::Client) -> Option<(&'static str, String)> {
        let (resolution, frame_rate) = self.target.clone()?;
        let mut fallback: Option<String> = None;
        for (index, player_type) in BACKUP_PLAYER_TYPES.iter().copied().enumerate() {
            for attempt in 0..2 {
                let mut fresh = false;
                let master = match self.backup_master_cache.get(player_type) {
                    Some(m) => m.clone(),
                    None => {
                        fresh = true;
                        match self.fetch_backup_master(client, player_type) {
                            Some(m) => {
                                self.backup_master_cache.insert(player_type, m.clone());
                                m
                            }
                            None => break,
                        }
                    }
                };
                let variants = hls::parse_master(&master, "https://usher.ttvnw.net/");
                if let Some(url) = closest_variant(&variants, &resolution, frame_rate) {
                    if let Some(m3u8) = client
                        .get(&url)
                        .send()
                        .ok()
                        .filter(|r| r.status().is_success())
                        .and_then(|r| r.text().ok())
                    {
                        if player_type == FALLBACK_PLAYER_TYPE {
                            fallback = Some(m3u8.clone());
                        }
                        let last = index == BACKUP_PLAYER_TYPES.len() - 1;
                        if !m3u8.contains(AD_SIGNIFIER) || (fallback.is_none() && last) {
                            return Some((player_type, m3u8));
                        }
                    }
                }
                self.backup_master_cache.remove(player_type);
                if fresh || attempt == 1 {
                    break;
                }
            }
        }
        fallback.map(|m| (FALLBACK_PLAYER_TYPE, m))
    }

    fn fetch_backup_master(
        &self,
        client: &reqwest::blocking::Client,
        player_type: &str,
    ) -> Option<String> {
        let token: AccessToken =
            access::live_access_token(client, &self.device_id, &self.channel, player_type, &self.auth).ok()?;
        let url = access::live_master_url(&self.channel, &self.usher_params, &token);
        let resp = client.get(url).send().ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.text().ok()
    }
}

fn closest_variant(variants: &[Variant], resolution: &str, frame_rate: Option<f32>) -> Option<String> {
    let parse = |r: &str| -> Option<(u64, u64)> {
        let (w, h) = r.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    };
    let (tw, th) = parse(resolution)?;
    let target_px = tw * th;
    let mut matched: Option<&Variant> = None;
    for v in variants {
        if v.resolution_string().as_deref() == Some(resolution) {
            let fr_match = match (v.frame_rate, frame_rate) {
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
    }
    if let Some(v) = matched {
        return Some(v.url.clone());
    }
    variants
        .iter()
        .filter_map(|v| v.resolution.map(|(w, h)| (v, (w as u64 * h as u64).abs_diff(target_px))))
        .min_by_key(|(_, d)| *d)
        .map(|(v, _)| v.url.clone())
}

pub fn strip_ad_segments(text: &str, status: &mut AdStatus) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut stripped = false;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.starts_with("#EXTINF") && !line.contains(",live") && i + 1 < lines.len() {
            stripped = true;
            status.stripped_segments += 1;
            i += 2;
            continue;
        }
        if line.contains(AD_SIGNIFIER) {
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
}
