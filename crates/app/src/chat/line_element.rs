use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Corners, CursorStyle, DispatchPhase, Element, ElementId, Font, FontWeight,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ShapedLine, SharedString,
    SharedUri, Size, Style, TextRun, Window, point, px, quad, size,
};
use twitch::badges::Badge;
use twitch::irc::MessageKind;

use super::message::{ChatLine, Fragment};
use crate::emote_store::EmoteRef;
use crate::theme;
use crate::userdata::UserTag;

#[derive(Clone, PartialEq)]
pub struct LineStyle {
    pub theme_id: &'static str,
    pub font_family: SharedString,
    pub font_size: f32,
    pub line_height: f32,
    pub emote_height: f32,
    pub show_timestamps: bool,
    pub animate: bool,
    pub show_deleted: bool,
    pub alt_background: bool,
    pub highlight_mentions: bool,
    pub mark_style: crate::settings::MarkStyle,
}

#[derive(Clone, Debug)]
pub enum Hit {
    Name { user_id: String, login: String, display_name: String, channel: String },
    Mention { login: String, channel: String },
    Link(String),
    ToggleGift(String),
    Thread(usize),
    Menu(usize, Point<Pixels>),
}

#[derive(Clone)]
pub enum HoverKind {
    Emote(EmoteRef),
    Badge(std::sync::Arc<Badge>),
    Note(Option<UserTag>, String),
}

#[derive(Clone)]
pub struct Hover {
    pub kind: HoverKind,
    pub position: Point<Pixels>,
    key: (usize, usize),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct SelPos {
    line: usize,
    item: usize,
    offset: usize,
}

#[derive(Clone, Copy)]
struct Selection {
    anchor: SelPos,
    head: SelPos,
    dragging: bool,
    unit: Unit,
    picked: (SelPos, SelPos),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Char,
    Word,
    Message,
}

#[derive(Default)]
pub struct LineShared {
    pub hover: RefCell<Option<Hover>>,
    tick_pending: Cell<bool>,
    selection: RefCell<Option<Selection>>,
}

impl LineShared {
    fn selected_range(&self) -> Option<(SelPos, SelPos)> {
        let s = (*self.selection.borrow())?;
        match s.anchor.cmp(&s.head) {
            std::cmp::Ordering::Less => Some((s.anchor, s.head)),
            std::cmp::Ordering::Greater => Some((s.head, s.anchor)),
            std::cmp::Ordering::Equal => None,
        }
    }

    pub fn has_selection(&self) -> bool {
        self.selected_range().is_some()
    }

    pub fn clear_selection(&self) {
        self.selection.borrow_mut().take();
    }

    pub fn lines_removed(&self, n: usize) {
        let mut sel = self.selection.borrow_mut();
        if let Some(s) = sel.as_mut() {
            if s.anchor.line < n || s.head.line < n {
                *sel = None;
            } else {
                s.anchor.line -= n;
                s.head.line -= n;
            }
        }
    }

    pub fn lines_inserted(&self, n: usize) {
        if let Some(s) = self.selection.borrow_mut().as_mut() {
            s.anchor.line += n;
            s.head.line += n;
        }
    }

