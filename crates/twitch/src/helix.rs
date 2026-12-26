use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub const SCOPES: &str = "user:read:follows user:read:emotes chat:read chat:edit user:write:chat";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Token {
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub user_id: String,
    pub login: String,
    #[serde(default)]
    pub scopes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
}

#[derive(Deserialize)]
struct Validation {
    login: String,
    user_id: String,
    #[serde(default)]
    scopes: Vec<String>,
}

pub async fn start_device_flow(http: &reqwest::Client, client_id: &str) -> Result<DeviceCode> {
    let resp = http
        .post("https://id.twitch.tv/oauth2/device")
        .form(&[("client_id", client_id), ("scopes", SCOPES)])
        .send()
        .await?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        bail!("device authorization failed: {text}");
    }
    Ok(resp.json().await?)
}

pub async fn poll_device_flow(http: &reqwest::Client, client_id: &str, code: &DeviceCode) -> Result<Token> {
    let deadline = std::time::Instant::now() + Duration::from_secs(code.expires_in);
    let interval = Duration::from_secs(code.interval.max(1));
    loop {
        if std::time::Instant::now() > deadline {
            bail!("the login code expired, please try again");
        }
        tokio::time::sleep(interval).await;
        let resp = http
            .post("https://id.twitch.tv/oauth2/token")
            .form(&[
                ("client_id", client_id),
                ("scopes", SCOPES),
                ("device_code", code.device_code.as_str()),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ])
            .send()
            .await?;
        if resp.status().is_success() {
            let t: TokenResponse = resp.json().await?;
            return token_from_access(http, client_id, t.access_token, t.refresh_token).await;
        }
        let text = resp.text().await.unwrap_or_default();
        if text.contains("authorization_pending") || text.contains("slow_down") {
            continue;
        }
        bail!("login failed: {text}");
    }
}

pub async fn token_from_access(
    http: &reqwest::Client,
    client_id: &str,
    access_token: String,
    refresh_token: Option<String>,
) -> Result<Token> {
    let v = validate(http, &access_token).await?;
    Ok(Token {
        client_id: client_id.to_string(),
        access_token,
        refresh_token,
        user_id: v.user_id,
        login: v.login,
        scopes: v.scopes,
    })
}

async fn validate(http: &reqwest::Client, access_token: &str) -> Result<Validation> {
    let resp = http
        .get("https://id.twitch.tv/oauth2/validate")
        .header("Authorization", format!("OAuth {}", access_token.trim_start_matches("oauth:")))
        .send()
        .await?;
    if !resp.status().is_success() {
        bail!("token is invalid or expired");
    }
    Ok(resp.json().await?)
}

