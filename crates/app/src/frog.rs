//! The frog in the top bar opens streams: its tongue pulls the clicked picture
//! into the stream's tab, the picture unrolls out of the tab into the player,
//! and the tongue holds on until the video arrives. Leaving a stream rolls it
//! back into the tab and carries it to the "watching" link.
//!
//! The pages only report where things are ([source], [mark], [set_video], the
//! tab strip); everything drawn on top of them is painted here.

use std::cell::{Cell, RefCell};
use std::f32::consts::PI;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, ContentMask, Corners, Element, ElementId, GlobalElementId, Hsla, InspectorElementId,
    InteractiveElement, IntoElement, LayoutId, ParentElement, PathBuilder, Pixels, RenderImage, SharedString, SharedUri,
    Styled, Window, canvas, div, linear_color_stop, linear_gradient, point, px, size,
};

use crate::pages::cards;
use crate::player_view::WatchInfo;
use crate::theme;
use crate::userdata::HistoryKind;

/// A video frame: its width over its height, and a painter that stretches it over the given bounds.
pub type Frame = (f32, Rc<dyn Fn(Bounds<Pixels>, &mut Window)>);

const ROWS: usize = 196;
const LAND: f32 = 165.;
const OUT: f32 = 176.;
const ROLL: f32 = 205.;
const BACK: f32 = 384.;
const LET_GO: f32 = 250.;
const LONGEST_WAIT: f32 = 12_000.;
const LONGEST_STEP: f32 = 34.;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    fn of(b: Bounds<Pixels>) -> Self {
        Self::new(b.origin.x.into(), b.origin.y.into(), b.size.width.into(), b.size.height.into())
    }

    fn bounds(self) -> Bounds<Pixels> {
        Bounds::new(point(px(self.x), px(self.y)), size(px(self.w), px(self.h)))
    }

    fn right(self) -> f32 {
        self.x + self.w
    }

    fn bottom(self) -> f32 {
        self.y + self.h
    }
}

/// Where the picture sits inside the element that opens a stream.
#[derive(Clone)]
pub enum Lift {
    /// Across the top of a card.
    Card,
    /// In a row, this far from its left edge and this wide.
    Row { left: f32, width: f32 },
    /// The round face at the start of a row, or alone in a folded one.
    Face { left: f32, size: f32, avatar: String },
}

struct Source {
    info: WatchInfo,
    rect: Rect,
    face: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mark {
    Logo,
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Picture,
    Face,
    Chip,
    Sheet,
    Touch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Open,
    Hold,
    Back,
}

#[derive(Clone, Default)]
struct Strip {
    keys: Vec<String>,
    rects: Vec<Option<Rect>>,
    shown: usize,
}

#[derive(Clone, Copy, Default)]
struct Face {
    open: f32,
    squash: f32,
    dx: f32,
    lid: f32,
}

#[derive(Clone)]
enum Pic {
    Image(Arc<RenderImage>),
    Frame(Frame),
    Black,
}

struct Act {
    key: String,
    kind: Kind,
    c: Rect,
    url: String,
    face_url: String,
    img: Pic,
    face: Option<Arc<RenderImage>>,
    seed: f32,
    phase: Phase,
    t: f32,
    dir: f32,
    rate: f32,
    age: f32,
    held: f32,
    live: f32,
    shown: bool,
    failed: bool,
    in_watch: bool,
    cut: bool,
    was_holding: bool,
    drop_at: Option<f32>,
    prev: Option<Frame>,
    roll: Option<Frame>,
    from: Strip,
    old: Option<Rect>,
    page: Rect,
    video: Rect,
    tab: Rect,
    gu: f32,
    gv: f32,
    hit: (f32, f32),
    far: f32,
    ts: f32,
    tp: f32,
    side: f32,
    sag: f32,
    open: f32,
}

#[derive(Default)]
struct Stage {
    logo: Option<Rect>,
    link: Option<Rect>,
    page: Option<Rect>,
    video: Option<Rect>,
    strip: Strip,
    source: Option<Source>,
    cur: Option<Act>,
    ghost: Option<Act>,
    last: Option<Instant>,
    mark: Option<Arc<RenderImage>>,
    lingering: bool,
}

thread_local! {
    static STAGE: RefCell<Stage> = RefCell::new(Stage::default());
}

fn with<R>(f: impl FnOnce(&mut Stage) -> R) -> R {
    STAGE.with_borrow_mut(f)
}

fn cl(v: f32) -> f32 {
    v.clamp(0., 1.)
}
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn seg(t: f32, a: f32, b: f32) -> f32 {
    cl((t - a) / (b - a))
}
fn smooth(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}
fn ease(t: f32, a: f32, b: f32) -> f32 {
    smooth(seg(t, a, b))
}
fn out_cubic(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}
fn in_out(t: f32) -> f32 {
    if t < 0.5 { 4. * t * t * t } else { 1. - (-2. * t + 2.).powi(3) / 2. }
}
fn spring(ms: f32, w: f32, z: f32) -> f32 {
    if ms <= 0. {
        return 0.;
    }
    let t = ms / 1000.;
    let d = w * (1. - z * z).sqrt();
    1. - (-z * w * t).exp() * ((d * t).cos() + z * w / d * (d * t).sin())
}
fn bell(t: f32, a: f32, b: f32) -> f32 {
    (PI * seg(t, a, b)).sin()
}
fn gauss(x: f32, s: f32) -> f32 {
    (-x * x / (s * s)).exp()
}
fn settle(t: f32, a: f32) -> f32 {
    if t <= 0. { 0. } else { a * (-t / 52.).exp() * (t / 30.).cos() }
}
fn ring(t: f32, w: f32, d: f32) -> f32 {
    if t <= 0. { 0. } else { (t * w).sin() * (-t * d).exp() }
}

pub fn key_of(info: &WatchInfo) -> String {
    match info.kind {
        HistoryKind::Stream => format!("live:{}", info.channel_login.to_lowercase()),
        HistoryKind::Vod => format!("vod:{}", info.id.to_lowercase()),
        HistoryKind::Clip => format!("clip:{}", info.id.to_lowercase()),
    }
}

fn lift_at(lift: &Lift, b: Rect) -> Option<(Rect, Option<String>)> {
    match lift {
        Lift::Card if b.h > b.w * 0.5 => Some((Rect::new(b.x, b.y, b.w, b.w * 9. / 16.), None)),
        Lift::Card => None,
        Lift::Row { left, width } => {
            let h = width * 9. / 16.;
            Some((Rect::new(b.x + left, b.y + (b.h - h) / 2., *width, h), None))
        }
        Lift::Face { left, size, avatar } => {
            let x = if b.w < size * 2. { b.x + (b.w - size) / 2. } else { b.x + left };
            Some((Rect::new(x, b.y + (b.h - size) / 2., *size, *size), Some(avatar.clone())))
        }
    }
}

/// Remembers where the picture of a stream was when its card or row was pressed.
/// This runs from an input handler, so it only records the place: pictures are
/// loaded later, while the scene is prepared for painting.
pub fn source<E: InteractiveElement + ParentElement>(el: E, info: &WatchInfo, lift: Lift) -> E {
    let at = Rc::new(Cell::new(Rect::default()));
    let seen = at.clone();
    let info = info.clone();
    let press = Rc::new(move || {
        let Some((rect, face)) = lift_at(&lift, at.get()) else { return };
        with(|s| s.source = Some(Source { info: info.clone(), rect, face }));
    });
    let key_press = press.clone();
    el.child(canvas(move |b, _, _| seen.set(Rect::of(b)), |_, _, _, _| {}).absolute().inset_0())
        .capture_any_mouse_down(move |_, _, _| press())
        .capture_key_down(move |ev, _, _| {
            if matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                key_press();
            }
        })
}

