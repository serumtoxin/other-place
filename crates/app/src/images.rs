use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::AsyncReadExt;
use gpui::{
    App, AppContext, AsyncApp, Asset, Context, Entity, EntityId, Hsla, ImageCache, ImageCacheError, ImgResourceLoader,
    IntoElement, RenderImage, Resource, SharedString, SharedUri, Styled, Task, WeakEntity, Window, canvas,
};
use image::{AnimationDecoder, Frame, ImageFormat};
use smallvec::{SmallVec, smallvec};

const DECODED_BUDGET: usize = 24 << 20;
const RAW_BUDGET: usize = 12 << 20;
const IDLE: Duration = Duration::from_secs(90);
const CHECK_EVERY: Duration = Duration::from_secs(20);
const LIVE_PREVIEW_TTL: Duration = Duration::from_secs(120);
const MIN_MANUAL_REFRESH_GAP: Duration = Duration::from_secs(2);
const MAX_LIVE_REFRESHES: usize = 6;

fn is_live_preview(url: &str) -> bool {
    url.contains("/previews-ttv/live_user_")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PictureColors {
    pub top: Option<Hsla>,
    pub right: Option<Hsla>,
    pub bottom: Option<Hsla>,
    pub left: Option<Hsla>,
    pub top_left: Option<Hsla>,
    pub top_right: Option<Hsla>,
    pub bottom_right: Option<Hsla>,
    pub bottom_left: Option<Hsla>,
}

type Loaded = Result<Arc<RenderImage>, ImageCacheError>;

struct Fetched {
    result: Loaded,
    colors: Option<PictureColors>,
    raw: Option<Arc<[u8]>>,
}

enum State {
    Loading,
    Ready(Loaded),
}

struct Item {
    state: State,
    seen: u64,
    used: Instant,
    fetched: Instant,
    epoch: u64,
    live_preview: bool,
    refreshing: bool,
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
    live_epoch: u64,
    background: bool,
    in_flight_refreshes: usize,
    refresh_queue: VecDeque<(u64, Resource)>,
}

thread_local! {
    static STORE: RefCell<Option<Entity<ImageStore>>> = const { RefCell::new(None) };
    static COLORS: RefCell<HashMap<u64, PictureColors>> = RefCell::new(HashMap::new());
}

fn store() -> Option<Entity<ImageStore>> {
    STORE.with_borrow(|s| s.clone())
}

fn resource_key(resource: &Resource) -> u64 {
    let mut h = DefaultHasher::new();
    resource.hash(&mut h);
    h.finish()
}

pub fn picture_colors(url: &str) -> Option<PictureColors> {
    if url.is_empty() {
        return None;
    }
    let key = resource_key(&Resource::Uri(url.into()));
    COLORS.with_borrow(|colors| colors.get(&key).copied())
}

fn set_colors(key: u64, colors: Option<PictureColors>) {
    COLORS.with_borrow_mut(|map| match colors {
        Some(colors) => {
            map.insert(key, colors);
        }
        None => {
            map.remove(&key);
        }
    });
}

fn picture_colors_for(image: &RenderImage) -> Option<PictureColors> {
    let size = image.size(0);
    let (w, h) = (size.width.0.max(0) as usize, size.height.0.max(0) as usize);
    picture_colors_from_bgra(image.as_bytes(0)?, w, h)
}

fn rgb_hue(r: f32, g: f32, b: f32, max: f32, d: f32) -> f32 {
    if d <= 0.0 {
        return 0.0;
    }
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0).rem_euclid(1.0)
}

fn glow_color(r: f32, g: f32, b: f32, shift: f32) -> Hsla {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let l = (max + min) * 0.5;
    let s = if d <= 0.0 {
        0.0
    } else {
        let denom = 1.0 - (2.0 * l - 1.0).abs();
        if denom <= 1e-4 { 0.0 } else { d / denom }
    };
    let h = (rgb_hue(r, g, b, max, d) + shift).rem_euclid(1.0);
    let s = (s * 1.1 + 0.12).clamp(0.5, 0.86);
    let l = (l * 0.5 + 0.28 + shift.abs() * 0.2).clamp(0.48, 0.64);
    Hsla { h, s, l, a: 1.0 }
}

