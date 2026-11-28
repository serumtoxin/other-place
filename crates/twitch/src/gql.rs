use anyhow::{Result, bail};
use serde_json::{Value, json};

const CLIENT_ID: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";
const ANDROID_CLIENT_ID: &str = "kd1unb4b3q4t58fwlpcbzcbnm76a8fp";

async fn query(http: &reqwest::Client, q: &str, vars: Value) -> Result<Value> {
    query_with(http, CLIENT_ID, q, vars, false).await
}

fn device_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| (0..16).map(|_| format!("{:02x}", rand::random::<u8>())).collect())
}

async fn query_with(http: &reqwest::Client, client_id: &str, q: &str, vars: Value, as_device: bool) -> Result<Value> {
    let mut req = http.post("https://gql.twitch.tv/gql").header("Client-ID", client_id);
    if as_device {
        req = req.header("X-Device-Id", device_id());
    }
    let v: Value = req
        .json(&json!({ "query": q, "variables": vars }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if let Some(err) = v["errors"].as_array().and_then(|e| e.first()) {
        bail!("gql: {}", err["message"].as_str().unwrap_or("error"));
    }
    Ok(v["data"].clone())
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub struct StreamCard {
    pub login: String,
    pub display_name: String,
    pub avatar: String,
    pub title: String,
    pub viewers: u64,
    pub game: String,
    pub thumbnail: String,
    pub started_at: String,
    pub tags: Vec<String>,
}

const STREAM_FIELDS: &str = "title viewersCount createdAt previewImageURL(width: 440, height: 248) game { name } broadcaster { login displayName profileImageURL(width: 70) }";

fn stream_card(n: &Value) -> Option<StreamCard> {
    let b = &n["broadcaster"];
    Some(StreamCard {
        login: b["login"].as_str()?.to_string(),
        display_name: s(&b["displayName"]),
        avatar: s(&b["profileImageURL"]),
        title: s(&n["title"]),
        viewers: n["viewersCount"].as_u64().unwrap_or(0),
        game: s(&n["game"]["name"]),
        thumbnail: s(&n["previewImageURL"]),
        started_at: s(&n["createdAt"]),
        tags: n["freeformTags"].as_array().into_iter().flatten().filter_map(|t| t["name"].as_str().map(str::to_string)).collect(),
    })
}

fn edges(v: &Value) -> impl Iterator<Item = &Value> {
    v["edges"].as_array().into_iter().flatten().map(|e| &e["node"])
}

pub async fn top_streams(http: &reqwest::Client, count: u32) -> Result<Vec<StreamCard>> {
    let q = format!("query($n: Int) {{ streams(first: $n) {{ edges {{ node {{ {STREAM_FIELDS} }} }} }} }}");
    let d = query(http, &q, json!({ "n": count })).await?;
    Ok(edges(&d["streams"]).filter_map(stream_card).collect())
}

pub async fn top_100(http: &reqwest::Client) -> Result<Vec<StreamCard>> {
    let games = top_games(http, 8).await.unwrap_or_default();
    let mut all = top_streams(http, 30).await?;
    let lists = futures::future::join_all(games.iter().map(|g| game_streams(http, &g.name, 30, Some("VIEWER_COUNT")))).await;
    for (_, streams) in lists.into_iter().flatten() {
        all.extend(streams);
    }
    let mut seen = std::collections::HashSet::new();
    all.retain(|s| seen.insert(s.login.clone()));
    all.sort_by_key(|s| std::cmp::Reverse(s.viewers));
    all.truncate(100);
    Ok(all)
}

pub async fn streams_sorted(http: &reqwest::Client, sort: &str, language: Option<&str>) -> Result<Vec<StreamCard>> {
    let lang = language.map(|l| format!(", languages: [{l}]")).unwrap_or_default();
    let q = format!("query {{ streams(first: 30, options: {{sort: {sort}{lang}}}) {{ edges {{ node {{ {STREAM_FIELDS} }} }} }} }}");
    let d = query(http, &q, json!({})).await?;
    Ok(edges(&d["streams"]).filter_map(stream_card).collect())
}

pub async fn random_streams(http: &reqwest::Client) -> Result<Vec<StreamCard>> {
    use rand::seq::{IndexedRandom, SliceRandom};
    const SORTS: [&str; 3] = ["VIEWER_COUNT", "VIEWER_COUNT_ASC", "RECENT"];
    const LANGUAGES: [&str; 18] = ["EN", "EN", "EN", "ES", "ES", "DE", "FR", "PT", "RU", "JA", "KO", "IT", "PL", "TR", "ZH", "NL", "SV", "AR"];
    let mut picks: Vec<(&str, Option<&str>)> = SORTS.iter().map(|s| (*s, None)).collect();
    {
        let mut rng = rand::rng();
        for _ in 0..6 {
            let sort = if rand::random_bool(0.6) { "VIEWER_COUNT" } else { "RECENT" };
            picks.push((sort, Some(LANGUAGES.choose(&mut rng).unwrap())));
        }
    }
    let lists = futures::future::join_all(picks.iter().map(|(sort, lang)| streams_sorted(http, sort, *lang))).await;
    let mut all: Vec<StreamCard> = lists.into_iter().flatten().flatten().collect();
    if all.is_empty() {
        bail!("no streams");
    }
    let mut seen = std::collections::HashSet::new();
    all.retain(|s| seen.insert(s.login.clone()));
    all.shuffle(&mut rand::rng());
    Ok(all)
}

pub async fn random_category_streams(http: &reqwest::Client, pick: u64) -> Result<(Game, Vec<StreamCard>)> {
    let games = top_games(http, 100).await?;
    if games.is_empty() {
        bail!("no categories");
    }
    let game = &games[(pick % games.len() as u64) as usize];
    let sort = ["VIEWER_COUNT_ASC", "VIEWER_COUNT", "RECENT"][((pick / 101) % 3) as usize];
    game_streams(http, &game.name, 100, Some(sort)).await
}

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub box_art: String,
    pub viewers: u64,
}

pub async fn top_games(http: &reqwest::Client, count: u32) -> Result<Vec<Game>> {
    let q = "query($n: Int) { games(first: $n) { edges { node { id name boxArtURL(width: 188, height: 250) viewersCount } } } }";
    let d = query(http, q, json!({ "n": count })).await?;
    Ok(edges(&d["games"])
        .map(|g| Game {
            id: s(&g["id"]),
            name: s(&g["name"]),
            box_art: s(&g["boxArtURL"]),
            viewers: g["viewersCount"].as_u64().unwrap_or(0),
        })
        .collect())
}

pub async fn game_streams(http: &reqwest::Client, game: &str, count: u32, sort: Option<&str>) -> Result<(Game, Vec<StreamCard>)> {
    let options = sort.map(|s| format!("options: {{sort: {s}}}")).unwrap_or_default();
    let q = format!(
        "query($name: String, $n: Int) {{ game(name: $name) {{ id name boxArtURL(width: 188, height: 250) viewersCount streams(first: $n, {options}) {{ edges {{ node {{ {STREAM_FIELDS} }} }} }} }} }}"
    );
    let d = query(http, &q, json!({ "name": game, "n": count })).await?;
    let g = &d["game"];
    if g.is_null() {
        bail!("category not found");
    }
    let game = Game {
        id: s(&g["id"]),
        name: s(&g["name"]),
        box_art: s(&g["boxArtURL"]),
        viewers: g["viewersCount"].as_u64().unwrap_or(0),
    };
    Ok((game, edges(&g["streams"]).filter_map(stream_card).collect()))
}

pub async fn event_streams(http: &reqwest::Client, slug: &str) -> Result<Vec<StreamCard>> {
    let q = format!(
        "query($slug: String!, $n: Int!) {{ browsableCollection(input: {{slug: $slug}}) {{ streams(first: $n) {{ edges {{ node {{ {STREAM_FIELDS} }} }} }} }} }}"
    );
    let d = query_with(http, CLIENT_ID, &q, json!({ "slug": slug, "n": 100 }), true).await?;
    let c = &d["browsableCollection"];
    if c.is_null() || c["streams"].is_null() {
        bail!("no such event");
    }
    let mut out: Vec<StreamCard> = edges(&c["streams"]).filter_map(stream_card).collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.viewers));
    Ok(out)
}