    pub fn selected_text(&self, lines: &[Rc<ChatLine>]) -> Option<String> {
        let (start, end) = self.selected_range()?;
        let mut out: Vec<String> = Vec::new();
        for li in start.line..=end.line {
            let Some(line) = lines.get(li) else { break };
            let mut words: Vec<String> = Vec::new();
            match line.layout.borrow().as_ref() {
                Some(layout) => {
                    for (ix, item) in layout.items.iter().enumerate() {
                        let Some((from, to)) = clip(start, end, li, ix, item) else { continue };
                        match &item.kind {
                            ItemKind::Text { line, glued, .. } => {
                                let part = line.text.get(from..to).unwrap_or_default();
                                match words.last_mut() {
                                    Some(w) if *glued && from == 0 => w.push_str(part),
                                    _ => words.push(part.to_string()),
                                }
                            }
                            ItemKind::Image { hover: Some(HoverKind::Emote(e)), .. } => words.push(e.name.clone()),
                            _ => {}
                        }
                    }
                }
                None if line.system || line.msg.display_name.is_empty() => words.push(line.msg.text.clone()),
                None => words.push(format!("{}: {}", line.msg.display_name, line.msg.text)),
            }
            out.push(words.join(" "));
        }
        let text = out.join("\n");
        (!text.trim().is_empty()).then_some(text)
    }
}

fn item_len(item: &Item) -> usize {
    match &item.kind {
        ItemKind::Text { line, .. } => line.text.len(),
        ItemKind::Image { .. } => 1,
        ItemKind::Border(_) => 0,
    }
}

fn word_span(layout: &LineLayout, ix: usize) -> (usize, usize, usize) {
    let glued = |i: usize| matches!(layout.items.get(i).map(|i| &i.kind), Some(ItemKind::Text { glued: true, .. }));
    let mut first = ix;
    while first > 0 && glued(first) {
        first -= 1;
    }
    let mut last = ix;
    while glued(last + 1) {
        last += 1;
    }
    (first, last, layout.items.get(last).map_or(0, item_len))
}

fn clip(start: SelPos, end: SelPos, li: usize, ix: usize, item: &Item) -> Option<(usize, usize)> {
    let from = start.max(SelPos { line: li, item: ix, offset: 0 });
    let to = end.min(SelPos { line: li, item: ix, offset: item_len(item) });
    (from < to).then_some((from.offset, to.offset))
}

fn item_x(item: &Item, offset: usize) -> Pixels {
    match &item.kind {
        ItemKind::Text { line, .. } => line.x_for_index(offset),
        _ if offset == 0 => px(0.),
        _ => item.bounds.size.width,
    }
}

fn position_at(layout: &LineLayout, p: Point<Pixels>) -> (usize, usize) {
    let selectable = |ix: &usize| !matches!(layout.items[*ix].kind, ItemKind::Border(_));
    let all: Vec<usize> = (0..layout.items.len()).filter(selectable).collect();
    let (Some(&first), Some(&last)) = (all.first(), all.last()) else { return (0, 0) };
    let end_of = |ix: usize| (ix, item_len(&layout.items[ix]));
    if layout.rows.first().is_none_or(|(top, _)| p.y < *top) {
        return (first, 0);
    }
    let Some(row) = layout.rows.iter().position(|(top, bottom)| p.y >= *top && p.y < *bottom) else {
        return end_of(last);
    };
    let in_row: Vec<usize> = all.iter().copied().filter(|ix| layout.items[*ix].row == row).collect();
    for &ix in &in_row {
        let item = &layout.items[ix];
        if p.x < item.bounds.right() {
            let x = (p.x - item.bounds.left()).max(px(0.));
            let offset = match &item.kind {
                ItemKind::Text { line, .. } => line.closest_index_for_x(x),
                _ => usize::from(x > item.bounds.size.width / 2.),
            };
            return (ix, offset);
        }
    }
    in_row.last().map_or((first, 0), |ix| end_of(*ix))
}

type OnHit = Rc<dyn Fn(Hit, &mut Window, &mut App)>;

enum ItemKind {
    Text { line: ShapedLine, hit: Option<Hit>, glued: bool },
    Image { url: SharedUri, overlays: Vec<SharedUri>, bg: Option<Hsla>, hover: Option<HoverKind> },
    Border(Hsla),
}

struct Item {
    bounds: Bounds<Pixels>,
    kind: ItemKind,
    row: usize,
    optical_y: Pixels,
}

pub struct LineLayout {
    key: (i32, u64),
    size: Size<Pixels>,
    items: Vec<Item>,
    rows: Vec<(Pixels, Pixels)>,
    provisional: bool,
    name_hover: Option<(Bounds<Pixels>, HoverKind)>,
}

impl LineLayout {
    pub fn height(&self) -> Pixels {
        self.size.height
    }
}

/// Cap-height ratio shared by Menlo and DejaVu Sans Mono. Shifting a shaped
/// line by this optical offset puts the middle of its capitals on the row's
/// centre line, the same line that images and badges are centred on.
const CAP_RATIO: f32 = 0.729;

fn text_optical_offset(line: &ShapedLine) -> Pixels {
    let cap = px(f32::from(line.font_size) * CAP_RATIO);
    (cap + line.descent - line.ascent) / 2.
}

fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn uri(url: &str) -> SharedUri {
    SharedUri::from(url.to_string())
}

fn loaded_image(url: &SharedUri, window: &mut Window, cx: &mut App) -> Option<std::sync::Arc<gpui::RenderImage>> {
    crate::images::load(url, window, cx).and_then(|r| r.ok())
}

enum Tok {
    Text { text: SharedString, color: Hsla, bold: bool, scale: f32, hit: Option<Hit>, border: Option<Hsla> },
    Image { url: SharedUri, overlays: Vec<SharedUri>, aspect: Option<f32>, height: f32, bg: Option<Hsla>, hover: Option<HoverKind> },
    Break,
}

pub struct MessageElement {
    line: Rc<ChatLine>,
    index: usize,
    style: LineStyle,
    tag: Option<UserTag>,
    note: Option<String>,
    shared: Rc<LineShared>,
    on_hit: OnHit,
}

impl MessageElement {
    pub fn new(
        line: Rc<ChatLine>,
        index: usize,
        style: LineStyle,
        tag: Option<UserTag>,
        note: Option<String>,
        shared: Rc<LineShared>,
        on_hit: OnHit,
    ) -> Self {
        Self { line, index, style, tag, note, shared, on_hit }
    }