fn region_index(cell_x: usize, cell_y: usize) -> Option<usize> {
    match (cell_x, cell_y) {
        (1, 0) => Some(0),
        (2, 0) => Some(1),
        (2, 1) => Some(2),
        (2, 2) => Some(3),
        (1, 2) => Some(4),
        (0, 2) => Some(5),
        (0, 1) => Some(6),
        (0, 0) => Some(7),
        _ => None,
    }
}

const REGIONS: usize = 8;
const BINS: usize = 24;

fn picture_colors_from_bgra(bytes: &[u8], width: usize, height: usize) -> Option<PictureColors> {
    if width == 0 || height == 0 || bytes.len() < width.saturating_mul(height).saturating_mul(4) {
        return None;
    }
    let step = ((width as f32 * height as f32 / 8192.0).sqrt().ceil() as usize).max(1);
    let mut weights = [[0f32; BINS]; REGIONS];
    let mut sums = [[[0f32; 3]; BINS]; REGIONS];
    let mut counts = [0usize; REGIONS];
    let mut y = step / 2;
    while y < height {
        let mut x = step / 2;
        while x < width {
            let i = (y * width + x) * 4;
            let (b, g, r, a) = (
                bytes[i] as f32 / 255.0,
                bytes[i + 1] as f32 / 255.0,
                bytes[i + 2] as f32 / 255.0,
                bytes[i + 3] as f32 / 255.0,
            );
            if a >= 0.5 {
                let cell_x = (x * 3 / width).min(2);
                let cell_y = (y * 3 / height).min(2);
                if let Some(region) = region_index(cell_x, cell_y) {
                    counts[region] += 1;
                    let max = r.max(g).max(b);
                    let min = r.min(g).min(b);
                    let d = max - min;
                    if max >= 0.12 && d >= 0.03 {
                        let s = d / max;
                        let hue = rgb_hue(r, g, b, max, d);
                        let bin = ((hue * BINS as f32).floor() as usize).min(BINS - 1);
                        let w = s * s * (0.25 + 0.75 * max);
                        weights[region][bin] += w;
                        sums[region][bin][0] += r * w;
                        sums[region][bin][1] += g * w;
                        sums[region][bin][2] += b * w;
                    }
                }
            }
            x += step;
        }
        y += step;
    }
    let region_color = |region: usize| -> Option<Hsla> {
        if counts[region] == 0 {
            return None;
        }
        let total: f32 = weights[region].iter().sum();
        if total < counts[region] as f32 * 0.01 {
            return None;
        }
        let mut best = 0;
        for i in 1..BINS {
            if weights[region][i] > weights[region][best] {
                best = i;
            }
        }
        let w = weights[region][best];
        if w <= 0.0 {
            return None;
        }
        Some(glow_color(sums[region][best][0] / w, sums[region][best][1] / w, sums[region][best][2] / w, 0.0))
    };
    let colors = PictureColors {
        top: region_color(0),
        top_right: region_color(1),
        right: region_color(2),
        bottom_right: region_color(3),
        bottom: region_color(4),
        bottom_left: region_color(5),
        left: region_color(6),
        top_left: region_color(7),
    };
    let any = colors.top.is_some()
        || colors.right.is_some()
        || colors.bottom.is_some()
        || colors.left.is_some()
        || colors.top_left.is_some()
        || colors.top_right.is_some()
        || colors.bottom_right.is_some()
        || colors.bottom_left.is_some();
    any.then_some(colors)
}