pub async fn tagged_streams(http: &reqwest::Client, game: &str, tag: &str, count: u32) -> Result<Vec<StreamCard>> {
    let q = format!(
        "query($name: String, $n: Int, $tag: String!) {{ game(name: $name) {{ streams(first: $n, options: {{sort: VIEWER_COUNT, freeformTags: [$tag]}}) {{ edges {{ node {{ {STREAM_FIELDS} }} }} }} }} }}"
    );
    let d = query(http, &q, json!({ "name": game, "n": count, "tag": tag })).await?;
    Ok(edges(&d["game"]["streams"]).filter_map(stream_card).collect())
}

pub async fn search_categories(http: &reqwest::Client, text: &str) -> Result<Vec<Game>> {
    let q = r#"query($q: String!) { searchFor(userQuery: $q, platform: "web", options: {targets: [{index: GAME}]}) { games { edges { item { ... on Game { id name boxArtURL(width: 188, height: 250) viewersCount } } } } } }"#;
    let d = query(http, q, json!({ "q": text })).await?;
    let mut out: Vec<Game> = d["searchFor"]["games"]["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let g = &e["item"];
            let viewers = g["viewersCount"].as_u64().filter(|v| *v > 0)?;
            Some(Game { id: s(&g["id"]), name: g["name"].as_str()?.to_string(), box_art: s(&g["boxArtURL"]), viewers })
        })
        .collect();
    out.sort_by_key(|g| std::cmp::Reverse(g.viewers));
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelResult {
    pub login: String,
    pub display_name: String,
    pub avatar: String,
    pub followers: u64,
    pub live_viewers: Option<u64>,
    pub game: String,
}

