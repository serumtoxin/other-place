use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::helix::HelixEmote;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub enum Provider {
    Twitch,
    SevenTv,
    Bttv,
    Ffz,
}

impl Provider {
    pub fn label(&self) -> &'static str {
        match self {
            Provider::Twitch => "Twitch",
            Provider::SevenTv => "7TV",
            Provider::Bttv => "BTTV",
            Provider::Ffz => "FFZ",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EmoteScope {
    Global,
    Channel,
    User,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Emote {
    pub id: String,
    pub name: String,
    pub provider: Provider,
    pub scope: EmoteScope,
    pub url: String,
    pub url_large: String,
    pub url_static: String,
    pub animated: bool,
    pub zero_width: bool,
    pub aspect: Option<f32>,
    pub owner: Option<String>,
    #[serde(default)]
    pub unlisted: bool,
}

pub fn twitch_emote_url(id: &str, scale: &str) -> String {
    format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/default/dark/{scale}")
}

pub fn twitch_emote(id: &str, name: &str, scope: EmoteScope, owner: Option<String>) -> Emote {
    Emote {
        id: id.to_string(),
        name: name.to_string(),
        provider: Provider::Twitch,
        scope,
        url: twitch_emote_url(id, "1.0"),
        url_large: twitch_emote_url(id, "3.0"),
        url_static: format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/static/dark/1.0"),
        animated: false,
        zero_width: false,
        aspect: Some(1.0),
        owner,
        unlisted: false,
    }
}

pub fn from_helix(e: &HelixEmote, scope: EmoteScope) -> Emote {
    let mut emote = twitch_emote(&e.id, &e.name, scope, e.owner_id.clone());
    emote.animated = e.format.iter().any(|f| f == "animated");
    emote
}

fn seventv_emote(v: &Value, scope: EmoteScope) -> Option<Emote> {
    let name = v["name"].as_str()?.to_string();
    let data = &v["data"];
    let id = v["id"].as_str().or(data["id"].as_str())?.to_string();
    let host = data["host"]["url"].as_str()?;
    let files = data["host"]["files"].as_array();
    let aspect = files.and_then(|f| {
        f.iter()
            .find(|x| x["name"].as_str().is_some_and(|n| n.starts_with("1x")))
            .and_then(|x| Some(x["width"].as_f64()? as f32 / x["height"].as_f64()? as f32))
    });
    let flags = v["flags"].as_u64().unwrap_or(0);
    let data_flags = data["flags"].as_u64().unwrap_or(0);
    let animated = data["animated"].as_bool().unwrap_or(false);
    let ext = if animated { "gif" } else { "webp" };
    Some(Emote {
        id,
        name,
        provider: Provider::SevenTv,
        scope,
        url: format!("https:{host}/1x.{ext}"),
        url_large: format!("https:{host}/4x.{ext}"),
        url_static: format!("https:{host}/1x_static.webp"),
        animated,
        zero_width: flags & 1 != 0 || data_flags & 256 != 0,
        aspect,
        owner: data["owner"]["display_name"].as_str().map(|s| s.to_string()),
        unlisted: data["listed"].as_bool() == Some(false),
    })
}

pub async fn seventv_global(http: &reqwest::Client) -> Result<Vec<Emote>> {
    let v: Value = http
        .get("https://7tv.io/v3/emote-sets/global")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(v["emotes"]
        .as_array()
        .map(|a| a.iter().filter_map(|e| seventv_emote(e, EmoteScope::Global)).collect())
        .unwrap_or_default())
}

pub async fn seventv_channel(http: &reqwest::Client, twitch_id: &str) -> Result<Vec<Emote>> {
    let resp = http
        .get(format!("https://7tv.io/v3/users/twitch/{twitch_id}"))
        .send()
        .await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    let v: Value = resp.error_for_status()?.json().await?;
    Ok(v["emote_set"]["emotes"]
        .as_array()
        .map(|a| a.iter().filter_map(|e| seventv_emote(e, EmoteScope::Channel)).collect())
        .unwrap_or_default())
}

fn ffz_set_emotes(set: &Value, scope: EmoteScope) -> Vec<Emote> {
    let mut out = Vec::new();
    for e in set["emoticons"].as_array().into_iter().flatten() {
        let (Some(name), Some(id)) = (e["name"].as_str(), e["id"].as_u64()) else { continue };
        let animated = e["animated"].is_object();
        let urls = if animated { &e["animated"] } else { &e["urls"] };
        let Some(url1) = urls["1"].as_str() else { continue };
        let static1 = e["urls"]["1"].as_str().unwrap_or(url1);
        let large = urls["4"].as_str().or(urls["2"].as_str()).unwrap_or(url1);
        let fix = |u: &str| if u.starts_with("//") { format!("https:{u}") } else { u.to_string() };
        let aspect = match (e["width"].as_f64(), e["height"].as_f64()) {
            (Some(w), Some(h)) if h > 0.0 => Some((w / h) as f32),
            _ => None,
        };
        out.push(Emote {
            id: id.to_string(),
            name: name.to_string(),
            provider: Provider::Ffz,
            scope,
            url: fix(url1),
            url_large: fix(large),
            url_static: fix(static1),
            animated,
            zero_width: e["modifier"].as_bool().unwrap_or(false),
            aspect,
            owner: e["owner"]["display_name"].as_str().map(|s| s.to_string()),
            unlisted: false,
        });
    }
    out
}

pub async fn ffz_global(http: &reqwest::Client) -> Result<Vec<Emote>> {
    let v: Value = http
        .get("https://api.frankerfacez.com/v1/set/global")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let defaults: Vec<String> = v["default_sets"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_u64().map(|n| n.to_string())).collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    for id in defaults {
        out.extend(ffz_set_emotes(&v["sets"][&id], EmoteScope::Global));
    }
    Ok(out)
}

#[derive(Clone, Debug, Default)]
pub struct FfzRoom {
    pub emotes: Vec<Emote>,
    pub mod_badge: Option<String>,
    pub vip_badge: Option<String>,
}

pub async fn ffz_channel(http: &reqwest::Client, twitch_id: &str) -> Result<FfzRoom> {
    let resp = http
        .get(format!("https://api.frankerfacez.com/v1/room/id/{twitch_id}"))
        .send()
        .await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(FfzRoom::default());
    }
    let v: Value = resp.error_for_status()?.json().await?;
    let mut room = FfzRoom::default();
    if let Some(sets) = v["sets"].as_object() {
        for set in sets.values() {
            room.emotes.extend(ffz_set_emotes(set, EmoteScope::Channel));
        }
    }
    let url = |x: &Value| {
        x.as_object()
            .and_then(|o| o.get("4").or(o.get("2")).or(o.get("1")))
            .and_then(|u| u.as_str())
            .map(|u| if u.starts_with("//") { format!("https:{u}") } else { u.to_string() })
    };
    room.mod_badge = url(&v["room"]["mod_urls"]);
    room.vip_badge = url(&v["room"]["vip_badge"]);
    Ok(room)
}

const BTTV_ZERO_WIDTH: &[&str] = &[
    "SoSnowy", "IceCold", "SantaHat", "TopHat", "ReinDeer", "CandyCane", "cvMask", "cvHazmat",
];

fn bttv_emote(e: &Value, scope: EmoteScope) -> Option<Emote> {
    let id = e["id"].as_str()?;
    let code = e["code"].as_str()?;
    let aspect = match (e["width"].as_f64(), e["height"].as_f64()) {
        (Some(w), Some(h)) if h > 0.0 => Some((w / h) as f32),
        _ => None,
    };
    let animated = e["animated"].as_bool().unwrap_or(false);
    let ext = if animated { "gif" } else { "webp" };
    Some(Emote {
        id: id.to_string(),
        name: code.to_string(),
        provider: Provider::Bttv,
        scope,
        url: format!("https://cdn.betterttv.net/emote/{id}/1x.{ext}"),
        url_large: format!("https://cdn.betterttv.net/emote/{id}/3x.{ext}"),
        url_static: format!("https://cdn.betterttv.net/emote/{id}/static/1x.webp"),
        animated,
        zero_width: BTTV_ZERO_WIDTH.contains(&code),
        aspect,
        owner: e["user"]["displayName"].as_str().map(|s| s.to_string()),
        unlisted: false,
    })
}

pub async fn bttv_global(http: &reqwest::Client) -> Result<Vec<Emote>> {
    let v: Value = http
        .get("https://api.betterttv.net/3/cached/emotes/global")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(v.as_array()
        .map(|a| a.iter().filter_map(|e| bttv_emote(e, EmoteScope::Global)).collect())
        .unwrap_or_default())
}

pub async fn bttv_channel(http: &reqwest::Client, twitch_id: &str) -> Result<Vec<Emote>> {
    let resp = http
        .get(format!("https://api.betterttv.net/3/cached/users/twitch/{twitch_id}"))
        .send()
        .await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    let v: Value = resp.error_for_status()?.json().await?;
    let mut out = Vec::new();
    for key in ["channelEmotes", "sharedEmotes"] {
        for e in v[key].as_array().into_iter().flatten() {
            out.extend(bttv_emote(e, EmoteScope::Channel));
        }
    }
    Ok(out)
}