pub async fn ensure_valid(http: &reqwest::Client, token: &Token) -> Result<Token> {
    if let Ok(v) = validate(http, &token.access_token).await {
        return Ok(Token { scopes: v.scopes, ..token.clone() });
    }
    let refresh = token.refresh_token.as_deref().context("session expired, please log in again")?;
    let resp = http
        .post("https://id.twitch.tv/oauth2/token")
        .form(&[
            ("client_id", token.client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
        ])
        .send()
        .await?;
    if !resp.status().is_success() {
        bail!("session expired, please log in again");
    }
    let t: TokenResponse = resp.json().await?;
    let refresh_token = t.refresh_token.or(token.refresh_token.clone());
    match token_from_access(http, &token.client_id, t.access_token.clone(), refresh_token.clone()).await {
        Ok(renewed) => Ok(renewed),
        Err(_) => Ok(Token { access_token: t.access_token, refresh_token, ..token.clone() }),
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct User {
    pub id: String,
    pub login: String,
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub profile_image_url: String,
    #[serde(default)]
    pub offline_image_url: String,
    #[serde(default)]
    pub broadcaster_type: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct FollowedChannel {
    pub broadcaster_id: String,
    pub broadcaster_login: String,
    pub broadcaster_name: String,
    pub followed_at: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Stream {
    pub id: String,
    pub user_id: String,
    pub user_login: String,
    pub user_name: String,
    #[serde(default)]
    pub game_name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub viewer_count: u64,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub thumbnail_url: String,
}

impl Stream {
    pub fn thumbnail(&self, w: u32, h: u32) -> String {
        self.thumbnail_url
            .replace("{width}", &w.to_string())
            .replace("{height}", &h.to_string())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Video {
    pub id: String,
    pub user_id: String,
    pub user_login: String,
    pub user_name: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub created_at: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub thumbnail_url: String,
    #[serde(default)]
    pub view_count: u64,
    pub duration: String,
    #[serde(rename = "type", default)]
    pub kind: String,
}

impl Video {
    pub fn thumbnail(&self, w: u32, h: u32) -> String {
        self.thumbnail_url
            .replace("%{width}", &w.to_string())
            .replace("%{height}", &h.to_string())
            .replace("{width}", &w.to_string())
            .replace("{height}", &h.to_string())
    }

    pub fn duration_secs(&self) -> f64 {
        parse_twitch_duration(&self.duration)
    }
}

pub fn parse_twitch_duration(s: &str) -> f64 {
    let mut total = 0.0;
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
        } else {
            let n: f64 = num.parse().unwrap_or(0.0);
            num.clear();
            total += match c {
                'h' => n * 3600.0,
                'm' => n * 60.0,
                's' => n,
                _ => 0.0,
            };
        }
    }
    total
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Clip {
    pub id: String,
    pub url: String,
    pub broadcaster_id: String,
    pub broadcaster_name: String,
    #[serde(default)]
    pub creator_name: String,
    pub title: String,
    #[serde(default)]
    pub view_count: u64,
    pub created_at: String,
    #[serde(default)]
    pub thumbnail_url: String,
    #[serde(default)]
    pub duration: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ScheduleCategory {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ScheduleSegment {
    pub id: String,
    pub start_time: String,
    pub end_time: Option<String>,
    #[serde(default)]
    pub title: String,
    pub canceled_until: Option<String>,
    pub category: Option<ScheduleCategory>,
    #[serde(default)]
    pub is_recurring: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Vacation {
    pub start_time: String,
    pub end_time: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Default)]
pub struct Schedule {
    #[serde(default)]
    pub segments: Option<Vec<ScheduleSegment>>,
    pub vacation: Option<Vacation>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct BadgeVersion {
    pub id: String,
    pub image_url_1x: String,
    pub image_url_2x: String,
    pub image_url_4x: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct BadgeSet {
    pub set_id: String,
    pub versions: Vec<BadgeVersion>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct HelixEmote {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub format: Vec<String>,
    #[serde(default)]
    pub emote_type: Option<String>,
    #[serde(default)]
    pub owner_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct SearchChannel {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub broadcaster_login: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub is_live: bool,
    #[serde(default)]
    pub thumbnail_url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub game_name: String,
}

/// A channel search row as the app displays it (Helix `search/channels`).
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelResult {
    pub login: String,
    pub display_name: String,
    pub avatar: String,
    pub live: bool,
    pub game: String,
}

impl SearchChannel {
    pub fn into_result(self) -> Option<ChannelResult> {
        let login = self.broadcaster_login.trim().to_lowercase();
        if login.is_empty() {
            return None;
        }
        let display_name = if self.display_name.trim().is_empty() {
            login.clone()
        } else {
            self.display_name
        };
        Some(ChannelResult {
            login,
            display_name,
            avatar: self.thumbnail_url,
            live: self.is_live,
            game: self.game_name,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct SearchCategory {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub box_art_url: String,
}

impl SearchCategory {
    pub fn box_art(&self, width: u32, height: u32) -> String {
        self.box_art_url
            .replace("{width}", &width.to_string())
            .replace("{height}", &height.to_string())
    }
}

#[derive(Deserialize)]
struct Page<T> {
    data: T,
    #[serde(default)]
    pagination: Option<Pagination>,
}

#[derive(Deserialize, Default)]
struct Pagination {
    cursor: Option<String>,
}

#[derive(Clone)]
pub struct Helix {
    http: reqwest::Client,
    token: Token,
    base: String,
}

const HELIX_API: &str = "https://api.twitch.tv/helix";

impl Helix {
    pub fn new(http: reqwest::Client, token: Token) -> Self {
        Self { http, token, base: HELIX_API.to_string() }
    }

    pub fn token(&self) -> &Token {
        &self.token
    }

    pub fn can_send_chat(&self) -> bool {
        self.token.scopes.iter().any(|s| s == "user:write:chat")
    }

    pub async fn send_chat_message(&self, broadcaster_id: &str, message: &str, reply_parent: Option<&str>) -> Result<String> {
        let mut body = serde_json::json!({
            "broadcaster_id": broadcaster_id,
            "sender_id": self.token.user_id,
            "message": message,
        });
        if let Some(r) = reply_parent {
            body["reply_parent_message_id"] = r.into();
        }
        let resp = self
            .http
            .post("https://api.twitch.tv/helix/chat/messages")
            .header("Client-Id", &self.token.client_id)
            .bearer_auth(self.token.access_token.trim_start_matches("oauth:"))
            .json(&body)
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        if !status.is_success() || v["data"][0]["is_sent"].as_bool() != Some(true) {
            log::warn!("send chat message: HTTP {status} {text}");
        }
        if !status.is_success() {
            bail!("{}", v["message"].as_str().unwrap_or(status.as_str()));
        }
        let d = &v["data"][0];
        if d["is_sent"].as_bool() == Some(true) {
            Ok(d["message_id"].as_str().unwrap_or_default().to_string())
        } else {
            let reason = d["drop_reason"]["message"].as_str().unwrap_or("Twitch did not send the message");
            if d["drop_reason"]["code"].as_str() == Some("msg_rejected") {
                bail!("{reason} (Twitch rejected it without a reason. This happens when sending through a VPN or proxy: turn it off or split-tunnel Other Place.)")
            }
            bail!("{reason}")
        }
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<Page<T>> {
        let resp = self
            .http
            .get(format!("{}/{path}", self.base))
            .query(query)
            .header("Client-Id", &self.token.client_id)
            .bearer_auth(self.token.access_token.trim_start_matches("oauth:"))
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            bail!("helix {path}: {status} {text}");
        }
        Ok(resp.json().await?)
    }

    async fn get_all<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)], max: usize) -> Result<Vec<T>> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut q: Vec<(&str, String)> = query.to_vec();
            q.push(("first", "100".into()));
            if let Some(c) = &cursor {
                q.push(("after", c.clone()));
            }
            let page: Page<Vec<T>> = self.get(path, &q).await?;
            let n = page.data.len();
            out.extend(page.data);
            cursor = page.pagination.and_then(|p| p.cursor).filter(|c| !c.is_empty());
            if cursor.is_none() || n == 0 || out.len() >= max {
                return Ok(out);
            }
        }
    }

    pub async fn users_by_id(&self, ids: &[String]) -> Result<Vec<User>> {
        let mut out = Vec::new();
        for chunk in ids.chunks(100) {
            let q: Vec<(&str, String)> = chunk.iter().map(|id| ("id", id.clone())).collect();
            let page: Page<Vec<User>> = self.get("users", &q).await?;
            out.extend(page.data);
        }
        Ok(out)
    }

    pub async fn user_by_login(&self, login: &str) -> Result<Option<User>> {
        let page: Page<Vec<User>> = self.get("users", &[("login", login.to_lowercase())]).await?;
        Ok(page.data.into_iter().next())
    }

    pub async fn followed_channels(&self) -> Result<Vec<FollowedChannel>> {
        self.get_all("channels/followed", &[("user_id", self.token.user_id.clone())], 5000)
            .await
    }

    pub async fn followed_streams(&self) -> Result<Vec<Stream>> {
        self.get_all("streams/followed", &[("user_id", self.token.user_id.clone())], 1000)
            .await
    }

    pub async fn streams_by_login(&self, logins: &[String]) -> Result<Vec<Stream>> {
        let mut out = Vec::new();
        for chunk in logins.chunks(100) {
            let q: Vec<(&str, String)> = chunk.iter().map(|l| ("user_login", l.clone())).collect();
            let page: Page<Vec<Stream>> = self.get("streams", &q).await?;
            out.extend(page.data);
        }
        Ok(out)
    }

    pub async fn videos(&self, user_id: &str, kind: &str, max: usize) -> Result<Vec<Video>> {
        self.get_all(
            "videos",
            &[("user_id", user_id.to_string()), ("type", kind.to_string())],
            max,
        )
        .await
    }

    pub async fn video(&self, id: &str) -> Result<Option<Video>> {
        let page: Page<Vec<Video>> = self.get("videos", &[("id", id.to_string())]).await?;
        Ok(page.data.into_iter().next())
    }

    pub async fn clips(&self, broadcaster_id: &str, max: usize) -> Result<Vec<Clip>> {
        let started = (chrono::Utc::now() - chrono::Duration::days(365)).to_rfc3339();
        self.get_all(
            "clips",
            &[("broadcaster_id", broadcaster_id.to_string()), ("started_at", started)],
            max,
        )
        .await
    }

    pub async fn schedule(&self, broadcaster_id: &str) -> Result<Option<Schedule>> {
        match self
            .get::<Schedule>("schedule", &[("broadcaster_id", broadcaster_id.to_string()), ("first", "25".into())])
            .await
        {
            Ok(p) => Ok(Some(p.data)),
            Err(e) if e.to_string().contains("404") => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn global_badges(&self) -> Result<Vec<BadgeSet>> {
        Ok(self.get::<Vec<BadgeSet>>("chat/badges/global", &[]).await?.data)
    }

    pub async fn channel_badges(&self, broadcaster_id: &str) -> Result<Vec<BadgeSet>> {
        Ok(self
            .get::<Vec<BadgeSet>>("chat/badges", &[("broadcaster_id", broadcaster_id.to_string())])
            .await?
            .data)
    }

    pub async fn global_emotes(&self) -> Result<Vec<HelixEmote>> {
        Ok(self.get::<Vec<HelixEmote>>("chat/emotes/global", &[]).await?.data)
    }

    pub async fn channel_emotes(&self, broadcaster_id: &str) -> Result<Vec<HelixEmote>> {
        Ok(self
            .get::<Vec<HelixEmote>>("chat/emotes", &[("broadcaster_id", broadcaster_id.to_string())])
            .await?
            .data)
    }

    pub async fn user_emotes(&self, broadcaster_id: Option<&str>) -> Result<Vec<HelixEmote>> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut q = vec![("user_id", self.token.user_id.clone())];
            if let Some(b) = broadcaster_id {
                q.push(("broadcaster_id", b.to_string()));
            }
            if let Some(c) = &cursor {
                q.push(("after", c.clone()));
            }
            let page: Page<Vec<HelixEmote>> = self.get("chat/emotes/user", &q).await?;
            let n = page.data.len();
            out.extend(page.data);
            cursor = page.pagination.and_then(|p| p.cursor).filter(|c| !c.is_empty());
            if cursor.is_none() || n == 0 || out.len() > 20_000 {
                return Ok(out);
            }
        }
    }

    pub async fn search_channels(&self, query: &str) -> Result<Vec<SearchChannel>> {
        Ok(self
            .get::<Vec<SearchChannel>>("search/channels", &[("query", query.to_string()), ("first", "20".into())])
            .await?
            .data)
    }

    pub async fn search_categories(&self, query: &str) -> Result<Vec<SearchCategory>> {
        Ok(self
            .get::<Vec<SearchCategory>>("search/categories", &[("query", query.to_string()), ("first", "20".into())])
            .await?
            .data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::oneshot;

    #[test]
    fn durations() {
        assert_eq!(super::parse_twitch_duration("3h8m33s"), 11313.0);
        assert_eq!(super::parse_twitch_duration("45s"), 45.0);
    }

    fn token() -> Token {
        Token {
            client_id: "client-id".into(),
            access_token: "oauth:token".into(),
            refresh_token: None,
            user_id: "1".into(),
            login: "me".into(),
            scopes: Vec::new(),
        }
    }

    async fn serve(status: &str, body: &str) -> (Helix, oneshot::Receiver<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let (tx, rx) = oneshot::channel();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap();
            let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        });
        let helix = Helix { http: reqwest::Client::new(), token: token(), base: format!("http://{addr}") };
        (helix, rx)
    }

    #[tokio::test]
    async fn search_channels_parses_live_and_offline_results() {
        let body = r#"{"data":[
            {"id":"1","broadcaster_login":"Lirik","display_name":"LIRIK","game_name":"Just Chatting","title":"live","thumbnail_url":"https://example/pfp.png","is_live":true},
            {"id":"2","broadcaster_login":"offline_friend","display_name":"","game_name":"","thumbnail_url":"","is_live":false}
        ]}"#;
        let (helix, rx) = serve("200 OK", body).await;
        let found = helix.search_channels("lirik").await.unwrap();
        assert_eq!(found.len(), 2);
        let live = found[0].clone().into_result().unwrap();
        assert_eq!(live.login, "lirik");
        assert_eq!(live.display_name, "LIRIK");
        assert_eq!(live.avatar, "https://example/pfp.png");
        assert!(live.live);
        assert_eq!(live.game, "Just Chatting");
        let offline = found[1].clone().into_result().unwrap();
        assert!(!offline.live);
        assert_eq!(offline.display_name, "offline_friend");
        let req = rx.await.unwrap();
        assert!(req.starts_with("GET /search/channels?"), "{req}");
        assert!(req.contains("query=lirik"), "{req}");
        assert!(req.contains("first=20"), "{req}");
        assert!(req.to_lowercase().contains("authorization: bearer token"), "{req}");
        assert!(req.to_lowercase().contains("client-id: client-id"), "{req}");
    }

    #[tokio::test]
    async fn search_channels_empty_response_is_empty_not_an_error() {
        let (helix, _rx) = serve("200 OK", r#"{"data":[]}"#).await;
        let found = helix.search_channels("nobodyhere").await.unwrap();
        assert!(found.is_empty());
    }

    #[tokio::test]
    async fn search_channels_http_error_is_an_error_not_empty_results() {
        let (helix, _rx) = serve("401 Unauthorized", r#"{"error":"Unauthorized","status":401,"message":"Invalid OAuth token"}"#).await;
        let err = helix.search_channels("lirik").await.unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("search/channels"), "{text}");
        assert!(text.contains("401 Unauthorized"), "{text}");
        assert!(text.contains("Invalid OAuth token"), "{text}");
    }

    #[tokio::test]
    async fn search_channels_invalid_json_is_an_error() {
        let (helix, _rx) = serve("200 OK", "not json").await;
        assert!(helix.search_channels("lirik").await.is_err());
    }

    #[tokio::test]
    async fn search_categories_parses_and_sizes_box_art() {
        let body = r#"{"data":[
            {"id":"509658","name":"Just Chatting","box_art_url":"https://static-cdn.jtvnw.net/ttv-boxart/509658-{width}x{height}.jpg"},
            {"id":"","name":"","box_art_url":""}
        ]}"#;
        let (helix, rx) = serve("200 OK", body).await;
        let found = helix.search_categories("just chat").await.unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].id, "509658");
        assert_eq!(found[0].name, "Just Chatting");
        assert_eq!(found[0].box_art(188, 250), "https://static-cdn.jtvnw.net/ttv-boxart/509658-188x250.jpg");
        let req = rx.await.unwrap();
        assert!(req.starts_with("GET /search/categories?"), "{req}");
        assert!(req.contains("query=just"), "{req}");
    }

    #[tokio::test]
    async fn search_categories_http_error_is_an_error() {
        let (helix, _rx) = serve("500 Internal Server Error", r#"{"error":"Internal Server Error","status":500,"message":"boom"}"#).await;
        assert!(helix.search_categories("fortnite").await.is_err());
    }

    #[test]
    fn blank_channel_logins_are_skipped() {
        let blank = SearchChannel {
            id: "1".into(),
            broadcaster_login: "  ".into(),
            display_name: "Someone".into(),
            is_live: false,
            thumbnail_url: String::new(),
            title: String::new(),
            game_name: String::new(),
        };
        assert!(blank.into_result().is_none());
    }
}