pub async fn search_channels(http: &reqwest::Client, text: &str) -> Result<Vec<ChannelResult>> {
    let q = r#"query($q: String!) { searchFor(userQuery: $q, platform: "web", options: {targets: [{index: CHANNEL}]}) { channels { edges { item { ... on User { login displayName profileImageURL(width: 70) followers { totalCount } stream { viewersCount game { name } } } } } } } }"#;
    let d = query(http, q, json!({ "q": text })).await?;
    Ok(d["searchFor"]["channels"]["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let u = &e["item"];
            Some(ChannelResult {
                login: u["login"].as_str()?.to_string(),
                display_name: s(&u["displayName"]),
                avatar: s(&u["profileImageURL"]),
                followers: u["followers"]["totalCount"].as_u64().unwrap_or(0),
                live_viewers: u["stream"]["viewersCount"].as_u64(),
                game: s(&u["stream"]["game"]["name"]),
            })
        })
        .collect())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub description: String,
    pub avatar: String,
    pub banner: String,
    pub offline_image: String,
    pub created_at: String,
    pub partner: bool,
    pub affiliate: bool,
    pub followers: u64,
    pub stream: Option<StreamCard>,
    pub links: Vec<SocialLink>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SocialLink {
    pub platform: String,
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VodItem {
    pub id: String,
    pub title: String,
    pub length: f64,
    pub created_at: String,
    pub views: u64,
    pub thumbnail: String,
    pub game: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClipItem {
    pub slug: String,
    pub title: String,
    pub views: u64,
    pub duration: f64,
    pub created_at: String,
    pub thumbnail: String,
    pub curator: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScheduleItem {
    pub start: String,
    pub end: Option<String>,
    pub title: String,
    pub category: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelPage {
    pub profile: Profile,
    pub videos: Vec<VodItem>,
    pub highlights: Vec<VodItem>,
    pub clips: Vec<ClipItem>,
    pub schedule: Option<Vec<ScheduleItem>>,
}

fn vods(v: &Value) -> Vec<VodItem> {
    edges(v)
        .map(|n| VodItem {
            id: s(&n["id"]),
            title: s(&n["title"]),
            length: n["lengthSeconds"].as_f64().unwrap_or(0.0),
            created_at: s(&n["createdAt"]),
            views: n["viewCount"].as_u64().unwrap_or(0),
            thumbnail: s(&n["previewThumbnailURL"]),
            game: s(&n["game"]["name"]),
        })
        .collect()
}

pub async fn channel_page(http: &reqwest::Client, login: &str) -> Result<Option<ChannelPage>> {
    let q = format!(
        r#"query($login: String!) {{ user(login: $login) {{
            id login displayName description bannerImageURL offlineImageURL createdAt
            profileImageURL(width: 300) roles {{ isPartner isAffiliate }} followers {{ totalCount }}
            stream {{ {STREAM_FIELDS} freeformTags {{ name }} }}
            videos(first: 40, type: ARCHIVE, sort: TIME) {{ edges {{ node {{ id title lengthSeconds createdAt viewCount previewThumbnailURL(width: 320, height: 180) game {{ name }} }} }} }}
            highlights: videos(first: 24, type: HIGHLIGHT, sort: TIME) {{ edges {{ node {{ id title lengthSeconds createdAt viewCount previewThumbnailURL(width: 320, height: 180) game {{ name }} }} }} }}
            clips(first: 40, criteria: {{period: LAST_MONTH, sort: VIEWS_DESC}}) {{ edges {{ node {{ slug title viewCount durationSeconds createdAt thumbnailURL curator {{ displayName }} }} }} }}
        }} }}"#
    );
    let d = query(http, &q, json!({ "login": login.to_lowercase() })).await?;
    let u = &d["user"];
    if u.is_null() {
        return Ok(None);
    }
    let mut stream = None;
    if !u["stream"].is_null() {
        let mut n = u["stream"].clone();
        n["broadcaster"] = json!({"login": u["login"], "displayName": u["displayName"], "profileImageURL": u["profileImageURL"]});
        stream = stream_card(&n);
    }
    let (schedule, links) = futures::join!(channel_schedule(http, login), social_links(http, login));
    let profile = Profile {
        id: s(&u["id"]),
        login: s(&u["login"]),
        display_name: s(&u["displayName"]),
        description: s(&u["description"]),
        avatar: s(&u["profileImageURL"]),
        banner: s(&u["bannerImageURL"]),
        offline_image: s(&u["offlineImageURL"]),
        created_at: s(&u["createdAt"]),
        partner: u["roles"]["isPartner"].as_bool().unwrap_or(false),
        affiliate: u["roles"]["isAffiliate"].as_bool().unwrap_or(false),
        followers: u["followers"]["totalCount"].as_u64().unwrap_or(0),
        stream,
        links: links.unwrap_or_default(),
    };
    let clips = edges(&u["clips"])
        .map(|n| ClipItem {
            slug: s(&n["slug"]),
            title: s(&n["title"]),
            views: n["viewCount"].as_u64().unwrap_or(0),
            duration: n["durationSeconds"].as_f64().unwrap_or(0.0),
            created_at: s(&n["createdAt"]),
            thumbnail: s(&n["thumbnailURL"]),
            curator: s(&n["curator"]["displayName"]),
        })
        .collect();
    Ok(Some(ChannelPage {
        profile,
        videos: vods(&u["videos"]),
        highlights: vods(&u["highlights"]),
        clips,
        schedule: schedule.unwrap_or(None),
    }))
}