    fn style_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.style.theme_id.hash(&mut h);
        let bg = theme::surface();
        [bg.h, bg.s, bg.l].map(f32::to_bits).hash(&mut h);
        self.style.font_family.hash(&mut h);
        self.style.font_size.to_bits().hash(&mut h);
        self.style.line_height.to_bits().hash(&mut h);
        self.style.emote_height.to_bits().hash(&mut h);
        self.style.show_timestamps.hash(&mut h);
        self.style.animate.hash(&mut h);
        self.style.show_deleted.hash(&mut h);
        self.tag.map(|t| t as u8).hash(&mut h);
        self.style.mark_style.hash(&mut h);
        self.note.is_some().hash(&mut h);
        self.line.timed_out.hash(&mut h);
        self.line.msg.deleted.hash(&mut h);
        if let Some(g) = self.line.gift.borrow().as_ref() {
            g.recipients.len().hash(&mut h);
            g.expanded.hash(&mut h);
        }
        h.finish()
    }

    fn tokens(&self) -> Vec<Tok> {
        let line = &self.line;
        let s = &self.style;
        let dim = line.timed_out || line.msg.deleted;
        let fade = |c: Hsla| if dim { c.opacity(0.5) } else { c };
        let text_color = fade(theme::text().into());
        let mut toks = Vec::new();
        let text = |t: SharedString, color: Hsla| Tok::Text { text: t, color, bold: false, scale: 1.0, hit: None, border: None };

        if line.system {
            for f in &line.fragments {
                if let Fragment::Word(w) = f {
                    toks.push(Tok::Text { text: w.clone(), color: theme::text_dim().into(), bold: false, scale: 0.92, hit: None, border: None });
                }
            }
            return toks;
        }
        if let Some(sys) = &line.msg.system_text {
            for w in sys.split_whitespace() {
                toks.push(Tok::Text { text: w.to_string().into(), color: theme::text(), bold: true, scale: 1.0, hit: None, border: None });
            }
            toks.push(Tok::Break);
        }
        if let Some(g) = line.gift.borrow().as_ref() {
            let n = g.recipients.len();
            if n > 0 {
                let label = if g.expanded { "▾ Hide recipients".to_string() } else { format!("▸ Show {n} recipient{}", if n == 1 { "" } else { "s" }) };
                toks.push(Tok::Text { text: label.into(), color: theme::accent(), bold: true, scale: 0.9, hit: line.msg.gift_group.clone().map(Hit::ToggleGift), border: None });
                if g.expanded {
                    toks.push(Tok::Break);
                    for (i, r) in g.recipients.iter().enumerate() {
                        let sep = if i + 1 < n { "," } else { "" };
                        toks.push(Tok::Text { text: format!("{r}{sep}").into(), color: theme::text_muted(), bold: false, scale: 0.9, hit: None, border: None });
                    }
                }
                toks.push(Tok::Break);
            }
        }
        if let Some((name, body)) = &line.msg.reply_to {
            let reply = format!("↪ @{name}: {body}");
            let hit = line.msg.thread_id.as_ref().map(|_| Hit::Thread(self.index));
            for w in reply.split_whitespace().take(24) {
                toks.push(Tok::Text { text: w.to_string().into(), color: theme::text_dim().into(), bold: false, scale: 0.85, hit: hit.clone(), border: None });
            }
            toks.push(Tok::Break);
        }
        if line.msg.kind == MessageKind::UserNotice && line.msg.text.is_empty() {
            return toks;
        }
        if line.first_chat {
            toks.push(Tok::Text { text: "first time in the room · say hi".into(), color: theme::accent_ink(), bold: false, scale: 0.85, hit: None, border: None });
            toks.push(Tok::Break);
        }
        if s.show_timestamps {
            toks.push(Tok::Text { text: line.time.clone(), color: theme::text_dim().into(), bold: false, scale: 0.85, hit: None, border: None });
        }
        let badge_h = (s.font_size * 1.35).round();
        for b in &line.badges {
            let bg = b.background.as_ref().and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok()).map(|c| gpui::rgb(c).into());
            toks.push(Tok::Image { url: uri(&b.url), overlays: Vec::new(), aspect: Some(1.0), height: badge_h, bg, hover: Some(HoverKind::Badge(b.clone())) });
        }
        let msg = &line.msg;
        let name = if msg.display_name.to_lowercase() != msg.login && !msg.login.is_empty() {
            format!("{} ({})", msg.display_name, msg.login)
        } else {
            msg.display_name.clone()
        };
        let action = msg.kind == MessageKind::Action;
        if let Some(t) = self.tag.filter(|_| s.mark_style.label) {
            let tag_ink = if theme::is_light() { theme::readable_on(theme::tag_color(t), theme::bg(), 4.5) } else { theme::tag_color(t) };
            toks.push(Tok::Text {
                text: t.label().to_uppercase().into(),
                color: tag_ink,
                bold: true,
                scale: 0.75,
                hit: None,
                border: Some(theme::tag_color(t)),
            });
        }
        let name_color = match self.tag.filter(|_| s.mark_style.name_color) {
            Some(t) => theme::tag_color(t),
            None => line.name_color,
        };
        let mark_bg = if theme::is_light() { theme::bg() } else { theme::surface() };
        let name_color = theme::readable_on(name_color, mark_bg, 4.5);
        toks.push(Tok::Text {
            text: if action { name.into() } else { format!("{name}:").into() },
            color: fade(name_color),
            bold: true,
            scale: 1.0,
            hit: Some(Hit::Name { user_id: msg.user_id.clone(), login: msg.login.clone(), display_name: msg.display_name.clone(), channel: msg.channel.clone() }),
            border: self.tag.filter(|_| s.mark_style.name_border).map(|t| theme::tag_color(t).into()),
        });
        let body_color = if action { fade(theme::readable_on(line.name_color, mark_bg, 4.5)) } else { text_color };
        if msg.deleted && !s.show_deleted {
            toks.push(text("<message deleted>".into(), theme::text_dim().into()));
            return toks;
        }
        for f in &line.fragments {
            match f {
                Fragment::Word(w) => toks.push(text(w.clone(), body_color)),
                Fragment::Emote { emote, overlays } => {
                    let pick = |e: &EmoteRef| uri(if s.animate || !e.animated { &e.url } else { &e.url_static });
                    toks.push(Tok::Image {
                        url: pick(emote),
                        overlays: overlays.iter().map(pick).collect(),
                        aspect: emote.aspect,
                        height: s.emote_height,
                        bg: None,
                        hover: Some(HoverKind::Emote(emote.clone())),
                    });
                }
                Fragment::Mention(m) => {
                    let login = m.trim_start_matches('@').trim_end_matches([',', '.', ':', '!', '?']).to_lowercase();
                    toks.push(Tok::Text { text: m.clone(), color: body_color, bold: true, scale: 1.0, hit: Some(Hit::Mention { login, channel: msg.channel.clone() }), border: None });
                }
                Fragment::Link(u) => {
                    let target = if u.starts_with("http") { u.to_string() } else { format!("https://{u}") };
                    toks.push(Tok::Text { text: u.clone(), color: fade(theme::link()), bold: false, scale: 1.0, hit: Some(Hit::Link(target)), border: None });
                }
            }
        }
        toks
    }

    fn compute_layout(&self, width: Pixels, window: &mut Window, cx: &mut App) -> LineLayout {
        let s = &self.style;
        let pad_x = px(8.);
        let pad_y = px(2.);
        let line_h = px(s.line_height);
        let max_x = (width - pad_x).max(pad_x + px(40.));
        let base_font = gpui::font(if s.font_family.is_empty() { theme::ui_font() } else { s.font_family.clone() });
        let shape = |window: &mut Window, text: SharedString, color: Hsla, bold: bool, scale: f32| -> ShapedLine {
            let font = Font { weight: if bold { FontWeight::BOLD } else { FontWeight::NORMAL }, ..base_font.clone() };
            let run = TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: None };
            window.text_system().shape_line(text, px(s.font_size * scale), &[run], None)
        };
        let space = shape(window, " ".into(), theme::text().into(), false, 1.0).width;

        let mut items: Vec<Item> = Vec::new();
        let mut rows: Vec<(Pixels, Pixels)> = Vec::new();
        let mut provisional = false;
        let mut row: Vec<(Item, Pixels)> = Vec::new();
        let mut x = pad_x;
        let mut y = pad_y;

        let flush = |row: &mut Vec<(Item, Pixels)>, items: &mut Vec<Item>, rows: &mut Vec<(Pixels, Pixels)>, y: &mut Pixels| {
            if row.is_empty() {
                return;
            }
            let row_h = row.iter().map(|(_, h)| *h).fold(line_h, |a, b| a.max(b));
            for (mut item, h) in row.drain(..) {
                item.bounds.origin.y = *y + (row_h - h) / 2. + item.optical_y;
                item.row = rows.len();
                items.push(item);
            }
            rows.push((*y, *y + row_h));
            *y += row_h;
        };

        let room = max_x - pad_x;
        let mut toks: Vec<(Tok, bool)> = Vec::new();
        for tok in self.tokens() {
            match tok {
                Tok::Text { text, color, bold, scale, hit, border: None } if shape(window, text.clone(), color, bold, scale).width > room => {
                    let mut rest: &str = &text;
                    let mut glued = false;
                    while !rest.is_empty() {
                        let line = shape(window, SharedString::from(rest.to_string()), color, bold, scale);
                        let mut cut = if line.width <= room { rest.len() } else { line.closest_index_for_x(room) };
                        while cut > 0 && (line.x_for_index(cut) > room || !rest.is_char_boundary(cut)) {
                            cut -= 1;
                        }
                        if cut == 0 {
                            cut = rest.chars().next().map_or(rest.len(), char::len_utf8);
                        }
                        let (piece, after) = rest.split_at(cut);
                        toks.push((Tok::Text { text: piece.to_string().into(), color, bold, scale, hit: hit.clone(), border: None }, glued));
                        rest = after;
                        glued = true;
                    }
                }
                t => toks.push((t, false)),
            }
        }
        for (tok, glued) in toks {
            let (mut parts, w): (Vec<(Item, Pixels)>, Pixels) = match tok {
                Tok::Break => {
                    flush(&mut row, &mut items, &mut rows, &mut y);
                    x = pad_x;
                    continue;
                }
                Tok::Text { text, color, bold, scale, hit, border } => {
                    let line = shape(window, text, color, bold, scale);
                    let pad = if border.is_some() { px(4.) } else { px(0.) };
                    let w = line.width + pad * 2.;
                    let optical_y = text_optical_offset(&line);
                    let mut parts = Vec::new();
                    if let Some(c) = border {
                        parts.push((Item { bounds: Bounds::new(point(px(0.), px(0.)), size(w, line_h)), kind: ItemKind::Border(c), row: 0, optical_y }, line_h));
                    }
                    let lw = line.width;
                    parts.push((Item { bounds: Bounds::new(point(pad, px(0.)), size(lw, line_h)), kind: ItemKind::Text { line, hit, glued }, row: 0, optical_y }, line_h));
                    (parts, w)
                }
                Tok::Image { url, overlays, aspect, height, bg, hover } => {
                    let h = px(height);
                    let aspect = aspect.or_else(|| {
                        let img = loaded_image(&url, window, cx)?;
                        let sz = img.size(0);
                        Some(sz.width.0 as f32 / sz.height.0.max(1) as f32)
                    });
                    if aspect.is_none() {
                        provisional = true;
                    }
                    let w = h * aspect.unwrap_or(1.0);
                    let item = Item { bounds: Bounds::new(point(px(0.), px(0.)), size(w, h)), kind: ItemKind::Image { url, overlays, bg, hover }, row: 0, optical_y: px(0.) };
                    (vec![(item, h)], w)
                }
            };
            if x + w > max_x && !row.is_empty() {
                flush(&mut row, &mut items, &mut rows, &mut y);
                x = pad_x;
            }
            for (item, _) in parts.iter_mut() {
                item.bounds.origin.x += x;
            }
            row.extend(parts);
            x += w + space;
        }
        flush(&mut row, &mut items, &mut rows, &mut y);

        let name_hover = self.note.clone().and_then(|note| {
            items
                .iter()
                .find(|i| matches!(&i.kind, ItemKind::Text { hit: Some(Hit::Name { .. }), .. }))
                .map(|i| (i.bounds, HoverKind::Note(self.tag, note)))
        });

        items.shrink_to_fit();
        rows.shrink_to_fit();
        LineLayout {
            key: (f32::from(width).round() as i32, self.style_hash()),
            size: size(width, y + pad_y),
            items,
            rows,
            provisional,
            name_hover,
        }
    }

    fn layout_for(&self, width: Pixels, window: &mut Window, cx: &mut App) -> Rc<LineLayout> {
        let key = (f32::from(width).round() as i32, self.style_hash());
        if let Some(l) = self.line.layout.borrow().as_ref() {
            if l.key == key && !l.provisional {
                return l.clone();
            }
            if l.key == key && l.provisional {
                let ready = l.items.iter().all(|i| match &i.kind {
                    ItemKind::Image { url, .. } => loaded_image(url, window, cx).is_some(),
                    _ => true,
                });
                if !ready {
                    return l.clone();
                }
            }
        }
        let layout = Rc::new(self.compute_layout(width, window, cx));
        *self.line.layout.borrow_mut() = Some(layout.clone());
        layout
    }
}