/// Reports where the logo and the "watching" link are.
pub fn mark(mark: Mark) -> impl IntoElement {
    canvas(
        move |b, _, _| {
            with(|s| match mark {
                Mark::Logo => s.logo = Some(Rect::of(b)),
                Mark::Link => s.link = Some(Rect::of(b)),
            })
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

pub fn forget_link() {
    with(|s| s.link = None);
}

pub fn set_page(b: Bounds<Pixels>) {
    with(|s| s.page = Some(Rect::of(b)));
}

pub fn set_video(b: Bounds<Pixels>, console: bool) {
    let mut r = Rect::of(b);
    if console {
        r.h -= if cards::page_at_least(theme::breakpoint::MEDIUM) { 56. } else { 92. };
    }
    with(|s| s.video = Some(r));
}

pub fn active() -> bool {
    with(|s| s.cur.is_some() || s.lingering)
}

pub fn cancel() {
    with(|s| {
        s.lingering |= s.cur.is_some();
        s.cur = None;
        s.ghost = None;
    });
}

/// The logo is drawn by the overlay while the frog is busy.
pub fn logo_hidden() -> bool {
    with(|s| s.cur.is_some() && s.mark.is_some())
}

pub fn link_dip() -> f32 {
    with(|s| s.cur.as_ref().filter(|a| a.phase == Phase::Back).map_or(0., |a| bell(a.t, ROLL + 96., ROLL + 172.)))
}

/// How the tab strip is drawn while the frog is busy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripLook {
    pub opacity: f32,
    pub rest: f32,
    pub squash: f32,
    pub label: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabLook {
    pub dx: f32,
    pub width: f32,
    pub opacity: f32,
}

/// Tells the frog which tabs the strip shows; returns how to draw them, or
/// nothing when the strip is at rest.
pub fn strip(keys: Vec<String>, shown: usize) -> Option<(StripLook, Vec<TabLook>)> {
    with(|s| {
        if s.strip.keys != keys {
            s.strip.rects = vec![None; keys.len()];
            s.strip.keys = keys;
        }
        s.strip.shown = shown;
        let act = s.cur.as_ref()?;
        let p = act.slide();
        let tabs = (0..s.strip.keys.len())
            .map(|i| {
                let mut look = slide_tab(&act.from, &s.strip, i, p);
                if act.phase == Phase::Back && i == shown && act.t >= ROLL {
                    look.opacity = 0.;
                }
                look
            })
            .collect();
        Some((act.strip_look(s.strip.keys.len()), tabs))
    })
}

pub fn set_tab(pos: usize, b: Bounds<Pixels>, dx: f32) {
    with(|s| {
        if let Some(r) = s.strip.rects.get_mut(pos) {
            let mut b = Rect::of(b);
            b.x -= dx;
            *r = Some(b);
        }
    });
}

fn slide_tab(from: &Strip, to: &Strip, i: usize, p: f32) -> TabLook {
    let still = TabLook { dx: 0., width: 1., opacity: 1. };
    if p >= 1. || (from.keys.is_empty() && i != to.shown) {
        return still;
    }
    let replaced = i == to.shown && from.keys.len() == to.keys.len();
    let was = from.keys.iter().position(|k| *k == to.keys[i]).or(replaced.then_some(i));
    match (was, to.rects.get(i).copied().flatten()) {
        (None, _) => TabLook { dx: 0., width: mix(0.35, 1., p), opacity: p },
        (Some(was), Some(b)) => match from.rects.get(was).copied().flatten() {
            Some(a) if b.w > 0. => TabLook { dx: (a.x - b.x) * (1. - p), width: mix(a.w, b.w, p) / b.w, opacity: 1. },
            _ => still,
        },
        _ => still,
    }
}

pub struct Opening {
    pub info: Option<WatchInfo>,
    pub key: String,
    pub thumbnail: String,
    pub from_watch: bool,
    pub prev: Option<Frame>,
}

/// Starts opening a stream. The page and the tab strip must still be where
/// they were when it was clicked.
pub fn open(o: Opening) -> bool {
    with(|s| {
        let source = s.source.take().filter(|f| o.info.as_ref().is_some_and(|i| key_of(i) == key_of(&f.info)));
        let (Some(logo), Some(page)) = (s.logo, s.page) else { return false };
        s.lingering = true;
        if let Some(a) = s.cur.as_mut()
            && a.phase == Phase::Back
            && a.key == o.key
            && !a.cut
            && o.info.is_some()
        {
            a.dir = -1.;
            a.rate = 1.3;
            a.shown = false;
            a.live = -1.;
            return true;
        }
        let kind = match &source {
            Some(f) if f.face.is_some() => Kind::Face,
            Some(_) => Kind::Picture,
            None if o.info.is_none() => Kind::Chip,
            None => Kind::Sheet,
        };
        let m = mouth(logo);
        let c = match (&source, kind, s.link) {
            (Some(f), Kind::Face, _) => {
                let r = f.rect;
                Rect::new(r.x, r.y + r.h * 0.22, r.w, r.w * 9. / 16.)
            }
            (Some(f), ..) => f.rect,
            (None, Kind::Chip, Some(r)) => Rect::new(r.x + r.w / 2. - 20., r.y + r.h / 2. - 11., 40., 22.),
            _ => Rect::new(m.0 - 4., m.1, 8., 4.),
        };
        let thumbnail = source.as_ref().map(|f| f.info.thumbnail.clone()).filter(|t| !t.is_empty()).unwrap_or(o.thumbnail);
        let mut act = Act::new(kind, o.key, if kind == Kind::Sheet { String::new() } else { thumbnail }, c, logo);
        act.face_url = source.and_then(|f| f.face).unwrap_or_default();
        act.in_watch = o.from_watch;
        act.prev = o.prev;
        act.old = (!o.from_watch).then_some(page);
        act.start(s, page);
        true
    })
}

/// A click on a tab: a quick touch, without unrolling.
pub fn touch(key: String, thumbnail: String) {
    with(|s| {
        let (Some(logo), Some(page)) = (s.logo, s.page) else { return };
        let mut act = Act::new(Kind::Touch, key, thumbnail, Rect::default(), logo);
        act.in_watch = true;
        act.start(s, page);
    });
}

/// Leaves the stream; call before the player stops, so its last frame can roll up.
pub fn back(key: String, thumbnail: String, frame: Option<Frame>) {
    with(|s| {
        let (Some(logo), Some(page), Some(video)) = (s.logo, s.page, s.video) else { return };
        s.lingering = true;
        if let Some(a) = s.cur.as_mut() {
            a.leave(frame);
            return;
        }
        let mut act = Act::new(Kind::Touch, key, thumbnail, Rect::default(), logo);
        act.shown = true;
        act.live = f32::MAX;
        act.phase = Phase::Hold;
        act.page = page;
        act.video = video;
        act.from = s.strip.clone();
        if let Some(t) = s.strip.rects.get(s.strip.shown).copied().flatten() {
            act.tab = t;
        }
        act.leave(frame);
        s.last = None;
        s.cur = Some(act);
    });
}

pub struct Now {
    pub watching: bool,
    /// The stream the player shows.
    pub key: Option<String>,
    /// Set once the video has arrived; true when it failed or is offline.
    pub arrival: Option<bool>,
    pub blocked: bool,
}

/// What the window has to draw this frame, besides the page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frames {
    pub active: bool,
    /// The page that was clicked is still in sight, at this place.
    pub cover: Option<Rect>,
    /// The tab strip of the page that was left, at this place.
    pub strip: Option<Rect>,
}

pub fn tick(now: Now, window: &mut Window, cx: &mut App) -> Frames {
    let at = Instant::now();
    let (urls, busy) = with(|s| {
        s.lingering = s.cur.is_some();
        let dt = s.last.map_or(0., |l| at.saturating_duration_since(l).as_secs_f32() * 1000.).min(LONGEST_STEP);
        s.last = Some(at);
        if let Some(g) = s.ghost.as_mut() {
            g.t += dt;
            if g.t >= BACK {
                s.ghost = None;
            }
        }
        let keep = s.cur.as_mut().is_some_and(|a| a.belongs(&now) && a.advance(dt, now.arrival));
        if !keep {
            s.cur = None;
            s.ghost = None;
            return (Vec::new(), false);
        }
        let urls = [s.cur.as_ref(), s.ghost.as_ref()].map(|a| a.map(|a| (a.url.clone(), a.face_url.clone())).unwrap_or_default());
        (urls.to_vec(), true)
    });
    if !busy {
        return Frames::default();
    }
    let found: Vec<_> = urls.iter().map(|(u, f)| (image(u, window, cx), image(f, window, cx))).collect();
    let logo = crate::app_icon::image().use_render_image(window, cx);
    window.request_animation_frame();
    with(|s| {
        s.mark = logo;
        for (act, (img, face)) in [s.cur.as_mut(), s.ghost.as_mut()].into_iter().zip(found) {
            if let Some(a) = act {
                a.img = img.map_or(Pic::Black, Pic::Image);
                a.face = face;
            }
        }
        let Some(a) = s.cur.as_ref() else { return Frames::default() };
        let u = a.t - a.tp - OUT;
        Frames {
            active: true,
            cover: a.old.filter(|_| now.watching && a.phase == Phase::Open && u < 150.),
            strip: (!now.watching && a.strip_look(s.strip.keys.len()).opacity > 0.).then_some(a.page),
        }
    })
}

fn image(url: &str, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    if url.is_empty() {
        return None;
    }
    crate::images::load(&SharedUri::from(SharedString::from(url.to_string())), window, cx)?.ok()
}

fn mouth(logo: Rect) -> (f32, f32) {
    (logo.x + logo.w * 0.588, logo.y + logo.h * 0.468)
}

impl Act {
    fn new(kind: Kind, key: String, url: String, c: Rect, logo: Rect) -> Self {
        let hash = key.bytes().fold(0i32, |h, b| h.wrapping_mul(31).wrapping_add(b as i32));
        let seed = (hash % 628).abs() as f32 / 100.;
        let centred = matches!(kind, Kind::Face | Kind::Chip);
        let (gu, gv) = if centred { (0.5, 0.5) } else { (0.13, 0.17) };
        let hit = (c.x + c.w * gu, c.y + c.h * gv);
        let m = mouth(logo);
        let far = cl((hit.0 - m.0).hypot(hit.1 - m.1) / 1000.);
        let ts = if kind == Kind::Sheet { 0. } else { mix(66., 104., far) };
        let tp = if kind == Kind::Sheet { 40. } else { ts + 30. };
        let noise = (seed * 127.1 + 935.1).sin() * 43758.547;
        Self {
            key,
            kind,
            c,
            url,
            face_url: String::new(),
            img: Pic::Black,
            face: None,
            seed,
            phase: Phase::Open,
            t: 0.,
            dir: 1.,
            rate: 1.,
            age: 0.,
            held: 0.,
            live: -1.,
            shown: false,
            failed: false,
            in_watch: false,
            cut: false,
            was_holding: false,
            drop_at: None,
            prev: None,
            roll: None,
            from: Strip::default(),
            old: None,
            page: Rect::default(),
            video: Rect::default(),
            tab: Rect::default(),
            gu,
            gv,
            hit,
            far,
            ts,
            tp,
            side: if hit.0 < m.0 + 60. { -1. } else { 1. },
            sag: 0.10 + 0.07 * (noise - noise.floor()),
            open: if kind == Kind::Touch { 150. } else { tp + OUT + 350. },
        }
    }

    fn start(mut self, s: &mut Stage, page: Rect) {
        self.page = page;
        self.video = s.video.unwrap_or(page);
        self.tab = Rect::new(page.x + 8., page.y + 4., 110., 30.);
        self.from = if s.strip.rects.iter().all(Option::is_some) { s.strip.clone() } else { Strip::default() };
        s.ghost = s.cur.take().filter(|a| a.phase == Phase::Back && a.dir > 0.);
        s.last = None;
        s.lingering = true;
        s.cur = Some(self);
    }

    fn belongs(&self, now: &Now) -> bool {
        let gone = self.phase == Phase::Back || self.cut;
        !now.blocked && if now.watching { now.key.as_ref() == Some(&self.key) && (!gone || self.dir < 0.) } else { gone }
    }

    /// Returns false once there is nothing left to draw.
    fn advance(&mut self, dt: f32, arrival: Option<bool>) -> bool {
        self.age += dt;
        let step = dt * self.dir * self.rate;
        match self.phase {
            Phase::Open => {
                self.t += step;
                let landed = self.tp + LAND;
                if self.cut && (if self.dir < 0. { self.t <= landed } else { self.t >= landed }) {
                    self.phase = Phase::Back;
                    self.t = ROLL;
                    self.dir = 1.;
                    self.rate = 1.;
                } else if self.t >= self.open {
                    self.held = self.t - self.open;
                    self.phase = Phase::Hold;
                }
                true
            }
            Phase::Back => {
                self.t += step;
                if self.t <= 0. && self.dir < 0. {
                    self.phase = Phase::Hold;
                    self.t = 0.;
                    self.dir = 1.;
                    self.rate = 1.;
                    self.held = 10_000.;
                    self.roll = None;
                    self.cut = false;
                }
                self.t < BACK
            }
            Phase::Hold => {
                self.held += dt;
                if self.shown {
                    self.live += dt;
                } else if arrival.is_some() || self.age > LONGEST_WAIT {
                    self.shown = true;
                    self.failed = arrival == Some(true);
                    self.live = 0.;
                }
                self.live < LET_GO
            }
        }
    }

    fn leave(&mut self, frame: Option<Frame>) {
        if self.phase == Phase::Back {
            self.dir = 1.;
            self.rate = 1.;
            return;
        }
        let opening = self.phase == Phase::Open && self.kind != Kind::Touch;
        if opening && !(self.in_watch && self.t < self.tp + OUT) {
            self.cut = true;
            (self.dir, self.rate) = if self.t > self.tp + LAND { (-1., 1.9) } else { (1., 1.6) };
            return;
        }
        self.drop_at = (self.shown && self.live < 235.).then(|| cl(1.16 * seg(self.live, 45., 235.).powf(1.9)));
        self.roll = if opening { self.prev.take() } else if self.shown && !self.failed { frame } else { None };
        self.was_holding = !self.shown && self.phase == Phase::Hold;
        self.phase = Phase::Back;
        self.t = 0.;
        self.dir = 1.;
        self.rate = 1.;
    }

    fn slide(&self) -> f32 {
        if self.phase == Phase::Open && self.kind != Kind::Touch { ease(self.t, 20., self.tp + 70.) } else { 1. }
    }

    fn tug(&self) -> f32 {
        let t = self.held;
        let u = if t < 2600. { (t + 350.) % 1500. } else { (t + 1900.) % 2900. };
        bell(u, 900., 1180.) * seg(t, 250., 500.)
    }

    fn strip_look(&self, count: usize) -> StripLook {
        let t = self.t;
        let q = t - self.tp;
        match self.phase {
            Phase::Open if self.kind == Kind::Touch => StripLook { opacity: 1., rest: 1., squash: settle(t - 88., 0.16), label: 1. },
            Phase::Open => StripLook {
                opacity: if self.in_watch { 1. } else { ease(t, 20., 110.) },
                rest: 1.,
                squash: settle(q - LAND + 12., 0.30),
                label: ease(q - OUT, 120., 215.),
            },
            Phase::Hold => {
                let squash = if self.live < 0. { -0.05 * self.tug() } else { settle(self.live - 8., -0.10) };
                StripLook { opacity: 1., rest: 1., squash, label: 1. }
            }
            Phase::Back => StripLook {
                opacity: if count > 1 { 1. - ease(t, 120., ROLL) } else { 1. - ease(t, 300., 301.) },
                rest: 1. - ease(t, 60., ROLL),
                squash: if self.cut { 0. } else { -0.13 * bell(t, 95., 205.) },
                label: if self.cut { 0. } else { 1. - ease(t, 40., 120.) },
            },
        }
    }

    /// How much of the picture lying in the tab, or carried to the link, is seen.
    fn carried_alpha(&self) -> f32 {
        let (t, q) = (self.t, self.t - self.tp);
        match self.phase {
            Phase::Open if self.kind != Kind::Touch && q >= LAND => 1. - ease(q - OUT, 95., 195.),
            Phase::Back if t < ROLL + 104. => {
                let there = if self.cut { 1. } else { ease(t, 45., 135.) };
                there * (1. - seg(in_out(seg(t, ROLL, ROLL + 104.)), 0.9, 1.))
            }
            _ => 0.,
        }
    }

    fn carried(&self, link: Option<Rect>, logo: Rect) -> Rect {
        let (t, tab) = (self.t, self.tab);
        if self.phase != Phase::Back || t < ROLL {
            return pill(tab, self.strip_look(1).squash);
        }
        let end = match link {
            Some(l) => Rect::new(l.x + l.w / 2. - 13., l.y + l.h / 2. - 7., 26., 14.),
            None => {
                let m = mouth(logo);
                Rect::new(m.0 - 4., m.1 - 2., 8., 4.)
            }
        };
        let arc = -7. * (PI * in_out(seg(t, ROLL, ROLL + 104.))).sin();
        let edge = |v: f32| {
            let w = in_out(seg(t, ROLL + v * 5., ROLL + 98. + v * 5.));
            (mix(tab.x, end.x, w), mix(tab.w, end.w, w), mix(tab.y + v * 30., end.y + v * end.h, w) + arc)
        };
        let (top, low) = (edge(0.), edge(1.));
        Rect::new(top.0, top.2, top.1, (low.2 - top.2).max(4.))
    }

    fn picture(&self) -> Rect {
        let b = self.video;
        let s = (b.w / 16.).min(b.h / 9.).max(0.);
        Rect::new(b.x + (b.w - s * 16.) / 2., b.y + (b.h - s * 9.) / 2., s * 16., s * 9.)
    }

    fn hold_at(&self, logo: Rect) -> (f32, f32) {
        let t = self.tab;
        ((mouth(logo).0 - 2.).min(t.x + t.w - 32.).max(t.x + 13.), t.y + 4.)
    }

    fn fold(&self, q: f32, a: f32, v: f32) -> f32 {
        let c = (v * 8.5 - q * 0.03 + self.seed).cos();
        a * (0.62 * c.max(0.) - 0.22 * (-c).max(0.)) * (0.35 + 0.65 * (v * 1.6).min(1.))
    }

    /// The picture pulled up into the tab.
    fn haul(&self, q: f32, hold: (f32, f32), v: f32) -> (f32, f32, f32) {
        let (c, t) = (self.c, self.tab);
        let h = t.w * 9. / 16.;
        let e = Rect::new(t.x, t.y + 15. - h / 2., t.w, h);
        let big = cl(c.w / 253.);
        let z = ease(q, 112., LAND);
        let pin = ease(q, -30., 50.) * (1. - ease(q, 70., 145.)) * 0.55;
        let flutter = ease(q, 15., 80.) * (1. - ease(q, 95., 150.)) * 15. * big;
        let kick = bell(q, -30., 36.) * big;
        let ug = mix(self.gu, (hold.0 - t.x) / t.w, ease(q, 30., 140.));
        let across = mix(spring(q - v * 52., 30., 0.80), 1., z);
        let down = mix(spring(q - v * 60., 30., 0.82), 1., z);
        let (mut w, mut x) = (mix(c.w, e.w, across), mix(c.x, e.x, across));
        let k = 1. - pin * (-v * 2.9).exp();
        x += w * cl(ug) * (1. - k);
        w *= k;
        x += flutter * (v * 7.5 - q * 0.03 + self.seed).sin() * v.powf(0.7) + kick * 3. * self.side;
        (x, w, mix(c.y + v * c.h, e.y + v * e.h, down) + kick * c.h * 0.075 * gauss(v - self.gv, 0.34))
    }

    /// Out of the bottom of the tab, lower edge first.
    fn unroll(&self, u: f32, v: f32) -> (f32, f32, f32) {
        let (t, p) = (self.tab, self.picture());
        let (sx, sw, sy) = (t.x + 9., t.w - 18., t.y + 20.);
        let z = ease(u, 225., 350.);
        let d = (1. - v) * 88.;
        let y = mix(spring(u - d, 26., 0.80), 1., z);
        let w = mix(spring(u - d - 14., 24., 0.88), 1., z);
        let sway = 11. * (v * 7. - u * 0.03 + self.seed).sin() * bell(u - d, 15., 250.);
        (mix(sx, p.x, w) + sway, mix(sw, p.w, w).max(sw * 0.8), mix(sy, p.y + v * p.h, y))
    }

    /// Back up into it, upper edge first.
    fn rollup(&self, t: f32, v: f32) -> (f32, f32, f32) {
        let (tab, p) = (self.tab, self.picture());
        let (sx, sw, sy) = (tab.x + 9., tab.w - 18., tab.y + 20.);
        let d = v * 62.;
        let y = seg(t, 6. + d, 138. + d).powf(1.6);
        let w = ease(t, 2. + d * 0.9, 112. + d);
        let sway = 10. * (v * 7. + t * 0.03 + self.seed).sin() * bell(t - d, 10., 140.);
        (mix(p.x, sx, w) + sway, mix(p.w, sw, w), mix(p.y + v * p.h, sy, y))
    }
}

/// Everything under the tab strip: the page fading out and the big cloth.
pub fn under() -> AnyElement {
    let cloth = layer(|s, paint| {
        if let Some(g) = &s.ghost {
            paint.back_under(g);
        }
        let Some(a) = &s.cur else { return };
        match a.phase {
            Phase::Open => paint.open_under(a),
            Phase::Hold => paint.hold_under(a),
            Phase::Back => paint.back_under(a),
        }
    });
    gpui::deferred(cloth).into_any_element()
}

/// Everything over it: what lies in the tab, the frog and its tongue.
pub fn over() -> AnyElement {
    let alpha = with(|s| s.cur.as_ref().map_or(0., Act::carried_alpha));
    let carried = layer(|s, paint| {
        let Some(a) = s.cur.as_ref().filter(|a| a.carried_alpha() > 0.) else { return };
        let r = a.carried(s.link, paint.logo);
        if a.phase == Phase::Open && a.kind == Kind::Face {
            paint.round_face(a, a.tab.x + a.tab.w / 2., r.y + r.h / 2., 14. * (0.5 + 0.5 * a.carried_alpha()));
        } else {
            paint.chip(&a.img, r);
        }
    });
    let frog = layer(|s, paint| {
        let Some(a) = &s.cur else { return };
        let face = paint.pose(a);
        paint.logo(s.mark.clone(), &face);
        match a.phase {
            Phase::Open => paint.open_over(a, &face),
            Phase::Hold => paint.hold_over(a, &face),
            Phase::Back => paint.back_over(a, s.link, &face),
        }
        paint.lids(&face);
    });
    gpui::deferred(div().absolute().inset_0().child(div().absolute().inset_0().opacity(alpha).child(carried)).child(frog)).into_any_element()
}

fn layer(draw: impl Fn(&Stage, &mut Painter) + 'static) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            with(|s| {
                let Some(logo) = s.logo else { return };
                s.settle_places();
                draw(s, &mut Painter { scale: window.scale_factor(), window, logo });
            })
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

impl Stage {
    fn settle_places(&mut self) {
        let tab = self.strip.rects.get(self.strip.shown).copied().flatten();
        let Some(a) = self.cur.as_mut() else { return };
        if let Some(t) = tab.filter(|t| t.w > 0.) {
            a.tab = t;
        }
        if a.phase != Phase::Back
            && !a.cut
            && let (Some(page), Some(video)) = (self.page, self.video)
        {
            (a.page, a.video) = (page, video);
        }
    }
}

struct Painter<'a> {
    window: &'a mut Window,
    scale: f32,
    logo: Rect,
}

