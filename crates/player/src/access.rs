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

pub fn random_play_session_id() -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut rng = rand::rng();
    (0..32)
        .map(|_| HEX[rng.random_range(0..HEX.len())] as char)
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

fn gql_as(
    client: &reqwest::blocking::Client,
    device_id: Option<&str>,
    body: &Value,
    auth: Option<&PlaybackAuth>,
) -> Result<Value> {
    let mut req = client
        .post("https://gql.twitch.tv/gql")
        .header("Client-ID", auth.map(|a| a.client_id.as_str()).unwrap_or(WEB_CLIENT_ID));
    if let Some(dev) = device_id {
        req = req.header("X-Device-Id", dev);
    }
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
    gql_as(client, Some(device_id), &body, None)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TokenError {
    MissingToken,
    Http(u16),
    Transport(String),
}

fn parse_access_token(v: &Value, field: &str) -> Option<AccessToken> {
    let tok = v
        .get("data")
        .and_then(|d| d.get(field))
        .filter(|t| !t.is_null())
        .or_else(|| v.get(field).filter(|t| !t.is_null()))?;
    Some(AccessToken {
        value: tok.get("value")?.as_str()?.to_string(),
        signature: tok.get("signature")?.as_str()?.to_string(),
    })
}

fn gql_token_once(
    client: &reqwest::blocking::Client,
    device_id: Option<&str>,
    body: &Value,
    field: &str,
    auth: Option<&PlaybackAuth>,
) -> std::result::Result<AccessToken, TokenError> {
    let mut req = client
        .post("https://gql.twitch.tv/gql")
        .header("Client-ID", auth.map(|a| a.client_id.as_str()).unwrap_or(WEB_CLIENT_ID));
    if let Some(dev) = device_id {
        req = req.header("X-Device-Id", dev);
    }
    if let Some(a) = auth {
        req = req.header("Authorization", format!("OAuth {}", a.token.trim_start_matches("oauth:")));
    }
    let resp = req
        .json(body)
        .send()
        .map_err(|e| TokenError::Transport(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(TokenError::Http(resp.status().as_u16()));
    }
    let v: Value = resp
        .json()
        .map_err(|e| TokenError::Transport(e.to_string()))?;
    parse_access_token(&v, field).ok_or(TokenError::MissingToken)
}

fn token_with_auth(
    client: &reqwest::blocking::Client,
    device_id: Option<&str>,
    body: &Value,
    field: &str,
    auths: &[PlaybackAuth],
) -> Result<AccessToken> {
    for auth in auths {
        match gql_as(client, device_id, body, Some(auth)) {
            Ok(v) => {
                if let Some(t) = parse_access_token(&v, field) {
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
    parse_access_token(&v, field).context("not available (offline, deleted or restricted)")
}

fn live_token_body(login: &str, player_type: &str, platform: &str) -> Value {
    json!({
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
    })
}

pub(crate) fn fetch_backup_access_token(
    client: &reqwest::blocking::Client,
    device_id: Option<&str>,
    login: &str,
    player_type: &str,
    platform: &str,
    auths: &[PlaybackAuth],
) -> std::result::Result<AccessToken, TokenError> {
    let body = live_token_body(login, player_type, platform);
    if auths.is_empty() {
        return gql_token_once(client, device_id, &body, "streamPlaybackAccessToken", None);
    }
    let mut last_err = TokenError::MissingToken;
    for auth in auths {
        match gql_token_once(client, device_id, &body, "streamPlaybackAccessToken", Some(auth)) {
            Ok(tok) => return Ok(tok),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

pub fn live_embed_access_token(
    client: &reqwest::blocking::Client,
    login: &str,
    auths: &[PlaybackAuth],
) -> Result<AccessToken> {
    let body = live_token_body(login, "embed", "web");
    token_with_auth(client, None, &body, "streamPlaybackAccessToken", auths)
        .map_err(|_| anyhow!("channel is offline or does not exist"))
}

pub fn live_recording_archive_id(
    client: &reqwest::blocking::Client,
    login: &str,
) -> Result<Option<String>> {
    let clean = login.replace('"', "");
    let query = format!(
        r#"query {{ user(login: "{clean}") {{ videos(first: 1, type: ARCHIVE) {{ edges {{ node {{ id status }} }} }} }} }}"#
    );
    let v = gql_as(client, None, &json!({ "query": query }), None)?;
    let node = &v["data"]["user"]["videos"]["edges"][0]["node"];
    if node["status"].as_str() == Some("RECORDING") {
        return Ok(node["id"].as_str().map(str::to_string));
    }
    Ok(None)
}

pub fn live_access_token(
    client: &reqwest::blocking::Client,
    device_id: &str,
    login: &str,
    player_type: &str,
    auths: &[PlaybackAuth],
) -> Result<AccessToken> {
    let platform = if player_type == "autoplay" { "android" } else { "web" };
    live_access_token_with_platform(client, device_id, login, player_type, platform, auths)
}

pub fn live_access_token_with_platform(
    client: &reqwest::blocking::Client,
    device_id: &str,
    login: &str,
    player_type: &str,
    platform: &str,
    auths: &[PlaybackAuth],
) -> Result<AccessToken> {
    let body = live_token_body(login, player_type, platform);
    token_with_auth(client, Some(device_id), &body, "streamPlaybackAccessToken", auths)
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
    token_with_auth(client, Some(device_id), &body, "videoPlaybackAccessToken", auths)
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
    live_backup_master_url(login, params, token, None, None)
}

pub fn live_backup_master_url(
    login: &str,
    params: &[(String, String)],
    token: &AccessToken,
    play_session_id: Option<&str>,
    player_type_override: Option<&str>,
) -> String {
    let mut url = url::Url::parse(&format!(
        "https://usher.ttvnw.net/api/channel/hls/{}.m3u8",
        login.to_lowercase()
    ))
    .expect("valid url");
    {
        let mut q = url.query_pairs_mut();
        for (k, v) in params {
            if (play_session_id.is_some() && k == "play_session_id")
                || (player_type_override.is_some() && k == "player_type")
            {
                continue;
            }
            q.append_pair(k, v);
        }
        if let Some(session_id) = play_session_id {
            q.append_pair("play_session_id", session_id);
        }
        if let Some(pt) = player_type_override {
            q.append_pair("player_type", pt);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_access_token_supports_nested_and_flat_shapes() {
        let nested = json!({
            "data": { "streamPlaybackAccessToken": { "value": "v1", "signature": "s1" } }
        });
        let tok = parse_access_token(&nested, "streamPlaybackAccessToken").unwrap();
        assert_eq!(tok.value, "v1");
        assert_eq!(tok.signature, "s1");

        let flat = json!({
            "streamPlaybackAccessToken": { "value": "v2", "signature": "s2" }
        });
        let tok = parse_access_token(&flat, "streamPlaybackAccessToken").unwrap();
        assert_eq!(tok.value, "v2");
        assert_eq!(tok.signature, "s2");
    }

    #[test]
    fn backup_master_url_sets_session_and_player_type_without_duplicates() {
        let params = vec![
            ("platform".to_string(), "web".to_string()),
            ("play_session_id".to_string(), "old".to_string()),
            ("player_type".to_string(), "popout".to_string()),
        ];
        let tok = AccessToken { value: "v".into(), signature: "s".into() };
        let built = live_backup_master_url("TestChan", &params, &tok, Some("newhex"), Some("site"));
        let parsed = url::Url::parse(&built).unwrap();
        let pairs: Vec<(String, String)> = parsed.query_pairs().map(|(k, v)| (k.into(), v.into())).collect();
        assert_eq!(pairs.iter().filter(|(k, _)| k == "play_session_id").count(), 1);
        assert_eq!(pairs.iter().filter(|(k, _)| k == "player_type").count(), 1);
        assert!(pairs.contains(&("play_session_id".into(), "newhex".into())));
        assert!(pairs.contains(&("player_type".into(), "site".into())));
    }
}