pub struct Prepaint {
    layout: Rc<LineLayout>,
    hitbox: Hitbox,
}

impl Element for MessageElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, ()) {
        let line = self.line.clone();
        let this = MessageElement {
            line: self.line.clone(),
            index: self.index,
            style: self.style.clone(),
            tag: self.tag,
            note: self.note.clone(),
            shared: self.shared.clone(),
            on_hit: self.on_hit.clone(),
        };
        let mut style = Style::default();
        style.size.width = gpui::relative(1.).into();
        let id = window.request_measured_layout(style, move |known, available, window, cx| {
            let width = known.width.unwrap_or(match available.width {
                gpui::AvailableSpace::Definite(w) => w,
                _ => px(320.),
            });
            let _ = &line;
            this.layout_for(width, window, cx).size
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let layout = self.layout_for(bounds.size.width, window, cx);
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        Prepaint { layout, hitbox }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = prepaint.layout.clone();
        let origin = bounds.origin;
        let line = &self.line;

        let mut bg: Option<Hsla> = None;
        if self.style.alt_background && self.index % 2 == 1 {
            bg = Some(theme::alt_row().into());
        }
        if line.mentions_me && self.style.highlight_mentions {
            bg = Some(theme::mention_bg().into());
        }
        if let Some(h) = line.highlight {
            bg = Some(h);
        }
        let mark = self.tag.map(theme::tag_color);
        if let Some(c) = mark.filter(|_| self.style.mark_style.tint) {
            bg = Some(c.opacity(0.16));
        }
        if line.first_chat {
            bg = Some(Hsla::from(theme::accent()).opacity(0.08));
        }
        let notice = line.msg.highlighted || line.msg.kind == MessageKind::UserNotice;
        if notice && !line.system {
            bg = Some(theme::highlight_bg().into());
        }
        if let Some(bg) = bg {
            window.paint_quad(gpui::fill(bounds, bg));
        }
        if notice && !line.system {
            window.paint_quad(gpui::fill(Bounds::new(origin, size(px(2.), bounds.size.height)), theme::accent()));
        }
        if line.first_chat {
            window.paint_quad(gpui::fill(Bounds::new(origin, size(px(2.), bounds.size.height)), theme::accent()));
        }
        if let Some(c) = mark.filter(|_| self.style.mark_style.stripe) {
            window.paint_quad(gpui::fill(Bounds::new(origin, size(px(3.), bounds.size.height)), c));
        }

        if let Some((start, end)) = self.shared.selected_range().filter(|(s, e)| s.line <= self.index && self.index <= e.line) {
            let color = Hsla::from(theme::accent()).opacity(if theme::is_light() { 0.32 } else { 0.45 });
            for (ix, item) in layout.items.iter().enumerate() {
                let Some((from, to)) = clip(start, end, self.index, ix, item) else { continue };
                let mut right = item.bounds.left() + item_x(item, to);
                if to == item_len(item) && end > (SelPos { line: self.index, item: ix, offset: to }) {
                    let next = layout.items[ix + 1..].iter().find(|i| !matches!(i.kind, ItemKind::Border(_)));
                    if let Some(next) = next.filter(|n| n.row == item.row) {
                        right = next.bounds.left();
                    }
                }
                let (top, bottom) = layout.rows[item.row];
                let left = item.bounds.left() + item_x(item, from);
                window.paint_quad(gpui::fill(Bounds::from_corners(origin + point(left, top), origin + point(right, bottom)), color));
            }
        }

        let now_ms = epoch().elapsed().as_millis() as u64;
        let mut next_change: Option<u64> = None;
        let line_h = px(self.style.line_height);
        for item in &layout.items {
            let b = Bounds::new(origin + item.bounds.origin, item.bounds.size);
            match &item.kind {
                ItemKind::Border(c) => {
                    window.paint_quad(quad(b, px(4.), gpui::transparent_black(), px(1.), *c, Default::default()));
                }
                ItemKind::Text { line, .. } => {
                    line.paint(b.origin, line_h, gpui::TextAlign::Left, None, window, cx).ok();
                }
                ItemKind::Image { url, overlays, bg, .. } => {
                    if let Some(bg) = bg {
                        window.paint_quad(quad(b, px(2.), *bg, px(0.), gpui::transparent_black(), Default::default()));
                    }
                    for (i, u) in std::iter::once(url).chain(overlays.iter()).enumerate() {
                        let asset = crate::images::load(u, window, cx);
                        let Some(Ok(img)) = asset else { continue };
                        let (frame, wait) = frame_at(&img, now_ms);
                        if let Some(w) = wait {
                            next_change = Some(next_change.map_or(w, |n: u64| n.min(w)));
                        }
                        let dest = if i == 0 {
                            b
                        } else {
                            let sz = img.size(0);
                            let ow = b.size.height * (sz.width.0 as f32 / sz.height.0.max(1) as f32);
                            Bounds::new(point(b.center().x - ow / 2., b.origin.y), size(ow, b.size.height))
                        };
                        window.paint_image(dest, dest, Corners::default(), img, frame, false).ok();
                    }
                }
            }
        }

        if let Some(wait) = next_change {
            if self.style.animate && !self.shared.tick_pending.get() {
                self.shared.tick_pending.set(true);
                let shared = self.shared.clone();
                let view = window.current_view();
                let wait = Duration::from_millis(wait.clamp(1, 1000));
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(wait).await;
                        shared.tick_pending.set(false);
                        cx.update(|_, cx| cx.notify(view)).ok();
                    })
                    .detach();
            }
        }