#[derive(Default)]
struct Tongue {
    reach: f32,
    sag: f32,
    tension: f32,
    wobble: f32,
    splat: f32,
}

struct Cloth<'a> {
    pic: &'a Pic,
    lower: Option<(f32, &'a Pic)>,
    fold: &'a dyn Fn(f32) -> f32,
    top: f32,
    hem: f32,
    hem_color: Hsla,
}

fn shade() -> Hsla {
    gpui::rgb(0x0d0b09).into()
}

fn shine() -> Hsla {
    gpui::rgb(0xf4efe3).into()
}

impl Painter<'_> {
    fn snap(&self, v: f32) -> f32 {
        (v * self.scale).round() / self.scale
    }

    fn fill(&mut self, r: Rect, color: Hsla, a: f32) {
        if r.w <= 0. || r.h <= 0. || a <= 0. {
            return;
        }
        let (x, y) = (self.snap(r.x), self.snap(r.y));
        let r = Rect::new(x, y, self.snap(r.right()) - x, self.snap(r.bottom()) - y);
        self.window.paint_quad(gpui::fill(r.bounds(), color.opacity(a.min(1.))));
    }

    fn pic(&mut self, pic: &Pic, whole: Rect, clip: Rect) {
        let (x, y) = (self.snap(clip.x), self.snap(clip.y));
        let clip = Rect::new(x, y, self.snap(clip.right()) - x, (self.snap(clip.bottom()) - y).max(1. / self.scale));
        if clip.w <= 0. || whole.w <= 0. || whole.h <= 0. {
            return;
        }
        self.window.with_content_mask(Some(ContentMask { bounds: clip.bounds() }), |window| match pic {
            Pic::Image(img) => {
                let whole = cover(img, whole).bounds();
                window.paint_image(whole, whole, Corners::default(), img.clone(), 0, false).ok();
            }
            Pic::Frame((shape, frame)) => frame(contain(*shape, whole).bounds(), window),
            Pic::Black => window.paint_quad(gpui::fill(clip.bounds(), gpui::black())),
        });
    }

    fn poly(&mut self, points: impl IntoIterator<Item = (f32, f32)>, color: Hsla) {
        let mut path = PathBuilder::fill();
        let mut points = points.into_iter();
        let Some(first) = points.next() else { return };
        path.move_to(point(px(first.0), px(first.1)));
        for p in points {
            path.line_to(point(px(p.0), px(p.1)));
        }
        path.close();
        if let Ok(path) = path.build() {
            self.window.paint_path(path, color);
        }
    }

    fn cloth(&mut self, shape: impl Fn(f32) -> (f32, f32, f32), o: Cloth) {
        let edge: Vec<_> = (0..=ROWS).map(|i| shape(i as f32 / ROWS as f32)).collect();
        for i in 0..ROWS {
            let ((x0, w0, y0), (x1, w1, y1)) = (edge[i], edge[i + 1]);
            let (y, h) = (y0.min(y1), (y1 - y0).abs());
            if h <= 0.01 {
                continue;
            }
            let (x, w) = ((x0 + x1) / 2., (w0 + w1) / 2.);
            let top = y.max(o.top);
            let clip = Rect::new(x.max(0.), top, w - (x.max(0.) - x), y + h - top);
            if clip.h <= 0. {
                continue;
            }
            let v = i as f32 / ROWS as f32;
            let pic = o.lower.filter(|(from, _)| v >= *from).map_or(o.pic, |(_, p)| p);
            self.pic(pic, Rect::new(x, y - i as f32 * h, w, h * ROWS as f32), clip);
            let fold = (o.fold)(v);
            if fold.abs() > 0.004 {
                self.fill(clip, if fold > 0. { shade() } else { shine() }, fold.abs());
            }
        }
        if o.hem > 0. {
            let side = |right: bool| -> Vec<(f32, f32)> {
                edge.iter().filter(|e| e.2 >= o.top).map(|e| (if right { e.0 + e.1 } else { e.0 }, e.2)).collect()
            };
            for (e, d) in [(side(false), -1.), (side(true), 1.)] {
                if e.len() < 2 {
                    continue;
                }
                let outer = (0..e.len()).rev().map(|i| {
                    let slope = (e[(i + 1).min(e.len() - 1)].0 - e[i.saturating_sub(1)].0).abs() / 2. + 1.;
                    (e[i].0 + d * slope, e[i].1)
                });
                self.poly(e.iter().copied().chain(outer), o.hem_color.opacity(o.hem));
            }
        }
    }

    fn chip(&mut self, pic: &Pic, r: Rect) {
        if r.w <= 0. || r.h <= 0. {
            return;
        }
        let round = Corners::all(px((r.h / 2.).min(15.)));
        let h = r.w * 9. / 16.;
        match pic {
            Pic::Image(img) => {
                let whole = cover(img, Rect::new(r.x, r.y + (r.h - h) / 2., r.w, h));
                self.window.paint_image(r.bounds(), whole.bounds(), round, img.clone(), 0, false).ok();
            }
            _ => self.window.paint_quad(gpui::fill(r.bounds(), gpui::black()).corner_radii(round)),
        }
    }

    fn round_face(&mut self, a: &Act, x: f32, y: f32, r: f32) {
        if r < 0.6 {
            return;
        }
        let b = Rect::new(x - r, y - r, 2. * r, 2. * r).bounds();
        if let Some(img) = &a.face {
            self.window.paint_image(b, b, Corners::all(px(r)), img.clone(), 0, false).ok();
        }
    }

    /// A point of the logo's 1122x864 drawing, moved with the frog.
    fn on_face(&self, f: &Face, ax: f32, ay: f32) -> (f32, f32) {
        let l = self.logo;
        let (ox, oy) = (l.x + l.w * 0.6, l.bottom());
        let (x, y) = (l.x + ax / 1122. * l.w, l.y + ay / 864. * l.h);
        (ox + (x - ox) * (1. + f.squash * 0.6) + f.dx, oy + (y - oy) * (1. - f.squash))
    }

    fn lip(&self, f: &Face, a: (f32, f32), c: (f32, f32), b: (f32, f32)) -> Vec<(f32, f32)> {
        (0..=14)
            .map(|i| {
                let u = i as f32 / 14.;
                let (p, q, r) = ((1. - u) * (1. - u), 2. * u * (1. - u), u * u);
                self.on_face(f, p * a.0 + q * c.0 + r * b.0, p * a.1 + q * c.1 + r * b.1)
            })
            .collect()
    }

    fn logo(&mut self, mark: Option<Arc<RenderImage>>, f: &Face) {
        if let Some(mark) = mark {
            let (a, b) = (self.on_face(f, 0., 0.), self.on_face(f, 1122., 864.));
            let b = Rect::new(a.0, a.1, b.0 - a.0, b.1 - a.1).bounds();
            self.window.paint_image(b, b, Corners::default(), mark, 0, false).ok();
        }
        if f.open <= 0.02 {
            return;
        }
        let o = f.open;
        let up = self.lip(f, (487., 362.), (668., 418. - o * 26.), (828., 322.));
        for (a, c, b, color) in [
            ((474., 352.), (668., 492. + o * 200.), (840., 312.), 0x1c1b19),
            ((482., 358.), (668., 476. + o * 200.), (832., 318.), 0x696156),
            ((487., 362.), (668., 436. + o * 190.), (828., 322.), 0x2a100b),
        ] {
            let low = self.lip(f, a, c, b);
            self.poly(up.iter().copied().chain(low.into_iter().rev()), gpui::rgb(color).into());
        }
    }

    fn lids(&mut self, f: &Face) {
        if f.lid <= 0.02 {
            return;
        }
        for (x, y, rx, ry) in [(518., 284., 92., 66.), (722., 252., 112., 70.)] {
            let arc = |low: bool| -> Vec<(f32, f32)> {
                (0..=14)
                    .map(|i| {
                        let u = i as f32 / 7. - 1.;
                        let s = (1. - u * u).max(0.).sqrt();
                        self.on_face(f, x + rx * u, if low { y - ry * s + 2. * ry * s * f.lid } else { y - ry * s - 4. })
                    })
                    .collect()
            };
            let (top, low) = (arc(false), arc(true));
            self.poly(top.into_iter().chain(low.iter().rev().copied()), gpui::rgb(0xcfc8b4).into());
            let line = low.iter().rev().map(|p| (p.0, p.1 + 0.9));
            self.poly(low.iter().copied().chain(line), gpui::rgb(0x1c1b19).into());
        }
    }

    fn tongue(&mut self, f: &Face, tip: (f32, f32), o: Tongue) {
        let m = self.on_face(f, 655., 415. + f.open * 50.);
        let e = (mix(m.0, tip.0, o.reach), mix(m.1, tip.1, o.reach));
        let (dx, dy) = (e.0 - m.0, e.1 - m.1);
        let len = dx.hypot(dy);
        if len < 3. {
            return;
        }
        let (nx, ny) = (-dy / len, dx / len);
        let sag = o.sag * len;
        let z = self.logo.w / 52.;
        let at = |u: f32| {
            let c = 4. * u * (1. - u) * sag * 0.5 + (u * PI * 2.).sin() * o.wobble;
            (m.0 + dx * u + nx * c, m.1 + dy * u + ny * c)
        };
        let pad = 5.9 * z * (1. + 0.5 * o.splat);
        let pad_len = 11. * z * (1. - 0.3 * o.splat);
        let body = mix(2.5, 1.55, o.tension) * z;
        let root = 3.7 * z;
        let (mut left, mut right, mut light) = (vec![], vec![], vec![]);
        for i in 0..=34 {
            let u = 1. - (1. - i as f32 / 34.).powf(1.7);
            let d = (1. - u) * len;
            let (p, b, c) = (at(u), at((u + 0.01).min(1.)), at((u - 0.01).max(0.)));
            let (tx, ty) = (b.0 - c.0, b.1 - c.1);
            let t = tx.hypot(ty).max(1e-4);
            let (sx, sy) = (-ty / t, tx / t);
            let along = mix(root, body, smooth(cl(u * len / (len * 0.6).min(70.))));
            let half = pad_len / 2.;
            let w = if d < half {
                pad * (1. - (1. - d / half).powi(2)).max(0.).sqrt()
            } else {
                along.max(mix(pad, along, smooth(cl((d - half) / (pad_len * 1.1)))))
            };
            let w = w.min(len * 0.3 + 1.);
            left.push((p.0 + sx * w, p.1 + sy * w));
            right.push((p.0 - sx * w, p.1 - sy * w));
            if u > 0.06 && d > half * 0.6 {
                light.push((p, (sx * w, sy * w)));
            }
        }
        let colors = if theme::is_light() { [0x8a2814, 0xcf4c30, 0xea8d74] } else { [0x8e2f1a, 0xd9573a, 0xf0967a] };
        let outline: Vec<_> = left.into_iter().chain(right.into_iter().rev()).collect();
        self.poly(outline.iter().map(|p| (p.0 + 0.2, p.1 + 0.9)), gpui::rgb(colors[0]).into());
        self.poly(outline, gpui::rgb(colors[1]).into());
        let s = if dx >= 0. { -1. } else { 1. };
        let edge = |k: f32| light.iter().map(move |(p, n)| (p.0 + s * n.0 * k, p.1 + s * n.1 * k));
        let shine: Vec<_> = edge(0.62).chain(edge(0.28).rev()).collect();
        self.poly(shine, Hsla::from(gpui::rgb(colors[2])).opacity(0.75));
    }

    fn around(&mut self, outer: Rect, inner: Rect, color: Hsla, a: f32) {
        self.fill(Rect::new(outer.x, outer.y, outer.w, inner.y - outer.y), color, a);
        self.fill(Rect::new(outer.x, inner.bottom(), outer.w, outer.bottom() - inner.bottom()), color, a);
        self.fill(Rect::new(outer.x, inner.y, inner.x - outer.x, inner.h), color, a);
        self.fill(Rect::new(inner.right(), inner.y, outer.right() - inner.right(), inner.h), color, a);
    }

    fn pose(&self, a: &Act) -> Face {
        let t = a.t;
        match a.phase {
            Phase::Open if a.kind == Kind::Touch => {
                Face { open: out_cubic(seg(t, 0., 40.)), squash: 0.05 * bell(t, 0., 150.), ..Face::default() }
            }
            Phase::Open => {
                let q = t - a.tp;
                let lean = ease(q, -20., 70.) * (1. - ease(q, 95., 165.));
                let weight = mix(0.7, 1., a.far);
                Face {
                    open: out_cubic(seg(t, 0., 42.)) * mix(1., 0.5, ease(q, 120., 320.)),
                    squash: 0.07 * bell(t, 0., a.ts.max(60.)) - 0.07 * lean * weight + 0.075 * bell(q, 150., 290.),
                    dx: -2.1 * lean * a.side * weight,
                    lid: 0.,
                }
            }
            Phase::Hold if a.live < 0. => {
                let (t, tug) = (a.held, a.tug());
                Face {
                    open: mix(0.5, 0.36, ease(t, 0., 260.)) + 0.12 * tug,
                    squash: -0.045 * tug,
                    dx: -1.1 * tug,
                    lid: bell((t + 1500.) % 3700., 3400., 3560.),
                }
            }
            Phase::Hold => {
                let l = a.live;
                Face {
                    open: 0.42 * (1. - ease(l, 70., 120.)) + 0.25 * bell(l, 20., 85.),
                    squash: 0.075 * bell(l, 85., 215.) - 0.03 * bell(l, 215., 250.),
                    dx: 0.,
                    lid: if a.failed { 0.55 * ease(l, 120., 240.) * (1. - seg(l, 225., 250.)) } else { bell(l, 110., 225.) },
                }
            }
            Phase::Back => Face {
                open: out_cubic(seg(t, 0., 36.)) * (1. - ease(t, ROLL + 148., BACK - 6.)),
                squash: 0.05 * bell(t, 0., 70.) - 0.06 * bell(t, 60., 300.) + 0.055 * bell(t, ROLL + 140., BACK),
                dx: 1.7 * bell(t, ROLL - 10., ROLL + 130.),
                lid: bell(t, BACK - 90., BACK - 4.),
            },
        }
    }

    fn open_under(&mut self, a: &Act) {
        let (t, v, b, p) = (a.t, a.picture(), a.video, a.page);
        let u = t - a.tp - OUT;
        let paper = theme::bg();
        if a.kind == Kind::Touch {
            self.fill(b, gpui::black(), 1.);
            self.pic(&a.img, v, v);
            return;
        }
        if a.in_watch {
            self.fill(b, gpui::black(), 1.);
            if let Some(prev) = &a.prev {
                self.pic(&Pic::Frame(prev.clone()), v, v);
                self.fill(b, gpui::black(), ease(u, 10., 120.));
            }
        } else {
            let covered = ease(u, 15., 150.);
            if a.kind == Kind::Picture && covered < 1. {
                self.fill(Rect::new(a.c.x - 1., a.c.y - 1., a.c.w + 2., a.c.h + 2.), paper, 1.);
            }
            let band = ease(t, 20., 110.);
            let h = if p.w < 480. { 28. } else { 22. };
            self.fill(Rect::new(p.x, p.y, p.w, h), paper, band);
            if band > 0. {
                let (from, to) = (linear_color_stop(paper.opacity(band), 0.), linear_color_stop(paper.opacity(0.), 1.));
                let edge = Rect::new(p.x, p.y + h, p.w, 14.).bounds();
                self.window.paint_quad(gpui::fill(edge, linear_gradient(180., from, to)));
            }
            if covered < 1. || a.cut {
                self.fill(p, paper, covered);
            } else {
                self.around(p, b, paper, 1. - ease(u, 160., 300.));
                self.fill(b, paper, 1.);
            }
        }
        if u > 0. {
            let depth = 0.40 * ease(u, 0., 60.) * (1. - ease(u, 190., 320.));
            self.cloth(
                |v| a.unroll(u, v),
                Cloth {
                    pic: &a.img,
                    lower: None,
                    fold: &|v| a.fold(u, depth, v),
                    top: a.tab.y + 15.,
                    hem: ease(u, 0., 30.) * (1. - seg(u, 318., 340.)),
                    hem_color: if a.in_watch { gpui::black() } else { paper },
                },
            );
        }
    }

    fn open_over(&mut self, a: &Act, face: &Face) {
        let t = a.t;
        let hold = a.hold_at(self.logo);
        if a.kind == Kind::Touch {
            let o = Tongue {
                reach: out_cubic(seg(t, 15., 88.)),
                sag: 0.12 * (1. - seg(t, 40., 120.)),
                splat: bell(t, 80., 150.),
                ..Tongue::default()
            };
            return self.tongue(face, hold, o);
        }
        let (tab, q) = (a.tab, t - a.tp);
        let flying = t < a.ts;
        let mut tip = a.hit;
        if q < LAND {
            let k = ease(q, LAND - 60., LAND);
            let grip = a.haul(q, hold, a.gv * (1. - ease(q, 30., 130.)));
            let ug = mix(a.gu, (hold.0 - tab.x) / tab.w, ease(q, 30., 140.));
            let land = ease(q, 100., LAND);
            if !flying {
                tip = (mix(grip.0 + grip.1 * ug, hold.0, land), mix(grip.2, hold.1, land));
            }
            if a.kind == Kind::Face {
                let r = a.c.w / 2. * mix(1., 0.93, k);
                if !flying {
                    let y = mix(tip.1 + r * 0.5 * seg(q, 0., 40.), tab.y + 15., k);
                    self.round_face(a, mix(tip.0, tab.x + tab.w / 2., k), y, r);
                }
            } else if a.kind != Kind::Chip || !flying {
                let m = if k > 0. { (1. - k) * 70. } else { 4000. };
                let clip = Rect::new(tab.x - m, tab.y - m, tab.w + 2. * m, tab.h + 2. * m).bounds();
                let depth = 0.45 * ease(q, 0., 60.) * (1. - ease(q, 90., 150.));
                let scale = self.scale;
                let logo = self.logo;
                self.window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                    Painter { window, scale, logo }.cloth(
                        |v| a.haul(q, hold, v),
                        Cloth {
                            pic: &a.img,
                            lower: None,
                            fold: &|v| a.fold(q, depth, v),
                            top: 0.,
                            hem: seg(q, 0., 30.),
                            hem_color: theme::bg(),
                        },
                    );
                });
            }
        } else {
            tip = (hold.0, hold.1 + 30. * settle(q - LAND + 12., 0.30).max(0.));
        }
        let o = Tongue {
            reach: if a.kind == Kind::Sheet { 1. } else { out_cubic(seg(t, 14., a.ts)) },
            sag: a.sag * a.side * (1. - ease(t, a.ts * 0.45, a.tp + 15.)),
            tension: ease(q, -20., 30.) * (1. - ease(q, 110., 220.)),
            wobble: 4.5 * ring(q + 30., 0.055, 0.016) * (1. - ease(q, 80., 150.)),
            splat: bell(t, a.ts - 8., a.tp + 30.) + 0.25 * seg(t, a.tp, a.tp + 60.) + 0.7 * bell(q, LAND - 15., LAND + 80.),
        };
        self.tongue(face, tip, o);
    }

    fn hold_under(&mut self, a: &Act) {
        let (b, v) = (a.video, a.picture());
        let bars = if a.in_watch { gpui::black() } else { theme::bg() };
        if a.live < 0. {
            self.fill(b, bars, 1.);
            self.pic(&a.img, v, v);
            return;
        }
        self.around(b, v, bars, 1. - ease(a.live, 45., 200.));
        self.falling(a, v, seg(a.live, 45., 235.).powf(1.9) * v.h * 1.16);
    }

    /// The top edge falls and gathers into folds; what is below them stays put.
    fn falling(&mut self, a: &Act, v: Rect, d: f32) {
        let gathered = (v.h * 0.16).min(d * 0.8);
        if d < v.h {
            self.pic(&a.img, v, Rect::new(v.x, v.y + d, v.w, v.h - d));
        }
        if gathered < 1. {
            return;
        }
        for i in 0..22 {
            let k = i as f32 / 22.;
            let h = gathered / 22.;
            let y = v.y + d - gathered + gathered * k;
            if y >= v.bottom() {
                break;
            }
            let from = (d - gathered * 2.4 * (1. - k)).max(0.);
            let whole = v.h * h / (gathered * 2.4 / 22.);
            let clip = Rect::new(v.x, y, v.w, h.min(v.bottom() - y));
            self.pic(&a.img, Rect::new(v.x, y - from / v.h * whole, v.w, whole), clip);
            let s = (k * PI * 3.2 + 0.4).sin() * (1. - k * 0.8);
            self.fill(clip, if s > 0. { shade() } else { shine() }, if s > 0. { 0.42 * s } else { -0.13 * s });
        }
    }

    fn hold_over(&mut self, a: &Act, face: &Face) {
        let hold = a.hold_at(self.logo);
        if a.live < 0. {
            let (t, tug) = (a.held, a.tug());
            let sway = (t / 420.).sin() * 0.02;
            let o = Tongue {
                reach: 1.,
                sag: -(0.2 + sway) * ease(t, 0., 260.) * (1. - tug),
                tension: 0.7 * tug,
                splat: 0.25 + 0.15 * tug,
                wobble: 0.,
            };
            return self.tongue(face, (hold.0, hold.1 - 1.6 * tug), o);
        }
        let reach = 1. - seg(a.live, 8., 85.).powi(3);
        if reach > 0.04 {
            self.tongue(face, hold, Tongue { reach, sag: -0.25 * (1. - reach), tension: 0.3, splat: 0.2, wobble: 0. });
        }
    }

    fn back_under(&mut self, a: &Act) {
        let (t, paper) = (a.t, theme::bg());
        self.fill(a.page, paper, 1. - ease(t, 60., ROLL));
        if t < 206. && !a.cut {
            let depth = 0.36 * bell(t, 5., 200.);
            let live = a.roll.clone().map(Pic::Frame);
            self.cloth(
                |v| a.rollup(t, v),
                Cloth {
                    pic: live.as_ref().unwrap_or(&a.img),
                    lower: a.drop_at.map(|from| (from, &a.img)),
                    fold: &|v| a.fold(-t, depth, v),
                    top: a.tab.y + 15.,
                    hem: ease(t, 20., 60.),
                    hem_color: paper,
                },
            );
        }
    }

    fn back_over(&mut self, a: &Act, link: Option<Rect>, face: &Face) {
        let t = a.t;
        let given = t >= ROLL + 104.;
        let mut tip = a.hold_at(self.logo);
        if t >= ROLL {
            let r = a.carried(link, self.logo);
            let s = seg(t, ROLL, ROLL + 45.);
            tip = (mix(tip.0, r.x + r.w * 0.5, s), mix(tip.1, r.y + 4., s));
        }
        let reach = if given {
            1. - ease(t, ROLL + 108., ROLL + 168.)
        } else if a.was_holding || a.cut {
            1.
        } else {
            out_cubic(seg(t, 0., 38.))
        };
        if reach > 0.04 {
            let o = Tongue {
                reach,
                sag: -0.085 * if given { 1. } else { ease(t, ROLL + 20., ROLL + 104.) },
                tension: 0.5 * bell(t, ROLL, ROLL + 104.),
                splat: 0.25 + 0.6 * bell(t, ROLL + 90., ROLL + 130.),
                wobble: 0.,
            };
            self.tongue(face, tip, o);
        }
    }
}

