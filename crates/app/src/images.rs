use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::AsyncReadExt;
use gpui::{
    App, AppContext, AsyncApp, Asset, Context, Entity, EntityId, ImageCache, ImageCacheError, ImgResourceLoader,
    IntoElement, RenderImage, Resource, SharedString, SharedUri, Styled, Task, WeakEntity, Window, canvas,
};
use image::{AnimationDecoder, Frame, ImageFormat};
use smallvec::{SmallVec, smallvec};

const DECODED_BUDGET: usize = 24 << 20;
const RAW_BUDGET: usize = 12 << 20;
const IDLE: Duration = Duration::from_secs(90);
const CHECK_EVERY: Duration = Duration::from_secs(20);

type Loaded = Result<Arc<RenderImage>, ImageCacheError>;

enum State {
    Loading,
    Ready(Loaded),
}

struct Item {
    state: State,
    seen: u64,
    used: Instant,
    bytes: usize,
    waiting: SmallVec<[EntityId; 2]>,
}

pub struct ImageStore {
    items: HashMap<u64, Item>,
    decoded: usize,
    limit: usize,
    raw: HashMap<u64, Arc<[u8]>>,
    raw_order: VecDeque<u64>,
    raw_bytes: usize,
    stamp: u64,
    painted: u64,
    sweeping: bool,
}

thread_local! {
    static STORE: RefCell<Option<Entity<ImageStore>>> = const { RefCell::new(None) };
}

fn store() -> Option<Entity<ImageStore>> {
    STORE.with_borrow(|s| s.clone())
}

pub fn init(cx: &mut App) {
    let store = cx.new(|_| ImageStore {
        items: HashMap::new(),
        decoded: 0,
        limit: DECODED_BUDGET,
        raw: HashMap::new(),
        raw_order: VecDeque::new(),
        raw_bytes: 0,
        stamp: 0,
        painted: 0,
        sweeping: false,
    });
    STORE.with_borrow_mut(|s| *s = Some(store.clone()));
    let weak = store.downgrade();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(CHECK_EVERY).await;
            let Ok(idle) = weak.update(cx, |s, _| s.has_idle()) else { break };
            if idle {
                ImageStore::sweep(weak.clone(), cx).await;
            }
        }
    })
    .detach();
}

pub fn stop() {
    STORE.with_borrow_mut(|s| s.take());
}

pub fn img(source: impl Into<SharedString>) -> gpui::Img {
    let i = gpui::img(source.into());
    match store() {
        Some(store) => i.image_cache(&store),
        None => i,
    }
}

pub fn load(url: &SharedUri, window: &mut Window, cx: &mut App) -> Option<Loaded> {
    let store = store()?;
    store.update(cx, |s, cx| s.load(&Resource::Uri(url.clone()), window, cx))
}

pub fn painted() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |_, _, _, cx| {
            if let Some(store) = store() {
                store.update(cx, |s, _| s.painted = s.stamp);
            }
        },
    )
    .absolute()
    .size_0()
}

impl ImageStore {
    fn has_idle(&self) -> bool {
        !self.sweeping && self.items.values().any(|it| it.used.elapsed() >= IDLE)
    }

    async fn sweep(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let Ok(stamp) = this.update(cx, |s, cx| {
            s.sweeping = true;
            s.stamp += 1;
            cx.refresh_windows();
            s.stamp
        }) else {
            return;
        };
        for _ in 0..40 {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            match this.update(cx, |s, cx| (s.painted >= stamp).then(|| s.evict(stamp, cx))) {
                Ok(Some(())) | Err(_) => break,
                Ok(None) => {}
            }
        }
        this.update(cx, |s, _| s.sweeping = false).ok();
    }

    fn evict(&mut self, stamp: u64, cx: &mut App) {
        let mut off: Vec<(u64, Instant)> = self
            .items
            .iter()
            .filter(|(_, it)| it.seen < stamp && matches!(it.state, State::Ready(_)))
            .map(|(k, it)| (*k, it.used))
            .collect();
        off.sort_by_key(|&(_, used)| used);
        for (key, used) in off {
            if self.decoded <= DECODED_BUDGET && used.elapsed() < IDLE {
                break;
            }
            let Some(item) = self.items.remove(&key) else { continue };
            self.decoded -= item.bytes;
            if let State::Ready(Ok(image)) = item.state {
                cx.drop_image(image, None);
            }
        }
        self.limit = if self.decoded > DECODED_BUDGET { self.decoded + DECODED_BUDGET / 4 } else { DECODED_BUDGET };
    }

    fn finish(&mut self, key: u64, result: Loaded, raw: Option<Arc<[u8]>>, cx: &mut Context<Self>) {
        let Some(item) = self.items.get_mut(&key) else { return };
        let bytes = result.as_ref().map_or(0, |img| decoded_size(img));
        item.bytes = bytes;
        item.state = State::Ready(result);
        self.decoded += bytes;
        let app: &mut App = cx;
        for view in std::mem::take(&mut item.waiting) {
            app.notify(view);
        }
        if let Some(raw) = raw {
            self.keep_raw(key, raw);
        }
        if self.decoded > self.limit && !self.sweeping {
            cx.spawn(async move |this, cx| Self::sweep(this, cx).await).detach();
        }
    }

