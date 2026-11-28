use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyView, App, AvailableSpace, Bounds, Div, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, ParentElement, Pixels, Render,
    SharedString, Size, Stateful, Style, Styled, Window, div, prelude::*, px, size,
};
use unicode_segmentation::UnicodeSegmentation;

use super::Tooltip;

pub const NAME_MAX: usize = 20;

pub fn shorten(text: &str, max: usize) -> Cow<'_, str> {
    let max = max.max(1);
    if text.graphemes(true).nth(max).is_none() {
        return Cow::Borrowed(text);
    }
    let keep = text.grapheme_indices(true).nth(max - 1).map_or(text.len(), |(at, _)| at);
    Cow::Owned(format!("{}…", text[..keep].trim_end()))
}

pub fn shorten_name(name: &str) -> Cow<'_, str> {
    shorten(name, NAME_MAX)
}

pub fn fit_text(id: &'static str, text: impl Into<SharedString>, lines: usize) -> Stateful<Div> {
    let text: SharedString = text.into();
    fit(id, text.clone(), text, lines)
}

pub fn fit_name(id: &'static str, name: impl Into<SharedString>) -> Stateful<Div> {
    let full: SharedString = name.into();
    let shown = shown_name(&full);
    fit(id, shown, full, 1)
}

pub fn fit_text_as(id: &'static str, shown: impl Into<SharedString>, full: impl Into<SharedString>) -> Stateful<Div> {
    fit(id, shown.into(), full.into(), 1)
}

pub fn fit_name_quiet(name: impl Into<SharedString>) -> Div {
    let name: SharedString = name.into();
    let shown = shown_name(&name);
    one_line(shown, Rc::new(Cell::new(false)))
}

pub fn fit_quiet(text: impl Into<SharedString>) -> Div {
    one_line(text.into(), Rc::new(Cell::new(false)))
}

pub fn display_name(name: &str, size: f32) -> Stateful<Div> {
    let size = if size < 16. { size + 3. } else { size };
    fit_name("name", name.to_lowercase()).font_family(crate::theme::display_font()).font_weight(crate::theme::display_weight()).text_size(px(size))
}

fn shown_name(name: &SharedString) -> SharedString {
    match shorten_name(name) {
        Cow::Borrowed(_) => name.clone(),
        Cow::Owned(s) => s.into(),
    }
}

fn fit(id: &'static str, shown: SharedString, full: SharedString, lines: usize) -> Stateful<Div> {
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        full.hash(&mut h);
        h.finish() as usize
    };
    let shortened = shown != full;
    let cut = Rc::new(Cell::new(false));
    let base = if lines <= 1 {
        one_line(shown, cut.clone())
    } else {
        let clamped = shown.clone();
        div()
            .line_clamp(lines)
            .child(shown)
            .on_children_prepainted({
                let cut = cut.clone();
                move |bounds, window, _| {
                    let Some(room) = bounds.first().map(|b| b.size.width) else { return };
                    let style = window.text_style();
                    let size = style.font_size.to_pixels(window.rem_size());
                    let width = window.text_system().shape_line(clamped.clone(), size, &[style.to_run(clamped.len())], None).width;
                    cut.set(width > room * lines as f32 * 0.92 + px(0.5));
                }
            })
    };
    base.id((id, key)).tooltip(move |_, cx| if shortened || cut.get() { Tooltip::view(full.clone(), cx) } else { empty_tip(cx) })
}

fn one_line(text: SharedString, cut: Rc<Cell<bool>>) -> Div {
    div().overflow_hidden().whitespace_nowrap().child(OneLine { text: single_line(text), cut })
}

fn single_line(text: SharedString) -> SharedString {
    if text.contains(['\n', '\r']) { text.replace(['\n', '\r'], " ").into() } else { text }
}

fn empty_tip(cx: &mut App) -> AnyView {
    struct EmptyTip;
    impl Render for EmptyTip {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
        }
    }
    cx.new(|_| EmptyTip).into()
}

struct OneLine {
    text: SharedString,
    cut: Rc<Cell<bool>>,
}