        let hitbox = prepaint.hitbox.clone();
        let visible = window.content_mask().bounds;
        let clickable: Vec<(Bounds<Pixels>, Hit)> = layout
            .items
            .iter()
            .filter_map(|i| match &i.kind {
                ItemKind::Text { hit: Some(h), .. } => Some((Bounds::new(origin + i.bounds.origin, i.bounds.size), h.clone())),
                _ => None,
            })
            .collect();
        if let Some(mouse) = (hitbox.is_hovered(window) && visible.contains(&window.mouse_position())).then(|| window.mouse_position()) {
            if clickable.iter().any(|(b, _)| b.contains(&mouse)) {
                window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
            } else if layout.items.iter().any(|i| {
                matches!(i.kind, ItemKind::Text { .. }) && Bounds::new(origin + i.bounds.origin, i.bounds.size).contains(&mouse)
            }) {
                window.set_cursor_style(CursorStyle::IBeam, &hitbox);
            }
        }
        let on_hit = self.on_hit.clone();
        if !self.line.system {
            let hitbox = hitbox.clone();
            let on_hit = on_hit.clone();
            let index = self.index;
            window.on_mouse_event(move |e: &gpui::MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && e.button == MouseButton::Right && (hitbox.is_hovered(window) && visible.contains(&window.mouse_position())) {
                    on_hit(Hit::Menu(index, e.position), window, cx);
                }
            });
        }
        {
            let hitbox = hitbox.clone();
            let shared = self.shared.clone();
            let layout = layout.clone();
            let index = self.index;
            let view = window.current_view();
            let on_hit = on_hit.clone();
            let gift_toggle: Vec<(Bounds<Pixels>, Hit)> = clickable.iter().filter(|(_, h)| matches!(h, Hit::ToggleGift(_))).cloned().collect();
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !(hitbox.is_hovered(window) && visible.contains(&window.mouse_position())) {
                    return;
                }
                if e.click_count == 1 {
                    if let Some((_, hit)) = gift_toggle.iter().find(|(b, _)| b.contains(&e.position)) {
                        shared.clear_selection();
                        on_hit(hit.clone(), window, cx);
                        return;
                    }
                }
                let (item, offset) = position_at(&layout, e.position - origin);
                let at = |item: usize, offset: usize| SelPos { line: index, item, offset };
                let mut sel = shared.selection.borrow_mut();
                let span = |anchor: SelPos, head: SelPos, unit| Selection { anchor, head, dragging: true, unit, picked: (anchor, head) };
                *sel = Some(match e.click_count {
                    2 => {
                        let (first, last, len) = word_span(&layout, item);
                        span(at(first, 0), at(last, len), Unit::Word)
                    }
                    n if n >= 3 => {
                        let last = layout.items.len().saturating_sub(1);
                        span(at(0, 0), at(last, layout.items.last().map_or(0, item_len)), Unit::Message)
                    }
                    _ => match *sel {
                        Some(s) if e.modifiers.shift => Selection { head: at(item, offset), dragging: true, ..s },
                        _ => span(at(item, offset), at(item, offset), Unit::Char),
                    },
                });
                drop(sel);
                cx.notify(view);
            });
        }
        {
            let hitbox = hitbox.clone();
            let shared = self.shared.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || e.button != MouseButton::Left {
                    return;
                }
                if let Some(s) = shared.selection.borrow_mut().as_mut() {
                    s.dragging = false;
                }
                if shared.has_selection() || !(hitbox.is_hovered(window) && visible.contains(&window.mouse_position())) {
                    return;
                }
                if let Some((_, hit)) = clickable.iter().find(|(b, _)| b.contains(&e.position)).filter(|(_, h)| !matches!(h, Hit::ToggleGift(_))) {
                    on_hit(hit.clone(), window, cx);
                }
            });
        }
        let hovers: Vec<(Bounds<Pixels>, HoverKind, usize)> = layout
            .items
            .iter()
            .enumerate()
            .filter_map(|(ix, i)| match &i.kind {
                ItemKind::Image { hover: Some(h), .. } => Some((Bounds::new(origin + i.bounds.origin, i.bounds.size), h.clone(), ix)),
                _ => None,
            })
            .chain(layout.name_hover.iter().map(|(b, k)| (Bounds::new(origin + b.origin, b.size), k.clone(), usize::MAX)))
            .collect();
        let shared = self.shared.clone();
        let index = self.index;
        let view = window.current_view();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let over = hitbox.is_hovered(window) && visible.contains(&window.mouse_position());
            if over {
                let mut sel = shared.selection.borrow_mut();
                if let Some(s) = sel.as_mut().filter(|s| s.dragging) {
                    if e.pressed_button == Some(MouseButton::Left) {
                        let (item, offset) = position_at(&layout, e.position - origin);
                        let at = |item: usize, offset: usize| SelPos { line: index, item, offset };
                        let here = at(item, offset);
                        let (word_start, word_end) = match s.unit {
                            Unit::Char => (here, here),
                            Unit::Word => {
                                let (first, last, len) = word_span(&layout, item);
                                (at(first, 0), at(last, len))
                            }
                            Unit::Message => {
                                let last = layout.items.len().saturating_sub(1);
                                (at(0, 0), at(last, layout.items.last().map_or(0, item_len)))
                            }
                        };
                        let (anchor, head) = match s.unit {
                            Unit::Char => (s.anchor, here),
                            _ if here < s.picked.0 => (s.picked.1, word_start),
                            _ => (s.picked.0, word_end.max(s.picked.1)),
                        };
                        if s.head != head || s.anchor != anchor {
                            s.anchor = anchor;
                            s.head = head;
                            cx.notify(view);
                        }
                    } else {
                        s.dragging = false;
                    }
                }
            }
            let found = if over { hovers.iter().find(|(b, _, _)| b.contains(&e.position)) } else { None };
            let mut hover = shared.hover.borrow_mut();
            let changed = match (&*hover, found) {
                (Some(h), Some((_, _, ix))) => h.key != (index, *ix),
                (Some(h), None) => h.key.0 == index,
                (None, Some(_)) => true,
                (None, None) => false,
            };
            if changed {
                *hover = found.map(|(b, k, ix)| Hover {
                    kind: k.clone(),
                    position: point(b.center().x, b.origin.y),
                    key: (index, *ix),
                });
                drop(hover);
                cx.notify(view);
            }
        });
    }
}