    fn keep_raw(&mut self, key: u64, raw: Arc<[u8]>) {
        if raw.len() > RAW_BUDGET / 8 || self.raw.contains_key(&key) {
            return;
        }
        self.raw_bytes += raw.len();
        self.raw.insert(key, raw);
        self.raw_order.push_back(key);
        while self.raw_bytes > RAW_BUDGET {
            let Some(old) = self.raw_order.pop_front() else { break };
            if let Some(b) = self.raw.remove(&old) {
                self.raw_bytes -= b.len();
            }
        }
    }

    fn take_raw(&mut self, key: u64) -> Option<Arc<[u8]>> {
        let raw = self.raw.remove(&key)?;
        self.raw_bytes -= raw.len();
        self.raw_order.retain(|k| *k != key);
        Some(raw)
    }
}

impl ImageCache for ImageStore {
    fn load(&mut self, resource: &Resource, window: &mut Window, cx: &mut App) -> Option<Loaded> {
        let key = {
            let mut h = DefaultHasher::new();
            resource.hash(&mut h);
            h.finish()
        };
        let stamp = self.stamp;
        if let Some(item) = self.items.get_mut(&key) {
            item.seen = stamp;
            item.used = Instant::now();
            return match &item.state {
                State::Ready(result) => Some(result.clone()),
                State::Loading => {
                    let view = window.current_view();
                    if !item.waiting.contains(&view) {
                        item.waiting.push(view);
                    }
                    None
                }
            };
        }
        let raw = self.take_raw(key);
        let task = fetch(resource.clone(), raw, cx);
        self.items.insert(
            key,
            Item { state: State::Loading, seen: stamp, used: Instant::now(), bytes: 0, waiting: smallvec![window.current_view()] },
        );
        let store = store()?;
        cx.spawn(async move |cx| {
            let (result, raw) = task.await;
            store.update(cx, |s, cx| s.finish(key, result, raw, cx)).ok();
        })
        .detach();
        None
    }
}

fn decoded_size(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .map(|i| {
            let s = image.size(i);
            s.width.0.max(0) as usize * s.height.0.max(0) as usize * 4
        })
        .sum()
}

fn fetch(resource: Resource, raw: Option<Arc<[u8]>>, cx: &mut App) -> Task<(Loaded, Option<Arc<[u8]>>)> {
    let Resource::Uri(uri) = resource.clone() else {
        let load = <ImgResourceLoader as Asset>::load(resource, cx);
        return cx.background_executor().spawn(async move { (load.await, None) });
    };
    let client = cx.http_client();
    cx.background_executor().spawn(async move {
        let bytes: Arc<[u8]> = match raw {
            Some(b) => b,
            None => match download(client, &uri).await {
                Ok(b) => b.into(),
                Err(e) => return (Err(e), None),
            },
        };
        let image = decode(&bytes).map(Arc::new).map_err(|e| ImageCacheError::Other(Arc::new(e)));
        let keep = image.is_ok() && !crate::http::cacheable(&uri);
        (image, keep.then_some(bytes))
    })
}

async fn download(client: Arc<dyn gpui::http_client::HttpClient>, uri: &SharedUri) -> Result<Vec<u8>, ImageCacheError> {
    let mut response = client.get(uri.as_ref(), ().into(), true).await.map_err(|e| ImageCacheError::Other(Arc::new(e)))?;
    let mut body = Vec::new();
    response.body_mut().read_to_end(&mut body).await.map_err(|e| ImageCacheError::Io(Arc::new(e)))?;
    if !response.status().is_success() {
        return Err(ImageCacheError::BadStatus { uri: uri.clone(), status: response.status(), body: String::new() });
    }
    Ok(body)
}

fn decode(bytes: &[u8]) -> anyhow::Result<RenderImage> {
    fn bgra(mut frame: Frame) -> Frame {
        for pixel in frame.buffer_mut().chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        frame
    }
    let format = image::guess_format(bytes)?;
    let frames: SmallVec<[Frame; 1]> = match format {
        ImageFormat::Gif => {
            let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes))?;
            decoder.into_frames().map(|f| f.map(bgra)).collect::<Result<_, _>>()?
        }
        ImageFormat::WebP => {
            let mut decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))?;
            if decoder.has_animation() {
                let _ = decoder.set_background_color(image::Rgba([0, 0, 0, 0]));
                decoder.into_frames().map(|f| f.map(bgra)).collect::<Result<_, _>>()?
            } else {
                smallvec![bgra(Frame::new(image::DynamicImage::from_decoder(decoder)?.into_rgba8()))]
            }
        }
        _ => smallvec![bgra(Frame::new(image::load_from_memory_with_format(bytes, format)?.into_rgba8()))],
    };
    Ok(RenderImage::new(frames))
}
