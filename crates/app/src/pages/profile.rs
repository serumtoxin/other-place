use gpui::{
    AsyncApp, Context, Entity, IntoElement,
    ParentElement, Render, Styled, WeakEntity, Window, div,
    prelude::*, px,
};
use twitch::gql::{ChannelPage, VodItem};

use super::cards::{self, media_card};
use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::runtime;
use crate::state::AppState;
use crate::theme;
use crate::userdata::HistoryKind;
use crate::widgets::{self, ButtonStyle, button, tabs};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Videos,
    Highlights,
    Clips,
    Schedule,
    About,
}

enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

pub struct ProfilePage {
    pub login: String,
    video_sort: &'static str,
    clip_period: &'static str,
    clip_sort: &'static str,
    data: Load<Option<ChannelPage>>,
    tab: Tab,
    app_state: Entity<AppState>,
}

impl ProfilePage {
    pub fn new(login: &str, cx: &mut Context<Self>) -> Self {
        let app_state = AppState::global(cx);
        cx.observe(&app_state, |_, _, cx| cx.notify()).detach();
        let mut page = Self {
            login: login.to_lowercase(),
            video_sort: "TIME",
            clip_period: "LAST_MONTH",
            clip_sort: "VIEWS_DESC",
            data: Load::Loading,
            tab: Tab::Videos,
            app_state,
        };
        page.load(cx);
        page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let login = self.login.clone();
        cx.spawn(async move |this: WeakEntity<ProfilePage>, cx: &mut AsyncApp| {
            let result = runtime::spawn(async move { twitch::gql::channel_page(&runtime::http(), &login).await }).await;
            this.update(cx, |this, cx| {
                this.data = match result {
                    Ok(p) => Load::Ready(p),
                    Err(e) => Load::Failed(format!("{e:#}")),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn reload_lists(&mut self, cx: &mut Context<Self>) {
        let (login, vs, cp, cs) = (self.login.clone(), self.video_sort, self.clip_period, self.clip_sort);
        cx.spawn(async move |this: WeakEntity<ProfilePage>, cx: &mut AsyncApp| {
            let (videos, highlights, clips) = runtime::spawn(async move {
                let http = runtime::http();
                tokio::join!(
                    twitch::gql::channel_videos(&http, &login, "ARCHIVE", vs),
                    twitch::gql::channel_videos(&http, &login, "HIGHLIGHT", vs),
                    twitch::gql::channel_clips(&http, &login, cp, cs),
                )
            })
            .await;
            this.update(cx, |this, cx| {
                if let Load::Ready(Some(page)) = &mut this.data {
                    if let Ok(v) = videos {
                        page.videos = v;
                    }
                    if let Ok(h) = highlights {
                        page.highlights = h;
                    }
                    if let Ok(c) = clips {
                        page.clips = c;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn sort_controls(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let this = cx.entity();
        let opts = |v: &[(&'static str, &'static str)]| -> Vec<(gpui::SharedString, gpui::SharedString)> {
            v.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
        };
        match self.tab {
            Tab::Videos | Tab::Highlights => {
                let this = this.clone();
                Some(
                    widgets::Select::new("video-sort", opts(&[("TIME", "Newest"), ("VIEWS", "Most viewed")]), self.video_sort, move |v, _, cx| {
                        this.update(cx, |p, cx| {
                            p.video_sort = if v.as_ref() == "VIEWS" { "VIEWS" } else { "TIME" };
                            p.reload_lists(cx);
                        })
                    })
                    .width(px(170.))
                    .into_any_element(),
                )
            }
            Tab::Clips => {
                let this2 = this.clone();
                Some(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            widgets::Select::new(
                                "clip-period",
                                opts(&[("LAST_DAY", "Last 24 hours"), ("LAST_WEEK", "Last 7 days"), ("LAST_MONTH", "Last 30 days"), ("ALL_TIME", "All time")]),
                                self.clip_period,
                                move |v, _, cx| {
                                    this.update(cx, |p, cx| {
                                        p.clip_period = match v.as_ref() {
                                            "LAST_DAY" => "LAST_DAY",
                                            "LAST_WEEK" => "LAST_WEEK",
                                            "ALL_TIME" => "ALL_TIME",
                                            _ => "LAST_MONTH",
                                        };
                                        p.reload_lists(cx);
                                    })
                                },
                            )
                            .width(px(170.)),
                        )
                        .child(
                            widgets::Select::new("clip-sort", opts(&[("VIEWS_DESC", "Top"), ("TRENDING", "Trending")]), self.clip_sort, move |v, _, cx| {
                                this2.update(cx, |p, cx| {
                                    p.clip_sort = if v.as_ref() == "TRENDING" { "TRENDING" } else { "VIEWS_DESC" };
                                    p.reload_lists(cx);
                                })
                            })
                            .width(px(140.)),
                        )
                        .into_any_element(),
                )
            }
            _ => None,
        }
    }

    fn video_grid(&self, videos: &[VodItem], page: &ChannelPage, cx: &Context<Self>) -> gpui::AnyElement {
        if videos.is_empty() {
            return widgets::empty_state("No videos").into_any_element();
        }
        let history = &self.app_state.read(cx).history;
        let p = &page.profile;
        div()
            .flex()
            .flex_wrap()
            .gap_5()
            .children(videos.iter().enumerate().map(|(i, v)| {
                let resume = history.position(HistoryKind::Vod, &v.id);
                let info = WatchInfo {
                    kind: HistoryKind::Vod,
                    id: v.id.clone(),
                    channel_login: p.login.clone(),
                    channel_name: p.display_name.clone(),
                    channel_id: Some(p.id.clone()),
                    title: v.title.clone(),
                    game: v.game.clone(),
                    thumbnail: v.thumbnail.clone(),
                    start: resume.unwrap_or(0.0),
                };
                media_card(
                    ("vod", i),
                    v.thumbnail.clone(),
                    widgets::format_duration(v.length),
                    v.title.clone(),
                    format!("{} · {} views · {}", v.game, widgets::format_count(v.views), widgets::relative_time(&v.created_at)),
                    resume.map(|r| (r / v.length.max(1.0)) as f32),
                    info,
                )
            }))
            .into_any_element()
    }
}

fn format_schedule_time(start: &str, end: Option<&str>) -> String {
    use chrono::{DateTime, Local};
    let Ok(s) = DateTime::parse_from_rfc3339(start) else { return start.to_string() };
    let s = s.with_timezone(&Local);
    let recurring = s < Local::now();
    let mut out = if recurring {
        s.format("Every %A · %-I:%M %p").to_string()
    } else {
        s.format("%a, %b %-d · %-I:%M %p").to_string()
    };
    if let Some(e) = end.and_then(|e| DateTime::parse_from_rfc3339(e).ok()) {
        out.push_str(&format!(" – {}", e.with_timezone(&Local).format("%-I:%M %p")));
    }
    out
}

fn stat(label: &'static str, value: String) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(widgets::display_text(label, 8.).text_color(theme::text_dim()))
        .child(div().font_family(theme::mono_font()).text_size(px(18.)).text_color(theme::text()).child(value))
}

impl Render for ProfilePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let login = self.login.clone();
        let page = match &self.data {
            Load::Loading => return cards::page("profile-page", cards::content().child(widgets::empty_state("Loading channel…"))),
            Load::Failed(e) => {
                return cards::page(
                    "profile-page",
                    cards::content()
                        .child(widgets::page_title(login.clone()))
                        .child(widgets::empty_state(e.clone()))
                        .child(div().flex().child(button("watch-anyway", "Try live", ButtonStyle::Primary, move |_, _, cx| {
                            nav::navigate(cx, NavRequest::Watch(WatchInfo::live(&login)))
                        }))),
                );
            }
            Load::Ready(None) => {
                return cards::page("profile-page", cards::content().child(widgets::empty_state(format!("Channel “{}” not found", self.login))));
            }
            Load::Ready(Some(p)) => p.clone(),
        };
        let p = &page.profile;
        let live = p.stream.clone();
        let watch_info = WatchInfo {
            kind: HistoryKind::Stream,
            id: p.login.clone(),
            channel_login: p.login.clone(),
            channel_name: p.display_name.clone(),
            channel_id: Some(p.id.clone()),
            title: live.as_ref().map(|s| s.title.clone()).unwrap_or_default(),
            game: live.as_ref().map(|s| s.game.clone()).unwrap_or_default(),
            thumbnail: live.as_ref().map(|s| s.thumbnail.clone()).unwrap_or_default(),
            start: 0.0,
        };
        let state = self.app_state.read(cx);
        let following = state.is_following(&p.id);
        let mark = state.marks.get(&p.id, &p.login).cloned();
        let visits: Vec<i64> = state.history.entries.iter().filter(|e| e.channel_login.eq_ignore_ascii_case(&p.login)).map(|e| e.watched_at).collect();
        let regular = match (visits.len(), visits.iter().max()) {
            (0, _) | (_, None) => "first time here. pull up a chair.".to_string(),
            (1, Some(&t)) => format!("you've been here once · last here {}", widgets::relative_from_unix(t)),
            (n, Some(&t)) if n < 5 => format!("you've been here {n} times · last here {}", widgets::relative_from_unix(t)),
            (n, Some(&t)) => format!("a regular here · {n} visits · last here {}", widgets::relative_from_unix(t)),
        };

        let header = div()
            .relative()
            .pb_8()
            .border_b_1()
            .border_color(theme::border())
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .pb_6()
                    .font_family(theme::mono_font())
                    .text_size(px(11.))
                    .text_color(theme::text_dim())
                    .child(format!("OTHER.PLACE / CHANNEL / {}", p.login.to_uppercase()))
                    .child(div().flex_1().h(px(1.)).bg(theme::border()))
                    .child(format!("EST. {}", p.created_at.get(..4).unwrap_or("—"))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_5()
                    .child(widgets::portrait(p.avatar.clone(), px(128.), live.is_some()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(cards::fit_column(200.)))
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_x_2()
                                    .child(widgets::display_name(&p.display_name, cards::heading_size(48.)).min_w_0().text_color(theme::text()))
                                    .when(p.partner, |d| d.child(widgets::verified(22.).id("partner-check").tooltip(|_, cx| widgets::Tooltip::view("Twitch partner", cx))))
                                    .when(p.affiliate, |d| d.child(widgets::pill("Affiliate", theme::surface_3(), theme::text_muted())))
                                    .when(following, |d| d.child(widgets::pill("Following", theme::secondary(), gpui::white())))
                                    .when_some(mark.as_ref().and_then(|m| m.tag), |d, t| d.child(widgets::pill(t.label(), theme::tag_color(t), gpui::black()))),
                            )
                            .child(match &live {
                                Some(s) => div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_sm()
                                    .text_color(theme::text())
                                    .child(widgets::live_badge())
                                    .child(widgets::fit_text("live-title", s.title.clone(), 1))
                                    .into_any_element(),
                                None => div().text_sm().text_color(theme::text_dim()).child("Offline").into_any_element(),
                            })
                            .when_some(live.as_ref().filter(|s| !s.tags.is_empty()), |d, s| d.child(cards::tag_chips(&s.tags)))
                            .child(div().font_family(theme::mono_font()).text_size(px(11.5)).text_color(theme::text_dim()).child(regular)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_6()
                            .child(stat("Followers", widgets::format_count(p.followers)))
                            .when_some(live.as_ref(), |d, s| d.child(stat("Viewers", widgets::format_count(s.viewers))))
                            .child(stat("Joined", p.created_at.get(..4).unwrap_or_default().to_string())),
                    )
                    .child(crate::notify::bell("profile-bell", &p.login, &p.display_name, cx))
                    .child(button("watch", if live.is_some() { "Watch live" } else { "Try live" }, ButtonStyle::Primary, move |_, _, cx| {
                        nav::navigate(cx, NavRequest::Watch(watch_info.clone()))
                    })),
            );

        let this = cx.entity();
        let tab_bar = tabs(
            "profile-tabs",
            vec![
                (Tab::Videos, format!("Broadcasts ({})", page.videos.len()).into()),
                (Tab::Highlights, format!("Highlights ({})", page.highlights.len()).into()),
                (Tab::Clips, format!("Clips ({})", page.clips.len()).into()),
                (Tab::Schedule, "Schedule".into()),
                (Tab::About, "About".into()),
            ],
            self.tab,
            move |t, _, cx| {
                this.update(cx, |p, cx| {
                    p.tab = t;
                    cx.notify();
                })
            },
        );

        let date_w = (cards::column_width() - 30.).min(330.);
        let content: gpui::AnyElement = match self.tab {
            Tab::Videos => self.video_grid(&page.videos, &page, cx),
            Tab::Highlights => self.video_grid(&page.highlights, &page, cx),
            Tab::Clips if page.clips.is_empty() => widgets::empty_state("No clips this month").into_any_element(),
            Tab::Clips => div()
                .flex()
                .flex_wrap()
                .gap_5()
                .children(page.clips.iter().enumerate().map(|(i, c)| {
                    let info = WatchInfo {
                        kind: HistoryKind::Clip,
                        id: c.slug.clone(),
                        channel_login: p.login.clone(),
                        channel_name: p.display_name.clone(),
                        channel_id: Some(p.id.clone()),
                        title: c.title.clone(),
                        game: String::new(),
                        thumbnail: c.thumbnail.clone(),
                        start: 0.0,
                    };
                    media_card(
                        ("clip", i),
                        c.thumbnail.clone(),
                        widgets::format_duration(c.duration),
                        c.title.clone(),
                        format!("{} views · clipped by {} · {}", widgets::format_count(c.views), c.curator, widgets::relative_time(&c.created_at)),
                        None,
                        info,
                    )
                }))
                .into_any_element(),
            Tab::Schedule => match &page.schedule {
                None => widgets::empty_state("This channel has not set up a schedule.").into_any_element(),
                Some(segs) if segs.is_empty() => widgets::empty_state("No upcoming streams scheduled.").into_any_element(),
                Some(segs) => div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .max_w(px(900.))
                    .children(segs.iter().map(|seg| {
                        widgets::panel()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x_4()
                            .gap_y_1()
                            .p_3()
                            .child(
                                div()
                                    .w(px(date_w))
                                    .flex_none()
                                    .font_family(theme::mono_font())
                                    .text_size(px(15.))
                                    .text_color(theme::text())
                                    .child(format_schedule_time(&seg.start, seg.end.as_deref())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(widgets::fit_text("seg-title", if seg.title.is_empty() { "Stream".to_string() } else { seg.title.clone() }, 1).text_sm().text_color(theme::text()))
                                    .when(!seg.category.is_empty(), |d| d.child(div().text_xs().text_color(theme::text_muted()).child(seg.category.clone()))),
                            )
                    }))
                    .into_any_element(),
            },
            Tab::About => widgets::panel()
                .flex()
                .flex_col()
                .gap_3()
                .p_5()
                .max_w(px(760.))
                .child(widgets::section_title("Bio"))
                .child(div().text_sm().text_color(theme::text()).child(if p.description.is_empty() { "No bio.".to_string() } else { p.description.clone() }))
                .when(!p.links.is_empty(), |d| d.child(widgets::section_title("Links")).child(cards::social_links("profile-link", &p.links)))
                .child(widgets::section_title("Channel"))
                .child(div().text_sm().text_color(theme::text_muted()).child(format!("Joined {} · {} followers", widgets::relative_time(&p.created_at), widgets::format_count(p.followers))))
                .when_some(mark.filter(|m| !m.note.is_empty()), |d, m| {
                    d.child(widgets::section_title("Your note")).child(div().text_sm().text_color(theme::text()).child(m.note))
                })
                .into_any_element(),
        };

        let sort = self.sort_controls(cx);
        cards::page(
            "profile-page",
            cards::content()
                .child(header)
                .child(div().flex().flex_wrap().items_center().gap_3().child(tab_bar).child(div().flex_1()).children(sort))
                .child(content),
        )
    }
}
