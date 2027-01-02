use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};

use crate::emote_store::{EmoteIndex, EmoteRef, EmoteStore, EmoteStoreEvent};
use twitch::emotes::Provider;
use crate::state::AppState;
use crate::theme;
use crate::widgets::input::{InputEvent, TextInput, text_field};
use crate::widgets::{ImageTooltip, icon_button, tabs};

const PER_ROW: usize = 8;
const CELL: f32 = 38.0;

#[derive(Clone, Debug)]
pub enum PickerEvent {
    Pick(String),
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Favorites,
    Channel,
    Twitch,
    Global,
}

enum Row {
    Header(SharedString),
    Emotes(Vec<EmoteRef>),
}

pub struct EmotePicker {
    room_id: Option<String>,
    search: Entity<TextInput>,
    tab: Tab,
    rows: Vec<Row>,
    scroll: UniformListScrollHandle,
    unusable: std::collections::HashSet<(Provider, String)>,
    tick: std::rc::Rc<std::cell::Cell<bool>>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<PickerEvent> for EmotePicker {}

impl Focusable for EmotePicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl EmotePicker {
    pub fn new(room_id: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search emotes", cx));
        let store = EmoteStore::global(cx);
        let subs = vec![
            cx.subscribe_in(&search, window, |this: &mut EmotePicker, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::Changed => this.rebuild(cx),
                InputEvent::Escape => cx.emit(PickerEvent::Close),
                InputEvent::Submit => {
                    let first = this.rows.iter().find_map(|r| match r {
                        Row::Emotes(e) => e.first().cloned(),
                        _ => None,
                    });
                    if let Some(e) = first {
                        cx.emit(PickerEvent::Pick(e.name.clone()));
                    }
                }
                _ => {}
            }),
            cx.subscribe(&store, |this: &mut EmotePicker, _, _: &EmoteStoreEvent, cx| this.rebuild(cx)),
            cx.subscribe(&AppState::global(cx), |this: &mut EmotePicker, _, ev: &crate::state::StateEvent, cx| {
                if *ev == crate::state::StateEvent::SettingsChanged {
                    this.rebuild(cx);
                }
            }),
        ];
        let has_favorites = !AppState::global(cx).read(cx).settings.chat.favorite_emotes.is_empty();
        let mut picker = Self {
            room_id,
            search,
            tab: if has_favorites { Tab::Favorites } else { Tab::Channel },
            rows: Vec::new(),
            unusable: Default::default(),
            tick: Default::default(),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subs: subs,
        };
        picker.rebuild(cx);
        picker
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let settings = AppState::global(cx).read(cx).settings.chat.clone();
        let store = EmoteStore::global(cx);
        let store = store.read(cx);
        let query = self.search.read(cx).text().trim().to_lowercase();
        let mut rows = Vec::new();
        let section = |rows: &mut Vec<Row>, title: &str, list: Vec<EmoteRef>| {
            if list.is_empty() {
                return;
            }
            rows.push(Row::Header(format!("{title} ({})", list.len()).into()));
            for chunk in list.chunks(PER_ROW) {
                rows.push(Row::Emotes(chunk.to_vec()));
            }
        };
        let favorites = settings.favorite_emotes.clone();
        self.unusable = favorites
            .iter()
            .filter(|f| !store.usable_in(self.room_id.as_deref(), f, &settings))
            .map(|f| (f.provider, f.id.clone()))
            .collect();
        if !query.is_empty() {
            let mut results: Vec<EmoteRef> = store
                .all_for_room(self.room_id.as_deref(), &settings)
                .into_iter()
                .filter(|e| e.name.to_lowercase().contains(&query))
                .collect();
            results.sort_by_key(|e| (!e.name.to_lowercase().starts_with(&query), e.name.len()));
            section(&mut rows, "Results", results);
        } else {
            let show_unlisted = settings.show_unlisted_7tv;
            let sorted = |idx: &EmoteIndex| idx.list.iter().filter(|e| show_unlisted || !e.unlisted).cloned().collect::<Vec<_>>();
            match self.tab {
                Tab::Favorites => {
                    if favorites.is_empty() {
                        rows.push(Row::Header("Right-click any emote to add it here".into()));
                    }
                    for provider in [Provider::SevenTv, Provider::Bttv, Provider::Ffz, Provider::Twitch] {
                        let list: Vec<EmoteRef> = favorites.iter().filter(|e| e.provider == provider).cloned().map(std::sync::Arc::new).collect();
                        section(&mut rows, provider.label(), list);
                    }
                }
                Tab::Channel => {
                    if let Some(ch) = self.room_id.as_ref().and_then(|r| store.channels.get(r)) {
                        if settings.seventv_emotes {
                            section(&mut rows, "7TV", sorted(&ch.seventv));
                        }
                        if settings.bttv_emotes {
                            section(&mut rows, "BetterTTV", sorted(&ch.bttv));
                        }
                        if settings.ffz_emotes {
                            section(&mut rows, "FrankerFaceZ", sorted(&ch.ffz));
                        }
                        let room = self.room_id.clone().unwrap_or_default();
                        let subs: Vec<EmoteRef> = store
                            .user_twitch
                            .list
                            .iter()
                            .filter(|e| e.owner.as_deref() == Some(room.as_str()))
                            .cloned()
                            .collect();
                        section(&mut rows, "Twitch subscriber", subs);
                    }
                }
                Tab::Twitch => {
                    let mine: Vec<EmoteRef> = store
                        .user_twitch
                        .list
                        .iter()
                        .filter(|e| e.owner.as_deref() != Some("0") && e.owner.is_some())
                        .cloned()
                        .collect();
                    section(&mut rows, "Your Twitch emotes", mine);
                    section(&mut rows, "Twitch global", sorted(&store.global_twitch));
                }
                Tab::Global => {
                    if settings.seventv_emotes {
                        section(&mut rows, "7TV global", sorted(&store.global_7tv));
                    }
                    if settings.bttv_emotes {
                        section(&mut rows, "BetterTTV global", sorted(&store.global_bttv));
                    }
                    if settings.ffz_emotes {
                        section(&mut rows, "FrankerFaceZ global", sorted(&store.global_ffz));
                    }
                }
            }
        }
        self.rows = rows;
        cx.notify();
    }
}

