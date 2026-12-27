use gpui::{
    AppContext, AsyncApp, Context, Entity, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, div,
    prelude::*, px,
};
use twitch::gql::{Game, StreamCard};

use super::cards::{self, StreamerMenu, category_card, stream_card};
use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::runtime;
use crate::search::{self, LoadPhase, SearchOutcome, SearchStatus};
use crate::state::AppState;
use crate::theme;
use crate::userdata::HistoryKind;
use crate::widgets::input::{InputEvent, TextInput, text_field};
use crate::widgets::{self, ButtonStyle, button};

pub fn watch_info(s: &StreamCard) -> WatchInfo {
    WatchInfo {
        kind: HistoryKind::Stream,
        id: s.login.clone(),
        channel_login: s.login.clone(),
        channel_name: s.display_name.clone(),
        channel_id: None,
        title: s.title.clone(),
        game: s.game.clone(),
        thumbnail: s.thumbnail.clone(),
        start: 0.0,
    }
}

fn stream_menu(pos: gpui::Point<gpui::Pixels>, s: &StreamCard) -> StreamerMenu {
    StreamerMenu {
        position: pos,
        login: s.login.clone(),
        name: s.display_name.clone(),
        live: Some(watch_info(s)),
        user_id: None,
    }
}

type MenuCallback = std::rc::Rc<dyn Fn(StreamerMenu, &mut gpui::App)>;

fn stream_grid(
    id: &'static str,
    streams: &[StreamCard],
    on_menu: impl Fn(StreamerMenu, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let on_menu: MenuCallback = std::rc::Rc::new(on_menu);
    div().id(id).flex().flex_wrap().gap_5().children(streams.iter().enumerate().map(|(i, s)| {
        let card_s = s.clone();
        let on_menu = on_menu.clone();
        stream_card(("stream", i), watch_info(s), s.viewers, widgets::uptime(&s.started_at)).on_mouse_down(
            MouseButton::Right,
            move |ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                on_menu(stream_menu(ev.position, &card_s), cx);
            },
        )
    }))
}

#[derive(Clone, Copy, PartialEq)]
enum BrowseView {
    Live,
    Categories,
}

pub struct BrowsePage {
    app_state: Entity<AppState>,
    view: BrowseView,
    games: Vec<Game>,
    games_loading: bool,
    games_error: bool,
    search: Entity<TextInput>,
    found: Vec<Game>,
    search_status: SearchStatus,
    search_query: String,
    search_task: Option<Task<()>>,
    menu: Option<StreamerMenu>,
    _search_sub: Subscription,
}