impl IntoElement for OneLine {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for OneLine {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, ()) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style.line_height_in_pixels(window.rem_size());
        let run = style.to_run(self.text.len());
        let text = self.text.clone();
        let layout = window.request_measured_layout(Style::default(), move |known, available, window, _| {
            let natural = window.text_system().shape_line(text.clone(), font_size, std::slice::from_ref(&run), None).width.ceil();
            let width = match (known.width, available.width) {
                (Some(w), _) => w,
                (None, AvailableSpace::Definite(w)) => natural.min(w),
                _ => natural,
            };
            size(width, line_height)
        });
        (layout, ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {}

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style.line_height_in_pixels(window.rem_size());
        let system = window.text_system().clone();
        let full = system.shape_line(self.text.clone(), font_size, &[style.to_run(self.text.len())], None);
        if full.width <= bounds.size.width + px(1.) {
            self.cut.set(false);
            full.paint(bounds.origin, line_height, window, cx).ok();
            return;
        }
        self.cut.set(true);
        let dots: SharedString = "…".into();
        let room = bounds.size.width - system.shape_line(dots, font_size, &[style.to_run("…".len())], None).width;
        let ends: Vec<usize> = self.text.grapheme_indices(true).map(|(at, g)| at + g.len()).collect();
        let fitting = ends.partition_point(|&end| full.x_for_index(end) <= room);
        let head = self.text[..fitting.checked_sub(1).map_or(0, |i| ends[i])].trim_end();
        let shown: SharedString = format!("{head}…").into();
        system.shape_line(shown.clone(), font_size, &[style.to_run(shown.len())], None).paint(bounds.origin, line_height, window, cx).ok();
    }
}

pub fn wrapped(text: impl Into<SharedString>, cap: Pixels) -> impl IntoElement {
    Wrapped { text: text.into(), cap }
}

struct Wrapped {
    text: SharedString,
    cap: Pixels,
}

impl IntoElement for Wrapped {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Wrapped {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, ()) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style.line_height_in_pixels(window.rem_size());
        let run = style.to_run(self.text.len());
        let (text, cap) = (self.text.clone(), self.cap);
        let layout = window.request_measured_layout(Style::default(), move |known, available, window, _| {
            let shape = |wrap: Option<Pixels>, window: &Window| window.text_system().shape_text(text.clone(), font_size, std::slice::from_ref(&run), wrap, None).unwrap_or_default();
            let height = |lines: &[gpui::WrappedLine]| lines.iter().map(|l| l.size(line_height).height).fold(px(0.), |a, b| a + b);
            let one = shape(None, window);
            let natural = one.iter().map(|l| l.size(line_height).width).fold(px(0.), Pixels::max).ceil();
            let room = match available.width {
                AvailableSpace::Definite(w) => w.min(cap),
                _ => cap,
            };
            let width = known.width.unwrap_or(natural.min(room));
            if natural <= width {
                return size(width, height(&one));
            }
            Size { width, height: height(&shape(Some(width), window)) }
        });
        (layout, ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {}

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style.line_height_in_pixels(window.rem_size());
        let Ok(lines) = window.text_system().shape_text(self.text.clone(), font_size, &[style.to_run(self.text.len())], Some(bounds.size.width), None) else { return };
        let mut origin = bounds.origin;
        for line in &lines {
            line.paint(origin, line_height, style.text_align, Some(bounds), window, cx).ok();
            origin.y += line.size(line_height).height;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names_are_left_alone() {
        assert_eq!(shorten("lirik", 20), "lirik");
        assert_eq!(shorten("", 20), "");
    }

    #[test]
    fn exactly_the_limit_is_not_shortened() {
        let name = "a".repeat(NAME_MAX);
        assert_eq!(shorten_name(&name), name.as_str());
        assert!(matches!(shorten_name(&name), Cow::Borrowed(_)));
    }

    #[test]
    fn one_over_the_limit_ends_in_an_ellipsis_within_it() {
        let name = "a".repeat(NAME_MAX + 1);
        let short = shorten_name(&name);
        assert_eq!(short.graphemes(true).count(), NAME_MAX);
        assert_eq!(short, format!("{}…", "a".repeat(NAME_MAX - 1)));
    }

    #[test]
    fn counts_characters_not_bytes() {
        assert_eq!(shorten("ワンダーランド", 7), "ワンダーランド");
        assert_eq!(shorten("ワンダーランド", 6), "ワンダーラ…");
        assert_eq!(shorten("e\u{301}e\u{301}e\u{301}e\u{301}", 3), "e\u{301}e\u{301}…");
    }

    #[test]
    fn emoji_are_not_split() {
        let family = "👨\u{200d}👩\u{200d}👧\u{200d}👦";
        assert_eq!(family.graphemes(true).count(), 1);
        let name = format!("{family}{family}{family}");
        assert_eq!(shorten(&name, 3), name.as_str());
        assert_eq!(shorten(&name, 2), format!("{family}…"));
        assert_eq!(shorten("🇯🇵🇯🇵🇯🇵", 2), "🇯🇵…");
    }

    #[test]
    fn a_space_before_the_cut_does_not_hang_off_the_ellipsis() {
        assert_eq!(shorten("hello world and more", 7), "hello…");
    }

    #[test]
    fn a_limit_of_nothing_still_shows_something() {
        assert_eq!(shorten("abc", 0), "…");
        assert_eq!(shorten("a", 0), "a");
    }
}
