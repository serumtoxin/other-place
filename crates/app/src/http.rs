use std::sync::Arc;

use futures::AsyncReadExt;
use futures::future::BoxFuture;
use gpui::http_client::{AsyncBody, HttpClient, Request, Response, Url};
use http::HeaderValue;

pub(crate) fn cacheable(url: &str) -> bool {
    const HOSTS: [&str; 9] = [
        "static-cdn.jtvnw.net/emoticons/",
        "static-cdn.jtvnw.net/badges/",
        "cdn.7tv.app/",
        "cdn.betterttv.net/",
        "cdn.frankerfacez.com/",
        "fourtf.com/chatterino/badges/",
        "static-cdn.jtvnw.net/ttv-boxart/",
        "static-cdn.jtvnw.net/jtv_user_pictures/",
        "static-cdn.jtvnw.net/user-default-pictures",
    ];
    HOSTS.iter().any(|h| url.contains(h))
}

fn cache_dir() -> Option<std::path::PathBuf> {
    static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = crate::storage::cache_dir()?.join("images");
        std::fs::create_dir_all(&dir).ok()?;
        let size: u64 = std::fs::read_dir(&dir)
            .map(|rd| rd.filter_map(|e| e.ok()?.metadata().ok()).map(|m| m.len()).sum())
            .unwrap_or(0);
        if size > 300 * 1024 * 1024 {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).ok()?;
        }
        Some(dir)
    })
    .clone()
}

fn cache_path(url: &str) -> Option<std::path::PathBuf> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    Some(cache_dir()?.join(format!("{:016x}", h.finish())))
}

pub struct ReqwestClient {
    client: reqwest::Client,
    user_agent: HeaderValue,
}

impl ReqwestClient {
    pub fn new() -> Arc<Self> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("other-place/", env!("CARGO_PKG_VERSION")))
            .pool_max_idle_per_host(16)
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("http client");
        Arc::new(Self {
            client,
            user_agent: HeaderValue::from_static(concat!("other-place/", env!("CARGO_PKG_VERSION"))),
        })
    }
}

impl HttpClient for ReqwestClient {
    fn type_name(&self) -> &'static str {
        "ReqwestClient"
    }

    fn user_agent(&self) -> Option<&HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(&self, req: Request<AsyncBody>) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let client = self.client.clone();
        Box::pin(crate::runtime::spawn(async move {
            let (parts, mut body) = req.into_parts();
            let url = parts.uri.to_string();
            let cache = (parts.method == http::Method::GET && cacheable(&url)).then(|| cache_path(&url)).flatten();
            if let Some(path) = cache.as_ref() {
                if let Ok(data) = tokio::fs::read(path).await {
                    return Ok(Response::builder().status(200).body(AsyncBody::from(data))?);
                }
            }
            let mut bytes = Vec::new();
            body.read_to_end(&mut bytes).await?;
            let mut builder = client.request(parts.method, parts.uri.to_string());
            for (k, v) in parts.headers.iter() {
                builder = builder.header(k, v);
            }
            if !bytes.is_empty() {
                builder = builder.body(bytes);
            }
            let resp = builder.send().await?;
            let mut out = Response::builder().status(resp.status().as_u16());
            for (k, v) in resp.headers().iter() {
                out = out.header(k, v);
            }
            let ok = resp.status().is_success();
            let data = resp.bytes().await?;
            if let (true, Some(path)) = (ok, cache) {
                let data = data.clone();
                tokio::spawn(async move {
                    let tmp = path.with_extension("tmp");
                    if tokio::fs::write(&tmp, &data).await.is_ok() {
                        let _ = tokio::fs::rename(&tmp, &path).await;
                    }
                });
            }
            Ok(out.body(AsyncBody::from(data.to_vec()))?)
        }))
    }
}
