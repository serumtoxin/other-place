use anyhow::{Context, Result, anyhow, bail};
use rand::Rng;
use serde_json::{Value, json};

pub const WEB_CLIENT_ID: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";
const PLAYBACK_ACCESS_TOKEN_HASH: &str =
    "ed230aa1e33e07eebb8928504583da78a5173989fadfb1ac94be06a04f3cdbe9";

pub const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

pub fn http_client() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .expect("http client")
}

pub fn random_device_id() -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rng();
    (0..32)
        .map(|_| CHARS[rng.random_range(0..CHARS.len())] as char)
        .collect()
}

#[derive(Clone, Debug)]
pub struct AccessToken {
    pub value: String,
    pub signature: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackAuth {
    pub client_id: String,
    pub token: String,
}

fn gql_as(client: &reqwest::blocking::Client, device_id: &str, body: &Value, auth: Option<&PlaybackAuth>) -> Result<Value> {
    let mut req = client
        .post("https://gql.twitch.tv/gql")
        .header("Client-ID", auth.map(|a| a.client_id.as_str()).unwrap_or(WEB_CLIENT_ID))
        .header("X-Device-Id", device_id);
    if let Some(a) = auth {
        req = req.header("Authorization", format!("OAuth {}", a.token.trim_start_matches("oauth:")));
    }
    let v: Value = req.json(body).send()?.error_for_status()?.json()?;
    if let Some(e) = v["errors"].as_array().and_then(|e| e.first()) {
        bail!("gql: {}", e["message"].as_str().unwrap_or("error"));
    }
    Ok(v)
}

fn gql(client: &reqwest::blocking::Client, device_id: &str, body: Value) -> Result<Value> {
    gql_as(client, device_id, &body, None)
}

fn token_with_auth(
    client: &reqwest::blocking::Client,
    device_id: &str,
    body: &Value,
    field: &str,
    auths: &[PlaybackAuth],
) -> Result<AccessToken> {
    let parse = |v: &Value| -> Option<AccessToken> {
        let tok = &v["data"][field];
        Some(AccessToken {
            value: tok["value"].as_str()?.to_string(),
            signature: tok["signature"].as_str()?.to_string(),
        })
    };
    for auth in auths {
        match gql_as(client, device_id, body, Some(auth)) {
            Ok(v) => {
                if let Some(t) = parse(&v) {
                    let max = serde_json::from_str::<Value>(&t.value)
                        .ok()
                        .and_then(|j| j["maximum_resolution"].as_str().map(|s| s.to_string()));
                    log::info!("authenticated playback token (max resolution {max:?})");
                    return Ok(t);
                }
            }
            Err(e) => log::info!("authenticated playback token failed ({e:#}), trying next"),
        }
    }
    let v = gql_as(client, device_id, body, None)?;
    parse(&v).context("not available (offline, deleted or restricted)")
}

pub fn live_access_token(
    client: &reqwest::blocking::Client,
    device_id: &str,
    login: &str,
    player_type: &str,
    auths: &[PlaybackAuth],
) -> Result<AccessToken> {
    let platform = if player_type == "autoplay" { "android" } else { "web" };
    let body = json!({
        "operationName": "PlaybackAccessToken",
        "variables": {
            "isLive": true,
            "login": login,
            "isVod": false,
            "vodID": "",
            "playerType": player_type,
            "platform": platform,
        },
        "extensions": {"persistedQuery": {"version": 1, "sha256Hash": PLAYBACK_ACCESS_TOKEN_HASH}},
    });
    token_with_auth(client, device_id, &body, "streamPlaybackAccessToken", auths)
        .map_err(|_| anyhow!("channel is offline or does not exist"))
}

pub fn vod_access_token(
    client: &reqwest::blocking::Client,
    device_id: &str,
    vod_id: &str,
    auths: &[PlaybackAuth],
) -> Result<AccessToken> {
    let body = json!({
        "operationName": "PlaybackAccessToken",
        "variables": {
            "isLive": false,
            "login": "",
            "isVod": true,
            "vodID": vod_id,
            "playerType": "site",
            "platform": "web",
        },
        "extensions": {"persistedQuery": {"version": 1, "sha256Hash": PLAYBACK_ACCESS_TOKEN_HASH}},
    });
    token_with_auth(client, device_id, &body, "videoPlaybackAccessToken", auths)
        .map_err(|_| anyhow!("VOD not found or not accessible (it may be subscriber-only)"))
}

#[derive(Clone, Debug)]
pub struct ClipQuality {
    pub name: String,
    pub frame_rate: f32,
    pub url: String,
}

pub fn clip_qualities(
    client: &reqwest::blocking::Client,
    device_id: &str,
    slug: &str,
) -> Result<Vec<ClipQuality>> {
    let query = format!(
        r#"query {{ clip(slug: "{}") {{ playbackAccessToken(params: {{platform: "web", playerBackend: "mediaplayer", playerType: "site"}}) {{ signature value }} videoQualities {{ frameRate quality sourceURL }} }} }}"#,
        slug.replace('"', "")
    );
    let v = gql(client, device_id, json!({ "query": query }))?;
    let clip = &v["data"]["clip"];
    if clip.is_null() {
        bail!("clip not found");
    }
    let sig = clip["playbackAccessToken"]["signature"].as_str().unwrap_or_default();
    let token = clip["playbackAccessToken"]["value"].as_str().unwrap_or_default();
    let mut out = Vec::new();
    for q in clip["videoQualities"].as_array().cloned().unwrap_or_default() {
        let Some(src) = q["sourceURL"].as_str() else { continue };
        let mut url = url::Url::parse(src)?;
        url.query_pairs_mut()
            .append_pair("sig", sig)
            .append_pair("token", token);
        out.push(ClipQuality {
            name: format!("{}p", q["quality"].as_str().unwrap_or("?")),
            frame_rate: q["frameRate"].as_f64().unwrap_or(30.0) as f32,
            url: url.to_string(),
        });
    }
    if out.is_empty() {
        return Err(anyhow!("clip has no playable qualities"));
    }
    out.sort_by_key(|q| {
        std::cmp::Reverse(
            q.name
                .trim_end_matches('p')
                .parse::<u32>()
                .unwrap_or(0),
        )
    });
    Ok(out)
}

pub fn usher_params() -> Vec<(String, String)> {
    let p: u32 = rand::rng().random_range(1_000_000..9_999_999);
    [
        ("allow_source", "true".to_string()),
        ("allow_audio_only", "true".to_string()),
        ("fast_bread", "true".to_string()),
        ("p", p.to_string()),
        ("platform", "web".to_string()),
        ("player_backend", "mediaplayer".to_string()),
        ("playlist_include_framerate", "true".to_string()),
        ("reassignments_supported", "true".to_string()),
        ("supported_codecs", "avc1".to_string()),
        ("transcode_mode", "cbr_v1".to_string()),
        ("cdm", "wv".to_string()),
        ("player_version", "1.45.0".to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

pub fn live_master_url(login: &str, params: &[(String, String)], token: &AccessToken) -> String {
    let mut url = url::Url::parse(&format!(
        "https://usher.ttvnw.net/api/channel/hls/{}.m3u8",
        login.to_lowercase()
    ))
    .expect("valid url");
    {
        let mut q = url.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(k, v);
        }
        q.append_pair("sig", &token.signature);
        q.append_pair("token", &token.value);
    }
    url.to_string()
}

pub fn vod_master_url(vod_id: &str, params: &[(String, String)], token: &AccessToken) -> String {
    let mut url = url::Url::parse(&format!("https://usher.ttvnw.net/vod/{vod_id}.m3u8"))
        .expect("valid url");
    {
        let mut q = url.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(k, v);
        }
        q.append_pair("sig", &token.signature);
        q.append_pair("token", &token.value);
    }
    url.to_string()
}