pub fn init(cx: &mut App) {
    COLORS.with_borrow_mut(|colors| colors.clear());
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
        live_epoch: 0,
        background: false,
        in_flight_refreshes: 0,
        refresh_queue: VecDeque::new(),
    });
    STORE.with_borrow_mut(|s| *s = Some(store.clone()));
    let weak = store.downgrade();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(CHECK_EVERY).await;
            let Ok((idle, stale_live)) = weak.update(cx, |s, _| (s.has_idle(), s.has_stale_live_preview())) else { break };
            if idle {
                ImageStore::sweep(weak.clone(), cx).await;
            } else if stale_live {
                weak.update(cx, |_, cx| cx.refresh_windows()).ok();
            }
        }
    })
    .detach();
}

pub fn refresh_live_previews(cx: &mut App) {
    if let Some(store) = store() {
        store.update(cx, |s, cx| {
            s.live_epoch = s.live_epoch.wrapping_add(1);
            cx.refresh_windows();
        });
    }
}

pub fn set_background(background: bool, cx: &mut App) {
    if let Some(store) = store() {
        store.update(cx, |s, cx| {
            let was = s.background;
            s.background = background;
            if was && !background && s.has_stale_live_preview() {
                cx.refresh_windows();
            }
        });
    }
}

pub fn stop() {
    STORE.with_borrow_mut(|s| s.take());
    COLORS.with_borrow_mut(|colors| colors.clear());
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

    fn has_stale_live_preview(&self) -> bool {
        !self.background
            && self.items.values().any(|it| {
                it.live_preview
                    && !it.refreshing
                    && matches!(it.state, State::Ready(_))
                    && it.used.elapsed() < IDLE
                    && (it.epoch != self.live_epoch || it.fetched.elapsed() >= LIVE_PREVIEW_TTL)
            })
    }

    fn pump_refreshes(&mut self, cx: &mut App) {
        let Some(store) = store() else { return };
        while self.in_flight_refreshes < MAX_LIVE_REFRESHES {
            let Some((key, resource)) = self.refresh_queue.pop_front() else { break };
            let Some(item) = self.items.get(&key) else { continue };
            if !item.refreshing {
                continue;
            }
            let epoch = self.live_epoch;
            self.in_flight_refreshes += 1;
            let task = fetch(resource, None, cx);
            let store = store.clone();
            cx.spawn(async move |cx| {
                let fetched = task.await;
                store.update(cx, |s, cx| s.finish_refresh(key, epoch, fetched, cx));
            })
            .detach();
        }
    }

    fn finish_refresh(&mut self, key: u64, epoch: u64, fetched: Fetched, cx: &mut Context<Self>) {
        self.in_flight_refreshes = self.in_flight_refreshes.saturating_sub(1);
        if let Some(item) = self.items.get_mut(&key) {
            item.refreshing = false;
            item.fetched = Instant::now();
            item.epoch = epoch;
            match fetched.result {
                Ok(new_image) => {
                    let bytes = decoded_size(&new_image);
                    let old = std::mem::replace(&mut item.state, State::Ready(Ok(new_image)));
                    self.decoded = self.decoded.saturating_sub(item.bytes) + bytes;
                    item.bytes = bytes;
                    set_colors(key, fetched.colors);
                    if let State::Ready(Ok(old_image)) = old {
                        cx.drop_image(old_image, None);
                    }
                    let app: &mut App = cx;
                    for view in std::mem::take(&mut item.waiting) {
                        app.notify(view);
                    }
                }
                Err(err) => {
                    if matches!(item.state, State::Ready(Err(_))) {
                        item.state = State::Ready(Err(err));
                    }
                    item.waiting.clear();
                }
            }
        }
        self.pump_refreshes(cx);
        if self.decoded > self.limit && !self.sweeping {
            cx.spawn(async move |this, cx| Self::sweep(this, cx).await).detach();
        }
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
            set_colors(key, None);
            if let State::Ready(Ok(image)) = item.state {
                cx.drop_image(image, None);
            }
        }
        self.limit = if self.decoded > DECODED_BUDGET { self.decoded + DECODED_BUDGET / 4 } else { DECODED_BUDGET };
    }

    fn finish(&mut self, key: u64, fetched: Fetched, cx: &mut Context<Self>) {
        let Some(item) = self.items.get_mut(&key) else { return };
        let Fetched { result, colors, raw } = fetched;
        let bytes = result.as_ref().map_or(0, |img| decoded_size(img));
        item.bytes = bytes;
        item.fetched = Instant::now();
        item.epoch = self.live_epoch;
        item.state = State::Ready(result);
        self.decoded += bytes;
        set_colors(key, colors);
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
        let key = resource_key(resource);
        let stamp = self.stamp;
        let live_epoch = self.live_epoch;
        let background = self.background;
        if let Some(item) = self.items.get_mut(&key) {
            item.seen = stamp;
            item.used = Instant::now();
            match &item.state {
                State::Ready(result) => {
                    let result = result.clone();
                    let due = item.live_preview
                        && !item.refreshing
                        && !background
                        && (item.fetched.elapsed() >= LIVE_PREVIEW_TTL
                            || (item.epoch != live_epoch && item.fetched.elapsed() >= MIN_MANUAL_REFRESH_GAP));
                    if due {
                        item.refreshing = true;
                        let view = window.current_view();
                        if !item.waiting.contains(&view) {
                            item.waiting.push(view);
                        }
                        self.refresh_queue.push_back((key, resource.clone()));
                        self.pump_refreshes(cx);
                    }
                    return Some(result);
                }
                State::Loading => {
                    let view = window.current_view();
                    if !item.waiting.contains(&view) {
                        item.waiting.push(view);
                    }
                    return None;
                }
            }
        }
        let live_preview = matches!(resource, Resource::Uri(uri) if is_live_preview(uri.as_ref()));
        let raw = if live_preview { None } else { self.take_raw(key) };
        let task = fetch(resource.clone(), raw, cx);
        let now = Instant::now();
        self.items.insert(
            key,
            Item {
                state: State::Loading,
                seen: stamp,
                used: now,
                fetched: now,
                epoch: live_epoch,
                live_preview,
                refreshing: false,
                bytes: 0,
                waiting: smallvec![window.current_view()],
            },
        );
        let store = store()?;
        cx.spawn(async move |cx| {
            let fetched = task.await;
            store.update(cx, |s, cx| s.finish(key, fetched, cx));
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

fn fetch(resource: Resource, raw: Option<Arc<[u8]>>, cx: &mut App) -> Task<Fetched> {
    let Resource::Uri(uri) = resource.clone() else {
        let load = <ImgResourceLoader as Asset>::load(resource, cx);
        return cx.background_executor().spawn(async move {
            let result = load.await;
            let colors = result.as_ref().ok().and_then(|image| picture_colors_for(image));
            Fetched { result, colors, raw: None }
        });
    };
    let client = cx.http_client();
    cx.background_executor().spawn(async move {
        let bytes: Arc<[u8]> = match raw {
            Some(b) => b,
            None => match download(client, &uri).await {
                Ok(b) => b.into(),
                Err(e) => return Fetched { result: Err(e), colors: None, raw: None },
            },
        };
        let result = decode(&bytes).map(Arc::new).map_err(|e| ImageCacheError::Other(Arc::new(e)));
        let colors = result.as_ref().ok().and_then(|image| picture_colors_for(image));
        let keep = result.is_ok() && !crate::http::cacheable(&uri) && !is_live_preview(&uri);
        Fetched { result, colors, raw: keep.then_some(bytes) }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn bgra(width: usize, height: usize, px: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
        let mut out = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                out.extend_from_slice(&px(x, y));
            }
        }
        out
    }

    #[test]
    fn picture_colors_keep_the_hues_of_each_region() {
        let bytes = bgra(60, 54, |x, _| {
            if x < 30 { [230, 20, 0, 255] } else { [0, 30, 230, 255] }
        });
        let colors = picture_colors_from_bgra(&bytes, 60, 54).expect("colourful picture");
        let near = |h: f32, want: f32| (h - want).abs().min(1.0 - (h - want).abs()) < 0.08;
        let blue = 0.63;
        for (name, color, want) in [
            ("left", colors.left, blue),
            ("top_left", colors.top_left, blue),
            ("bottom_left", colors.bottom_left, blue),
            ("right", colors.right, 0.0),
            ("top_right", colors.top_right, 0.0),
            ("bottom_right", colors.bottom_right, 0.0),
        ] {
            let c = color.unwrap_or_else(|| panic!("{name} region should have a colour"));
            assert!(near(c.h, want), "{name} hue {} should be near {want}", c.h);
            assert!(c.s >= 0.45 && (0.45..=0.66).contains(&c.l));
        }
    }

    #[test]
    fn grey_regions_stay_unset_when_another_part_is_colourful() {
        let bytes = bgra(60, 54, |x, _| {
            if x < 30 { [128, 128, 128, 255] } else { [0, 30, 230, 255] }
        });
        let colors = picture_colors_from_bgra(&bytes, 60, 54).expect("colourful picture");
        assert!(colors.left.is_none());
        assert!(colors.top_left.is_none());
        assert!(colors.bottom_left.is_none());
        assert!(colors.right.is_some());
    }

    #[test]
    fn picture_colors_fall_back_to_none_for_greyscale_or_blank_pictures() {
        let grey = bgra(24, 24, |x, y| {
            let v = ((x + y) * 5).min(255) as u8;
            [v, v, v, 255]
        });
        assert!(picture_colors_from_bgra(&grey, 24, 24).is_none());
        let black = bgra(16, 16, |_, _| [0, 0, 0, 255]);
        assert!(picture_colors_from_bgra(&black, 16, 16).is_none());
        let clear = bgra(16, 16, |_, _| [200, 20, 20, 0]);
        assert!(picture_colors_from_bgra(&clear, 16, 16).is_none());
        assert!(picture_colors_from_bgra(&grey, 0, 24).is_none());
    }

    #[test]
    fn picture_colors_ignore_one_stray_coloured_pixel_in_a_grey_picture() {
        let mut bytes = bgra(64, 64, |_, _| [120, 120, 120, 255]);
        bytes[0] = 0;
        bytes[1] = 0;
        bytes[2] = 255;
        assert!(picture_colors_from_bgra(&bytes, 64, 64).is_none());
    }

    #[test]
    fn picture_colors_are_looked_up_by_the_same_key_the_store_loads() {
        let url = "https://static-cdn.jtvnw.net/previews-ttv/live_user_test-440x248.jpg";
        let key = resource_key(&Resource::Uri(url.into()));
        let both = Some(Hsla { h: 0.2, s: 0.6, l: 0.5, a: 1.0 });
        let colors = PictureColors {
            top: both,
            right: both,
            bottom: both,
            left: both,
            top_left: both,
            top_right: both,
            bottom_right: both,
            bottom_left: both,
        };
        set_colors(key, Some(colors));
        assert_eq!(picture_colors(url), Some(colors));
        set_colors(key, None);
        assert_eq!(picture_colors(url), None);
        assert_eq!(picture_colors(""), None);
    }

    #[test]
    fn recognizes_twitch_live_stream_previews_only() {
        assert!(is_live_preview("https://static-cdn.jtvnw.net/previews-ttv/live_user_shroud-440x248.jpg"));
        assert!(is_live_preview("https://static-cdn.jtvnw.net/previews-ttv/live_user_shroud-1280x720.jpg"));
        assert!(!is_live_preview("https://static-cdn.jtvnw.net/jtv_user_pictures/abc-profile_image-70x70.png"));
        assert!(!is_live_preview("https://static-cdn.jtvnw.net/ttv-boxart/509658-285x380.jpg"));
        assert!(!is_live_preview("https://static-cdn.jtvnw.net/cf_vods/d2nvs31859zcd8/foo/thumb/thumb0-440x248.jpg"));
    }
}