fn frame_at(img: &gpui::RenderImage, now_ms: u64) -> (usize, Option<u64>) {
    let n = img.frame_count();
    if n <= 1 {
        return (0, None);
    }
    let delay = |i: usize| (Duration::from(img.delay(i)).as_millis() as u64).max(20);
    let total: u64 = (0..n).map(delay).sum();
    let mut t = now_ms % total.max(1);
    for i in 0..n {
        let d = delay(i);
        if t < d {
            return (i, Some(d - t));
        }
        t -= d;
    }
    (0, Some(delay(0)))
}

pub struct AnimatedImage {
    url: SharedUri,
    tick: Rc<Cell<bool>>,
    style: Style,
}

impl AnimatedImage {
    pub fn new(url: impl Into<String>, width: Pixels, height: Pixels, tick: Rc<Cell<bool>>) -> Self {
        let mut style = Style::default();
        style.size.width = width.into();
        style.size.height = height.into();
        style.flex_shrink = 0.;
        Self { url: uri(&url.into()), tick, style }
    }
}

impl Element for AnimatedImage {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(self.style.clone(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(Ok(img)) = crate::images::load(&self.url, window, cx) else { return };
        let (frame, wait) = frame_at(&img, epoch().elapsed().as_millis() as u64);
        let sz = img.size(frame);
        let (iw, ih) = (sz.width.0.max(1) as f32, sz.height.0.max(1) as f32);
        let scale = ((bounds.size.width / px(1.)) / iw).min((bounds.size.height / px(1.)) / ih);
        let dest = size(px(iw * scale), px(ih * scale));
        let dest = Bounds::new(point(bounds.center().x - dest.width / 2., bounds.center().y - dest.height / 2.), dest);
        window.paint_image(dest, dest, Corners::default(), img, frame, false).ok();
        if let Some(wait) = wait {
            if !self.tick.get() {
                self.tick.set(true);
                let tick = self.tick.clone();
                let view = window.current_view();
                let wait = Duration::from_millis(wait.clamp(1, 1000));
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(wait).await;
                        tick.set(false);
                        cx.update(|_, cx| cx.notify(view)).ok();
                    })
                    .detach();
            }
        }
    }
}