pub async fn social_links(http: &reqwest::Client, login: &str) -> Result<Vec<SocialLink>> {
    let q = "query($login: String!) { user(login: $login) { channel { socialMedias { name title url } } } }";
    let vars = json!({ "login": login.to_lowercase() });
    let mut d = query(http, q, vars.clone()).await;
    for _ in 0..3 {
        if d.is_ok() {
            break;
        }
        d = query_with(http, ANDROID_CLIENT_ID, q, vars.clone(), true).await;
    }
    let d = d?;
    Ok(d["user"]["channel"]["socialMedias"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let url = m["url"].as_str()?.trim();
            let lower = url.to_ascii_lowercase();
            if !lower.starts_with("https://") && !lower.starts_with("http://") {
                return None;
            }
            let platform = s(&m["name"]).to_lowercase();
            let title = m["title"].as_str().map(str::trim).filter(|t| !t.is_empty()).unwrap_or(&platform).to_string();
            Some(SocialLink { platform, title, url: url.to_string() })
        })
        .collect())
}

#[derive(Clone, Debug, PartialEq)]
pub struct PinnedMessage {
    pub id: String,
    pub pinned_by: String,
    pub ends_at_ms: Option<i64>,
    pub message: crate::irc::ChatMessage,
}

pub async fn pinned_message(http: &reqwest::Client, login: &str) -> Result<Option<PinnedMessage>> {
    let d = query(
        http,
        "query($login: String!) { channel(name: $login) { id pinnedChatMessages(first: 1) { edges { node {
            id endsAt pinnedBy { displayName }
            pinnedMessage { id sentAt sender { id login displayName chatColor }
                content { text fragments { text content { __typename ... on Emote { emoteID: id } } } } }
        } } } } }",
        json!({ "login": login.to_lowercase() }),
    )
    .await?;
    let Some(node) = d["channel"]["pinnedChatMessages"]["edges"].get(0).map(|e| &e["node"]) else { return Ok(None) };
    let m = &node["pinnedMessage"];
    if m.is_null() {
        return Ok(None);
    }
    let ms = |v: &Value| v.as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp_millis());
    let mut emotes = Vec::new();
    let mut at = 0;
    for f in m["content"]["fragments"].as_array().into_iter().flatten() {
        let len = f["text"].as_str().unwrap_or_default().chars().count();
        if let Some(id) = f["content"]["emoteID"].as_str().filter(|_| len > 0) {
            emotes.push(crate::irc::TwitchEmoteRange { id: id.to_string(), start: at, end: at + len - 1 });
        }
        at += len;
    }
    let sender = &m["sender"];
    let message = crate::irc::ChatMessage {
        id: s(&m["id"]),
        channel: login.to_lowercase(),
        room_id: d["channel"]["id"].as_str().map(str::to_string),
        user_id: s(&sender["id"]),
        login: s(&sender["login"]),
        display_name: s(&sender["displayName"]),
        color: sender["chatColor"].as_str().map(str::to_string),
        text: s(&m["content"]["text"]),
        emotes,
        timestamp_ms: ms(&m["sentAt"]).unwrap_or_default(),
        ..Default::default()
    };
    Ok(Some(PinnedMessage {
        id: s(&node["id"]),
        pinned_by: s(&node["pinnedBy"]["displayName"]),
        ends_at_ms: ms(&node["endsAt"]),
        message,
    }))
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveStatus {
    pub login: String,
    pub display_name: String,
    pub avatar: String,
    pub stream: Option<(String, String, String)>,
}