impl BrowsePage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let app_state = AppState::global(cx);
        cx.observe(&app_state, |_, _, cx| cx.notify()).detach();
        let search = cx.new(|cx| TextInput::new("find a category…", cx));
        let sub = cx.subscribe(&search, |this: &mut BrowsePage, input, ev: &InputEvent, cx| {
            if let InputEvent::Changed = ev {
                let q = input.read(cx).text().trim().to_string();
                this.search_categories(q, cx);
            }
        });
        Self {
            app_state,
            view: BrowseView::Live,
            games: Vec::new(),
            games_loading: false,
            games_error: false,
            search,
            found: Vec::new(),
            search_status: SearchStatus::Idle,
            search_query: String::new(),
            search_task: None,
            menu: None,
            _search_sub: sub,
        }
    }

    fn show(&mut self, view: BrowseView, cx: &mut Context<Self>) {
        self.view = view;
        if view == BrowseView::Categories && self.games.is_empty() {
            self.load_games(cx);
        }
        cx.notify();
    }

    fn load_games(&mut self, cx: &mut Context<Self>) {
        self.games_loading = true;
        self.games_error = false;
        cx.notify();
        cx.spawn(async move |this: WeakEntity<BrowsePage>, cx: &mut AsyncApp| {
            let games = runtime::spawn(async move { twitch::gql::top_games(&runtime::http(), 100).await }).await;
            this.update(cx, |this, cx| {
                this.games_loading = false;
                match games {
                    Ok(g) => {
                        this.games = g;
                        this.games_error = false;
                    }
                    Err(e) => {
                        log::warn!("category directory: {e:#}");
                        this.games_error = true;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn search_categories(&mut self, q: String, cx: &mut Context<Self>) {
        self.found.clear();
        let q = q.trim().to_lowercase();
        self.search_query = q.clone();
        if q.is_empty() {
            self.search_status = SearchStatus::Idle;
            self.search_task = None;
            cx.notify();
            return;
        }
        let helix = self.app_state.read(cx).helix.clone();
        if helix.is_none() {
            self.search_status = SearchStatus::NeedsSignIn;
            self.search_task = None;
            cx.notify();
            return;
        }
        self.search_status = SearchStatus::Loading;
        cx.notify();
        self.search_task = Some(cx.spawn(async move |this: WeakEntity<BrowsePage>, cx: &mut AsyncApp| {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let outcome = runtime::spawn(async move { search::search_categories(helix, q).await }).await;
            let status = SearchStatus::of(&outcome);
            let found: Vec<Game> = match outcome {
                SearchOutcome::Results(list) => list,
                SearchOutcome::NeedsSignIn | SearchOutcome::Failed => Vec::new(),
            };
            this.update(cx, |this, cx| {
                this.search_status = status;
                this.found = found;
                cx.notify();
            })
            .ok();
        }));
    }

    fn categories(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let q = self.search.read(cx).text().trim().to_lowercase();
        let list = search::merge_categories(&self.games, &self.found, &q);
        let phase = search::load_phase(!self.games.is_empty(), self.games_loading, self.games_error);
        let load_failed = phase == LoadPhase::Failed;
        let search_failed = !q.is_empty() && self.search_status == SearchStatus::Failed;
        let note = match phase {
            LoadPhase::Loading => Some("checking what's on…".to_string()),
            LoadPhase::Failed => Some("couldn't load categories. check your connection and try again.".to_string()),
            LoadPhase::Empty => Some("no categories to show right now.".to_string()),
            LoadPhase::Ready if !q.is_empty() => match self.search_status {
                SearchStatus::Loading if list.is_empty() => Some("looking…".to_string()),
                SearchStatus::Failed => search::category_notice(SearchStatus::Failed, &q),
                SearchStatus::NeedsSignIn => search::category_notice(SearchStatus::NeedsSignIn, &q),
                SearchStatus::Empty if list.is_empty() => search::category_notice(SearchStatus::Empty, &self.search_query),
                _ => None,
            },
            LoadPhase::Ready => None,
        };
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .w(px(cards::fit_column(360.)))
                    .px_3()
                    .h(px(34.))
                    .border(theme::border_px())
                    .border_color(theme::border())
                    .bg(theme::surface())
                    .child(widgets::icon("search").size(px(13.)).text_color(theme::text_dim()))
                    .child(text_field(&self.search, window, cx).flex_1().h(px(28.)).font_family(theme::mono_font()).text_size(px(12.5))),
            )
            .when_some(note, |d, n| {
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_h(px(24.))
                    .child(widgets::mono(12.).text_color(theme::text_dim()).child(n));
                if load_failed {
                    row = row.child(widgets::button("categories-load-retry", "try again", ButtonStyle::Secondary, cx.listener(|this, _, _, cx| {
                        this.load_games(cx);
                    })));
                } else if search_failed {
                    row = row.child(widgets::button("categories-search-retry", "try again", ButtonStyle::Secondary, cx.listener(|this, _, _, cx| {
                        let q = this.search.read(cx).text().trim().to_string();
                        this.search_categories(q, cx);
                    })));
                }
                d.child(row)
            })
            .child(div().id("category-directory").flex().flex_wrap().gap_5().children(
                list.into_iter().enumerate().map(|(i, g)| category_card(("dir-game", i), g.name, g.box_art, g.viewers)),
            ))
    }
}

impl Render for BrowsePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.app_state.read(cx);
        let streams = state.popular.clone();
        let games = state.top_games.clone();
        let popular_loading = state.popular_loading;
        let popular_error = state.popular_error;
        let app_state = self.app_state.clone();
        let this = cx.entity();
        let switch = widgets::tabs(
            "browse-view",
            vec![(BrowseView::Live, "live now".into()), (BrowseView::Categories, "categories".into())],
            self.view,
            move |v, _, cx| this.update(cx, |p, cx| p.show(v, cx)),
        );
        let body = if self.view == BrowseView::Categories {
            let games_count = self.games.len();
            let subtitle = match search::load_phase(games_count > 0, self.games_loading, self.games_error) {
                LoadPhase::Ready => format!("{games_count} top categories"),
                LoadPhase::Loading => "loading…".to_string(),
                LoadPhase::Failed => "couldn't load categories".to_string(),
                LoadPhase::Empty => "no categories yet".to_string(),
            };
            cards::content()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .pb_8()
                        .border_b(theme::border_px())
                        .border_color(theme::border())
                        .child(widgets::display_text("Categories", cards::heading_size(46.)).text_color(theme::text()))
                        .child(widgets::mono(12.5).text_color(theme::text_muted()).child(subtitle))
                        .child(div().flex().pt_2().child(switch)),
                )
                .child(self.categories(window, cx))
        } else {
            let page = cx.entity();
            let phase = search::load_phase(!streams.is_empty(), popular_loading, popular_error);
            editorial(&streams, &games, phase, app_state, switch, move |m, cx| {
                page.update(cx, |p, cx| {
                    p.menu = Some(m);
                    cx.notify();
                });
            })
        };
        let page = cx.entity();
        let menu = self.menu.clone().map(|m| {
            cards::render_streamer_menu(
                "browse-streamer-menu",
                m,
                move |cx| {
                    page.update(cx, |p, cx| {
                        p.menu = None;
                        cx.notify();
                    });
                },
                cx,
            )
        });
        cards::page("browse-page", body).children(menu)
    }
}

pub struct CategoryPage {
    pub name: String,
    sort: String,
    game: Option<Game>,
    streams: Vec<StreamCard>,
    error: Option<String>,
    loading: bool,
    menu: Option<StreamerMenu>,
}

impl CategoryPage {
    pub fn new(name: &str, cx: &mut Context<Self>) -> Self {
        let sort = AppState::global(cx).read(cx).settings.browse.category_sort.clone();
        let mut page = Self { name: name.to_string(), sort, game: None, streams: Vec::new(), error: None, loading: true, menu: None };
        page.load(cx);
        page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let name = self.name.clone();
        let sort = self.sort.clone();
        self.loading = true;
        cx.spawn(async move |this: WeakEntity<CategoryPage>, cx: &mut AsyncApp| {
            let random = sort == "RANDOM";
            let result = runtime::spawn(async move {
                let (count, order) = if random { (100, "VIEWER_COUNT") } else { (60, sort.as_str()) };
                twitch::gql::game_streams(&runtime::http(), &name, count, Some(order)).await
            })
            .await
            .map(|(g, mut s)| {
                if random {
                    use rand::seq::SliceRandom;
                    s.shuffle(&mut rand::rng());
                }
                (g, s)
            });
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((g, s)) => {
                        this.game = Some(g);
                        this.streams = s;
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for CategoryPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = cards::content();
        let header = div()
            .flex()
            .flex_wrap()
            .items_end()
            .gap_4()
            .when_some(self.game.as_ref(), |d, g| {
                d.child(
                    div()
                        .w(px(96.))
                        .h(px(128.))
                        .flex_none()
                        .rounded(theme::radius_thumb())
                        .overflow_hidden()
                        .border(theme::border_px())
                        .border_color(theme::border())
                        .child(widgets::framed_img(g.box_art.clone(), theme::radius_thumb(), theme::border_w())),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(cards::fit_column(200.)))
                    .gap_2()
                    .child(widgets::page_title(self.name.clone()))
                    .when_some(self.game.as_ref(), |d, g| {
                        let figures = format!("{} rooms open · {} people hanging out", self.streams.len(), widgets::format_count(g.viewers));
                        d.child(widgets::mono(12.).min_h(px(22.)).text_color(theme::text_muted()).child(figures))
                    }),
            )
            .child({
                let this = cx.entity();
                widgets::Select::new(
                    "category-sort",
                    vec![
                        ("VIEWER_COUNT".into(), "Viewers: high to low".into()),
                        ("VIEWER_COUNT_ASC".into(), "Viewers: low to high".into()),
                        ("RECENT".into(), "Recently started".into()),
                        ("RANDOM".into(), "Random".into()),
                    ],
                    self.sort.clone(),
                    move |v, _, cx| {
                        this.update(cx, |p, cx| {
                            p.sort = v.to_string();
                            p.load(cx);
                        });
                        AppState::global(cx).update(cx, |s, cx| s.update_settings(cx, |st| st.browse.category_sort = v.to_string()));
                    },
                )
                .width(px(210.))
            })
            .child(widgets::icon_button("refresh-cat", "refresh", cx.listener(|this, _, _, cx| {
                this.load(cx);
                crate::images::refresh_live_previews(cx);
            })));
        body = body.child(header);
        body = if let Some(e) = &self.error {
            body.child(widgets::empty_state(e.clone()))
        } else if self.loading && self.streams.is_empty() {
            body.child(widgets::empty_state("Loading…"))
        } else if self.streams.is_empty() {
            body.child(widgets::empty_state("No live streams in this category."))
        } else {
            let page = cx.entity();
            body.child(stream_grid("category-grid", &self.streams, move |m, cx| {
                page.update(cx, |p, cx| {
                    p.menu = Some(m);
                    cx.notify();
                });
            }))
        };
        let page = cx.entity();
        let menu = self.menu.clone().map(|m| {
            cards::render_streamer_menu(
                "category-streamer-menu",
                m,
                move |cx| {
                    page.update(cx, |p, cx| {
                        p.menu = None;
                        cx.notify();
                    });
                },
                cx,
            )
        });
        cards::page("category-page", body).children(menu)
    }
}

fn editorial(
    streams: &[StreamCard],
    games: &[Game],
    phase: LoadPhase,
    app_state: Entity<AppState>,
    switch: gpui::Stateful<gpui::Div>,
    on_menu: impl Fn(StreamerMenu, &mut gpui::App) + 'static,
) -> gpui::Div {
    let on_menu: MenuCallback = std::rc::Rc::new(on_menu);
    let total: u64 = streams.iter().map(|s| s.viewers).sum();
    let retry_state = app_state.clone();
    let subtitle = match phase {
        LoadPhase::Ready => format!("{} live streams · {} viewers", streams.len(), widgets::format_count(total)),
        LoadPhase::Loading => "loading…".to_string(),
        LoadPhase::Failed => "couldn't load live streams".to_string(),
        LoadPhase::Empty => "nothing live right now".to_string(),
    };
    let mut body = cards::content().child(
        div()
            .flex()
            .items_end()
            .gap_6()
            .pb_8()
            .border_b(theme::border_px())
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap_3()
                    .child(widgets::display_text("Browse", cards::heading_size(46.)).text_color(theme::text()))
                    .child(widgets::mono(12.5).text_color(theme::text_muted()).child(subtitle))
                    .child(div().flex().pt_2().child(switch)),
            )
            .child(div().flex_1())
            .child(
                widgets::mono(12.)
                    .id("refresh-browse")
                    .cursor_pointer()
                    .text_color(theme::text_muted())
                    .hover(|s| s.text_color(theme::text()))
                    .child("↻ refresh")
                    .on_click(move |_, _, cx| {
                        app_state.update(cx, |s, cx| s.refresh_popular(cx));
                        crate::images::refresh_live_previews(cx);
                    }),
            ),
    );
    if streams.is_empty() {
        if phase == LoadPhase::Failed {
            return body.child(
                widgets::empty_state("Couldn't load live streams. Check your connection and try again.").child(
                    widgets::button("browse-load-retry", "try again", ButtonStyle::Primary, move |_, _, cx| {
                        retry_state.update(cx, |s, cx| s.refresh_popular(cx));
                        crate::images::refresh_live_previews(cx);
                    }),
                ),
            );
        }
        if phase == LoadPhase::Empty {
            return body.child(widgets::empty_state("Nothing live right now. Try refreshing in a moment."));
        }
        return body;
    }

    let top = &streams[0];
    let info = watch_info(top);
    let watch = info.clone();
    let profile = top.login.clone();
    let game = top.game.clone();
    let hero_s = top.clone();
    let hero_menu = on_menu.clone();
    let plate_w = cards::fit_column(460.);
    body = body.child(
        div()
            .flex()
            .flex_wrap()
            .gap_10()
            .child(
                div()
                    .id("hero")
                    .relative()
                    .flex_none()
                    .w(px(plate_w))
                    .h(px(plate_w * 9. / 16.))
                    .rounded(theme::radius_md())
                    .overflow_hidden()
                    .border(theme::border_px())
                    .border_color(theme::border())
                    .cursor_pointer()
                    .child(widgets::framed_img(top.thumbnail.replace("440x248", "1280x720"), theme::radius_md(), theme::border_w()))
                    .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        hero_menu(stream_menu(ev.position, &hero_s), cx);
                    })
                    .map(|d| nav::middle_click_new_tab(d, info.clone()))
                    .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(info.clone()))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(cards::fit_column(270.)))
                    .gap_4()
                    .child(widgets::section_title("featured"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(6.)).rounded_full().bg(theme::live()))
                            .child(widgets::mono(11.).text_color(theme::text_muted()).child(format!("LIVE · {} · {}", widgets::format_count(top.viewers), widgets::uptime(&top.started_at)))),
                    )
                    .child(widgets::display_name(&top.display_name, 40.).text_color(theme::text()))
                    .child(widgets::fit_text("hero-title", top.title.clone(), 3).font_family(theme::mono_font()).text_size(px(13.)).line_height(px(20.)).text_color(theme::text_muted()))
                    .child(
                        widgets::mono(12.)
                            .id("hero-game")
                            .cursor_pointer()
                            .text_color(theme::text_dim())
                            .hover(|s| s.text_color(theme::text()))
                            .child(format!("in {} →", game.to_lowercase()))
                            .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Category(game.clone()))),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_5()
                            .child(button("hero-watch", "watch now", ButtonStyle::Primary, move |_, _, cx| nav::navigate(cx, NavRequest::Watch(watch.clone()))))
                            .child(
                                widgets::mono(12.5)
                                    .id("hero-profile")
                                    .cursor_pointer()
                                    .text_color(theme::text_muted())
                                    .hover(|s| s.text_color(theme::text()).underline())
                                    .child("channel")
                                    .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Profile(profile.clone()))),
                            ),
                    ),
            ),
    );

    let next: Vec<&StreamCard> = streams.iter().skip(1).take(8).collect();
    let roomy = cards::column_width() >= 600.;
    body = body.child(
        div()
            .flex()
            .flex_col()
            .child(div().pb_3().child(widgets::section_title("drop in next")))
            .children(next.into_iter().enumerate().map(|(i, s)| {
                let info = watch_info(s);
                let row_s = s.clone();
                let row_menu = on_menu.clone();
                div()
                    .id(("next", i))
                    .flex()
                    .items_center()
                    .gap(px(if roomy { 20. } else { 12. }))
                    .py_3()
                    .border_b(theme::border_px())
                    .border_color(theme::border())
                    .cursor_pointer()
                    .group("next-row")
                    .hover(|st| st.bg(theme::surface_2()))
                    .child(widgets::mono(11.).w(px(22.)).flex_none().text_color(theme::text_dim()).child(format!("{:02}", i + 2)))
                    .child(
                        div()
                            .w(px(112.))
                            .h(px(63.))
                            .flex_none()
                            .rounded(theme::radius_sm())
                            .overflow_hidden()
                            .border(theme::border_px())
                            .border_color(theme::border())
                            .group_hover("next-row", |st| st.border_color(theme::text()))
                            .child(widgets::framed_img(s.thumbnail.clone(), theme::radius_sm(), theme::border_w())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(widgets::display_name(&s.display_name, 19.).text_color(theme::text()))
                            .child(widgets::fit_text("title", s.title.clone(), 1).font_family(theme::mono_font()).text_size(px(11.5)).text_color(theme::text_muted())),
                    )
                    .when(roomy, |d| d.child(widgets::fit_text("game", s.game.to_lowercase(), 1).font_family(theme::mono_font()).text_size(px(11.)).w(px(180.)).flex_none().text_color(theme::text_dim())))
                    .child(widgets::mono(11.5).w(px(70.)).flex_none().flex().justify_end().text_color(theme::text_muted()).child(widgets::format_count(s.viewers)))
                    .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        row_menu(stream_menu(ev.position, &row_s), cx);
                    })
                    .map(|d| nav::middle_click_new_tab(d, info.clone()))
                    .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(info.clone())))
            })),
    );

    if !games.is_empty() {
        body = body.child(
            div()
                .flex()
                .flex_col()
                .child(div().pb_3().child(widgets::section_title("categories")))
                .child(div().flex().flex_wrap().gap_x_10().children(games.iter().take(16).enumerate().map(|(i, g)| {
                    let name = g.name.clone();
                    div()
                        .id(("game", i))
                        .w(px(cards::fit_column(460.)))
                        .flex()
                        .items_center()
                        .gap_4()
                        .py_2()
                        .border_b(theme::border_px())
                        .border_color(theme::border())
                        .cursor_pointer()
                        .hover(|st| st.bg(theme::surface_2()))
                        .child(widgets::mono(11.).w(px(22.)).flex_none().text_color(theme::text_dim()).child(format!("{:02}", i + 1)))
                        .child(
                            div()
                                .w(px(30.))
                                .h(px(40.))
                                .flex_none()
                                .rounded(px(2.))
                                .overflow_hidden()
                                .border(theme::border_px())
                                .border_color(theme::border())
                                .child(widgets::framed_img(g.box_art.clone(), px(2.), theme::border_w())),
                        )
                        .child(widgets::fit_text("category", g.name.to_lowercase(), 1).font_family(theme::mono_font()).text_size(px(13.)).flex_1().min_w_0().text_color(theme::text()))
                        .child(widgets::mono(11.).flex_none().text_color(theme::text_muted()).child(widgets::format_count(g.viewers)))
                        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Category(name.clone())))
                }))),
        );
    }

    if streams.len() > 9 {
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_5()
                .child(widgets::section_title("more rooms, open now"))
                .child(stream_grid("browse-grid", &streams[9..], move |m, cx| on_menu(m, cx))),
        );
    }
    body
}