fn pill(t: Rect, q: f32) -> Rect {
    Rect::new(t.x - t.w * q * 0.25, t.y + 30. * q, t.w * (1. + q * 0.5), 30. * (1. - q) + (-q).max(0.) * 4.)
}

/// Grows a 16:9 place so that a picture of another shape fills it uncropped sideways or lengthways.
fn cover(img: &RenderImage, r: Rect) -> Rect {
    let s = img.size(0);
    let k = (s.width.0.max(1) as f32 / s.height.0.max(1) as f32) / (16. / 9.);
    if (k - 1.).abs() < 0.03 {
        r
    } else if k < 1. {
        Rect::new(r.x, r.y - r.h * (1. / k - 1.) / 2., r.w, r.h / k)
    } else {
        Rect::new(r.x - r.w * (k - 1.) / 2., r.y, r.w * k, r.h)
    }
}

/// Shrinks a 16:9 place, however stretched, to the shape of a video inside it.
fn contain(shape: f32, r: Rect) -> Rect {
    let k = shape / (16. / 9.);
    let (w, h) = (r.w * k.min(1.), r.h / k.max(1.));
    Rect::new(r.x + (r.w - w) / 2., r.y + (r.h - h) / 2., w, h)
}

/// Lays out a page for another width than the one being shown.
pub struct Kept {
    page: AnyElement,
    width: f32,
    around: f32,
}