pub async fn live_status(http: &reqwest::Client, logins: &[String]) -> Result<Vec<LiveStatus>> {
    if logins.is_empty() {
        return Ok(Vec::new());
    }
    let d = query(
        http,
        "query($logins: [String!]) { users(logins: $logins) { login displayName profileImageURL(width: 70) stream { id title game { name } } } }",
        json!({ "logins": logins }),
    )
    .await?;
    Ok(d["users"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|u| {
            let login = u["login"].as_str()?.to_string();
            let s = &u["stream"];
            Some(LiveStatus {
                display_name: u["displayName"].as_str().unwrap_or(&login).to_string(),
                avatar: u["profileImageURL"].as_str().unwrap_or_default().to_string(),
                stream: s["id"].as_str().map(|id| {
                    (id.to_string(), s["title"].as_str().unwrap_or_default().to_string(), s["game"]["name"].as_str().unwrap_or_default().to_string())
                }),
                login,
            })
        })
        .collect())
}

pub async fn user_by_id(http: &reqwest::Client, id: &str) -> Result<Option<(String, String, String)>> {
    let d = query(http, "query($id: ID!) { user(id: $id) { login displayName profileImageURL(width: 50) } }", json!({ "id": id })).await?;
    let u = &d["user"];
    Ok(u["login"].as_str().map(|login| {
        (
            login.to_string(),
            u["displayName"].as_str().unwrap_or(login).to_string(),
            u["profileImageURL"].as_str().unwrap_or_default().to_string(),
        )
    }))
}