impl Render for EmotePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row_count = self.rows.len();
        let this = cx.entity();
        let tick = self.tick.clone();
        let favorites = AppState::global(cx).read(cx).settings.chat.favorite_emotes.clone();
        let unusable_all = std::rc::Rc::new(self.unusable.clone());
        let grid = uniform_list("emote-grid", row_count, move |range, _window, cx| {
            let picker = this.read(cx);
            range
                .map(|ix| match &picker.rows[ix] {
                    Row::Header(t) => div()
                        .h(px(CELL))
                        .flex()
                        .items_end()
                        .pb_1()
                        .px_1()
                        .text_size(px(theme::text::MD))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::text_dim())
                        .child(t.clone())
                        .into_any_element(),
                    Row::Emotes(emotes) => {
                        let picker_unusable = unusable_all.clone();
                        div()
                        .h(px(CELL))
                        .flex()
                        .children(emotes.iter().enumerate().map(|(i, e)| {
                            let name = e.name.clone();
                            let picker = this.clone();
                            let (large, title, sub) = (
                                e.clone(),
                                e.name.clone(),
                                EmoteStore::provider_label(e.provider, e.scope),
                            );
                            let fav = favorites.iter().any(|f| f.provider == e.provider && f.id == e.id);
                            let usable = !picker_unusable.contains(&(e.provider, e.id.clone()));
                            let emote = e.clone();
                            div()
                                .id(ix * PER_ROW + i)
                                .relative()
                                .size(px(CELL))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(theme::radius_sm())
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::hover()))
                                .child(super::line_element::AnimatedImage::new(e.url.clone(), px(CELL - 4.), px(28.), tick.clone()))
                                .when(fav, |d| {
                                    d.child(div().absolute().top_0().right_0().child(crate::widgets::icon("star").size(px(9.)).text_color(theme::readable_on(theme::marker(), theme::surface_2(), 3.))))
                                })
                                .when(!usable, |d| d.opacity(0.3).cursor_default())
                                .tooltip(move |window, cx| {
                                    let sub = if usable {
                                        format!("{sub} · right-click to {}", if fav { "unfavorite" } else { "favorite" })
                                    } else {
                                        format!("{sub} · not available in this chat · right-click to unfavorite")
                                    };
                                    let url = super::view::emote_url(&large, 112. * window.scale_factor());
                                    ImageTooltip::view(url, title.clone(), sub, px(112.), cx)
                                })
                                .on_mouse_down(gpui::MouseButton::Right, move |_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| {
                                    let app = AppState::global(cx);
                                    app.update(cx, |s, cx| s.toggle_favorite_emote(&emote, cx));
                                })
                                .on_click(move |_, _, cx| {
                                    if usable {
                                        picker.update(cx, |_, cx| cx.emit(PickerEvent::Pick(name.clone())));
                                    }
                                })
                        }))
                        .into_any_element()
                    }
                })
                .collect()
        })
        .track_scroll(&self.scroll)
        .h(px(300.));

        let tab = self.tab;
        div()
            .id("emote-picker")
            .track_focus(&self.focus)
            .occlude()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(theme::radius_md())
            .bg(theme::surface_2())
            .shadow(theme::popover_shadow())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(text_field(&self.search, window, cx).flex_1())
                    .child(icon_button("close-picker", "x", cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Close)))),
            )
            .child(tabs(
                "picker-tabs",
                vec![(Tab::Favorites, "★ Favorites".into()), (Tab::Channel, "Channel".into()), (Tab::Twitch, "Twitch".into()), (Tab::Global, "Global".into())],
                tab,
                {
                    let this = cx.entity();
                    move |t, _, cx| {
                        this.update(cx, |p, cx| {
                            p.tab = t;
                            p.rebuild(cx);
                        })
                    }
                },
                window,
                cx,
            ))
            .child(if row_count == 0 {
                div()
                    .h(px(300.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(theme::text::LG))
                    .text_color(theme::text_dim())
                    .child("No emotes")
                    .into_any_element()
            } else {
                grid.into_any_element()
            })
    }
}