pub fn kept(page: impl IntoElement, width: f32, around: f32) -> Kept {
    Kept { page: page.into_any_element(), width, around }
}

impl Element for Kept {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        cards::set_page_width(self.width);
        let id = self.page.request_layout(window, cx);
        cards::set_page_width(self.around);
        (id, ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        cards::set_page_width(self.width);
        self.page.prepaint(window, cx);
        cards::set_page_width(self.around);
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        self.page.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOGO: Rect = Rect { x: 88., y: 8., w: 52., h: 40. };
    const CARD: Rect = Rect { x: 517., y: 402., w: 253., h: 142. };
    const FRAME: f32 = 1000. / 120.;

    fn act(kind: Kind) -> Act {
        let mut a = Act::new(kind, "live:a".into(), String::new(), CARD, LOGO);
        a.page = Rect::new(48., 56., 1048., 824.);
        a.video = Rect::new(48., 94., 1048., 650.);
        a.tab = Rect::new(56., 60., 110., 30.);
        a
    }

    fn run(a: &mut Act, ms: f32, arrival: Option<bool>) -> bool {
        (0..(ms / FRAME).ceil() as usize).all(|_| a.advance(FRAME, arrival))
    }

    fn now(watching: bool, key: &str) -> Now {
        Now { watching, key: Some(key.into()), arrival: None, blocked: false }
    }

    #[test]
    fn opening_is_short_and_waits_for_the_video() {
        for kind in [Kind::Picture, Kind::Face, Kind::Chip, Kind::Sheet, Kind::Touch] {
            assert!(act(kind).open <= 700.);
        }
        let mut a = act(Kind::Picture);
        assert!(run(&mut a, 5000., None));
        assert_eq!(a.phase, Phase::Hold);
        assert!(!a.shown);
        assert!(!run(&mut a, 400., Some(false)));
        assert!(a.shown && !a.failed);
    }

    #[test]
    fn a_video_that_is_early_offline_or_lost_still_ends_it() {
        let mut early = act(Kind::Picture);
        assert!(!run(&mut early, 1000., Some(false)));
        let mut offline = act(Kind::Picture);
        assert!(!run(&mut offline, 1000., Some(true)));
        assert!(offline.failed);
        let mut lost = act(Kind::Picture);
        assert!(!run(&mut lost, LONGEST_WAIT + 1000., None));
    }

    #[test]
    fn leaving_at_any_moment_ends_quickly() {
        for in_watch in [false, true] {
            for ms in (0..1600).step_by(20) {
                let mut a = act(Kind::Picture);
                a.in_watch = in_watch;
                run(&mut a, ms as f32, (ms > 1200).then_some(false));
                a.leave(None);
                assert!(a.belongs(&now(false, "live:b")), "left after {ms} ms");
                assert!(!run(&mut a, 700., None), "left after {ms} ms");
                assert_eq!(a.phase, Phase::Back);
            }
        }
    }

    #[test]
    fn it_stops_when_the_player_shows_something_else() {
        let a = act(Kind::Picture);
        assert!(a.belongs(&now(true, "live:a")));
        assert!(!a.belongs(&now(true, "live:b")));
        assert!(!a.belongs(&now(false, "live:a")));
        assert!(!a.belongs(&Now { blocked: true, ..now(true, "live:a") }));
        assert!(!a.belongs(&Now { key: None, ..now(true, "") }));
    }

    #[test]
    fn the_picture_lands_in_the_tab_and_then_fills_the_player() {
        let a = act(Kind::Picture);
        let hold = a.hold_at(LOGO);
        let near = |a: f32, b: f32| (a - b).abs() < 0.5;
        for v in [0., 0.5, 1.] {
            let (x, w, y) = a.haul(LAND, hold, v);
            assert!(near(x, a.tab.x) && near(w, a.tab.w));
            assert!((a.tab.y - 20. ..=a.tab.bottom() + 20.).contains(&y));
            let p = a.picture();
            let (x, w, y) = a.unroll(350., v);
            assert!(near(x, p.x) && near(w, p.w) && near(y, p.y + v * p.h));
            let (x, w, y) = a.rollup(0., v);
            assert!(near(x, p.x) && near(w, p.w) && near(y, p.y + v * p.h));
        }
    }

    #[test]
    fn neighbours_slide_from_where_they_were() {
        let at = |x: f32| Some(Rect::new(x, 60., 100., 30.));
        let strip = |keys: &[&str], xs: &[f32], shown| Strip {
            keys: keys.iter().map(|k| k.to_string()).collect(),
            rects: xs.iter().map(|x| at(*x)).collect(),
            shown,
        };
        let before = strip(&["a", "b"], &[56., 160.], 0);
        let added = strip(&["a", "n", "b"], &[56., 160., 264.], 1);
        assert_eq!(slide_tab(&before, &added, 0, 0.).dx, 0.);
        assert_eq!(slide_tab(&before, &added, 2, 0.).dx, -104.);
        assert_eq!(slide_tab(&before, &added, 1, 0.).opacity, 0.);
        assert_eq!(slide_tab(&before, &added, 2, 1.), TabLook { dx: 0., width: 1., opacity: 1. });
        let replaced = strip(&["n", "b"], &[56., 160.], 0);
        assert_eq!(slide_tab(&before, &replaced, 0, 0.).opacity, 1.);
    }

    #[test]
    fn presses_record_the_face_and_picture_they_lift() {
        let row = Rect::new(10., 20., 120., 48.);
        let (rect, face) = lift_at(&Lift::Row { left: 8., width: 40. }, row).unwrap();
        assert_eq!(rect, Rect::new(18., 32.75, 40., 22.5));
        assert_eq!(face, None);

        let folded = Rect::new(0., 100., 44., 44.);
        let (rect, face) = lift_at(&Lift::Face { left: 6., size: 32., avatar: "a.png".into() }, folded).unwrap();
        assert_eq!(rect, Rect::new(6., 106., 32., 32.));
        assert_eq!(face.as_deref(), Some("a.png"));

        let wide = Rect::new(0., 100., 200., 44.);
        let (rect, face) = lift_at(&Lift::Face { left: 10., size: 32., avatar: "a.png".into() }, wide).unwrap();
        assert_eq!(rect, Rect::new(10., 106., 32., 32.));
        assert!(face.is_some());

        let card = Rect::new(100., 200., 320., 180.);
        assert_eq!(lift_at(&Lift::Card, card), Some((Rect::new(100., 200., 320., 180.), None)));
        assert_eq!(lift_at(&Lift::Card, Rect::new(100., 200., 320., 100.)), None);
    }
}