pub async fn stream_info(http: &reqwest::Client, login: &str) -> Result<(Option<Profile>, Option<StreamCard>)> {
    let q = format!(
        "query($login: String!) {{ user(login: $login) {{ id login displayName description profileImageURL(width: 150) followers {{ totalCount }} roles {{ isPartner isAffiliate }} createdAt stream {{ {STREAM_FIELDS} freeformTags {{ name }} }} }} }}"
    );
    let d = query(http, &q, json!({ "login": login.to_lowercase() })).await?;
    let u = &d["user"];
    if u.is_null() {
        return Ok((None, None));
    }
    let stream = if u["stream"].is_null() {
        None
    } else {
        let mut n = u["stream"].clone();
        n["broadcaster"] = json!({"login": u["login"], "displayName": u["displayName"], "profileImageURL": u["profileImageURL"]});
        stream_card(&n)
    };
    let profile = Profile {
        id: s(&u["id"]),
        login: s(&u["login"]),
        display_name: s(&u["displayName"]),
        description: s(&u["description"]),
        avatar: s(&u["profileImageURL"]),
        banner: String::new(),
        offline_image: String::new(),
        created_at: s(&u["createdAt"]),
        partner: u["roles"]["isPartner"].as_bool().unwrap_or(false),
        affiliate: u["roles"]["isAffiliate"].as_bool().unwrap_or(false),
        followers: u["followers"]["totalCount"].as_u64().unwrap_or(0),
        stream: None,
        links: Vec::new(),
    };
    Ok((Some(profile), stream))
}

pub async fn channel_schedule(http: &reqwest::Client, login: &str) -> Result<Option<Vec<ScheduleItem>>> {
    let q = "query($login: String!) { user(login: $login) { channel { schedule { segments { startAt endAt title categories { name } } } } } }";
    let d = query(http, q, json!({ "login": login.to_lowercase() })).await?;
    Ok(d["user"]["channel"]["schedule"]["segments"].as_array().map(|segs| {
        segs.iter()
            .map(|g| ScheduleItem {
                start: s(&g["startAt"]),
                end: g["endAt"].as_str().map(|x| x.to_string()),
                title: s(&g["title"]),
                category: g["categories"].as_array().and_then(|c| c.first()).map(|c| s(&c["name"])).unwrap_or_default(),
            })
            .collect()
    }))
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReplayComment {
    pub offset: f64,
    pub message: crate::irc::ChatMessage,
}

pub struct CommentPage {
    pub comments: Vec<ReplayComment>,
    pub has_more: bool,
}

pub async fn video_comments(http: &reqwest::Client, video_id: &str, offset_secs: u32) -> Result<CommentPage> {
    let q = r#"query($id: ID!, $offset: Int) { video(id: $id) { owner { id login } comments(contentOffsetSeconds: $offset) {
        edges { node { id contentOffsetSeconds createdAt commenter { id login displayName }
            message { userColor userBadges { setID version } fragments { text emote { emoteID } } } } }
        pageInfo { hasNextPage } } } }"#;
    let vars = json!({ "id": video_id, "offset": offset_secs });
    let d = query(http, q, vars).await?;
    let video = &d["video"];
    if video.is_null() {
        bail!("video not found");
    }
    let channel = s(&video["owner"]["login"]);
    let room_id = video["owner"]["id"].as_str().map(|x| x.to_string());
    let comments = &video["comments"];
    let edges = comments["edges"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::with_capacity(edges.len());
    for e in &edges {
        let n = &e["node"];
        let m = &n["message"];
        let mut text = String::new();
        let mut emotes = Vec::new();
        for f in m["fragments"].as_array().into_iter().flatten() {
            let t = f["text"].as_str().unwrap_or_default();
            let start = text.chars().count();
            text.push_str(t);
            if let Some(id) = f["emote"]["emoteID"].as_str() {
                let len = t.chars().count();
                if len > 0 {
                    emotes.push(crate::irc::TwitchEmoteRange { id: id.to_string(), start, end: start + len - 1 });
                }
            }
        }
        let badges = m["userBadges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                Some(crate::irc::BadgeRef { set: b["setID"].as_str()?.to_string(), version: b["version"].as_str()?.to_string() })
            })
            .collect();
        let created = n["createdAt"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.timestamp_millis())
            .unwrap_or(0);
        let commenter = &n["commenter"];
        out.push(ReplayComment {
            offset: n["contentOffsetSeconds"].as_f64().unwrap_or(0.0),
            message: crate::irc::ChatMessage {
                id: s(&n["id"]),
                channel: channel.clone(),
                room_id: room_id.clone(),
                user_id: s(&commenter["id"]),
                login: s(&commenter["login"]),
                display_name: s(&commenter["displayName"]),
                color: m["userColor"].as_str().map(|x| x.to_string()),
                badges,
                text,
                emotes,
                kind: crate::irc::MessageKind::Chat,
                system_text: None,
                timestamp_ms: created,
                bits: 0,
                first_message: false,
                highlighted: false,
                reply_to: None,
                historical: true,
                deleted: false,
                ..Default::default()
            },
        });
    }
    let has_more = comments["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
    Ok(CommentPage { comments: out, has_more })
}

pub async fn clip_source(http: &reqwest::Client, slug: &str) -> Result<Option<(String, f64)>> {
    let q = "query($slug: ID!) { clip(slug: $slug) { videoOffsetSeconds video { id } } }";
    let d = query(http, q, json!({ "slug": slug })).await?;
    let clip = &d["clip"];
    Ok(match (clip["video"]["id"].as_str(), clip["videoOffsetSeconds"].as_f64()) {
        (Some(id), Some(off)) => Some((id.to_string(), off)),
        _ => None,
    })
}

pub async fn channel_videos(http: &reqwest::Client, login: &str, kind: &str, sort: &str) -> Result<Vec<VodItem>> {
    let q = format!(
        "query($login: String!) {{ user(login: $login) {{ videos(first: 40, type: {kind}, sort: {sort}) {{ edges {{ node {{ id title lengthSeconds createdAt viewCount previewThumbnailURL(width: 320, height: 180) game {{ name }} }} }} }} }} }}"
    );
    let d = query(http, &q, json!({ "login": login.to_lowercase() })).await?;
    Ok(vods(&d["user"]["videos"]))
}

pub async fn channel_clips(http: &reqwest::Client, login: &str, period: &str, sort: &str) -> Result<Vec<ClipItem>> {
    let q = format!(
        "query($login: String!) {{ user(login: $login) {{ clips(first: 40, criteria: {{period: {period}, sort: {sort}}}) {{ edges {{ node {{ slug title viewCount durationSeconds createdAt thumbnailURL curator {{ displayName }} }} }} }} }} }}"
    );
    let d = query(http, &q, json!({ "login": login.to_lowercase() })).await?;
    Ok(edges(&d["user"]["clips"])
        .map(|n| ClipItem {
            slug: s(&n["slug"]),
            title: s(&n["title"]),
            views: n["viewCount"].as_u64().unwrap_or(0),
            duration: n["durationSeconds"].as_f64().unwrap_or(0.0),
            created_at: s(&n["createdAt"]),
            thumbnail: s(&n["thumbnailURL"]),
            curator: s(&n["curator"]["displayName"]),
        })
        .collect())
}
