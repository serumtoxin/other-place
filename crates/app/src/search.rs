//! Shared search outcomes, user-facing messages and small state helpers.

use twitch::gql::Game;
use twitch::helix::{ChannelResult, Helix, SearchCategory};

#[derive(Clone, Debug, PartialEq)]
pub enum SearchOutcome<T> {
    Results(Vec<T>),
    NeedsSignIn,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchStatus {
    #[default]
    Idle,
    Loading,
    Results,
    Empty,
    NeedsSignIn,
    Failed,
}

impl SearchStatus {
    pub fn of<T>(outcome: &SearchOutcome<T>) -> Self {
        match outcome {
            SearchOutcome::Results(items) if items.is_empty() => SearchStatus::Empty,
            SearchOutcome::Results(_) => SearchStatus::Results,
            SearchOutcome::NeedsSignIn => SearchStatus::NeedsSignIn,
            SearchOutcome::Failed => SearchStatus::Failed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadPhase {
    Loading,
    Ready,
    Failed,
    Empty,
}

/// How a list load should read: in flight, loaded, failed, or finished empty.
pub fn load_phase(has_items: bool, loading: bool, failed: bool) -> LoadPhase {
    if has_items {
        LoadPhase::Ready
    } else if loading {
        LoadPhase::Loading
    } else if failed {
        LoadPhase::Failed
    } else {
        LoadPhase::Empty
    }
}

pub fn can_retry(status: SearchStatus) -> bool {
    status == SearchStatus::Failed
}

pub async fn search_channels(helix: Option<Helix>, query: String) -> SearchOutcome<ChannelResult> {
    let Some(helix) = helix else { return SearchOutcome::NeedsSignIn };
    match helix.search_channels(&query).await {
        Ok(list) => SearchOutcome::Results(list.into_iter().filter_map(|c| c.into_result()).collect()),
        Err(e) => {
            log::warn!("channel search: {e:#}");
            SearchOutcome::Failed
        }
    }
}

pub async fn search_categories(helix: Option<Helix>, query: String) -> SearchOutcome<Game> {
    let Some(helix) = helix else { return SearchOutcome::NeedsSignIn };
    match helix.search_categories(&query).await {
        Ok(list) => SearchOutcome::Results(list.into_iter().filter(|c| !c.name.trim().is_empty()).map(category_game).collect()),
        Err(e) => {
            log::warn!("category search: {e:#}");
            SearchOutcome::Failed
        }
    }
}

pub fn category_game(category: SearchCategory) -> Game {
    let box_art = category.box_art(188, 250);
    Game { id: category.id, name: category.name, box_art, viewers: 0 }
}

/// Channel search notice for the current status, or `None` when results show.
pub fn channel_notice(status: SearchStatus, query: &str, enter_hint: &str) -> Option<String> {
    match status {
        SearchStatus::Idle | SearchStatus::Results => None,
        SearchStatus::Loading => Some("Searching channels…".to_string()),
        SearchStatus::Empty => Some(format!("No channels found for “{query}”. {enter_hint}")),
        SearchStatus::NeedsSignIn => Some(format!("Search needs a Twitch sign-in (Settings → Account). {enter_hint}")),
        SearchStatus::Failed => Some("Couldn't search channels. Check your connection and try again.".to_string()),
    }
}

/// Category search notice for the current status, or `None` when results show.
pub fn category_notice(status: SearchStatus, query: &str) -> Option<String> {
    match status {
        SearchStatus::Idle | SearchStatus::Results => None,
        SearchStatus::Loading => Some("searching categories…".to_string()),
        SearchStatus::Empty => Some(format!("no categories match “{query}”.")),
        SearchStatus::NeedsSignIn => Some("sign in to search all categories (Settings → Account).".to_string()),
        SearchStatus::Failed => Some("couldn't search categories. check your connection and try again.".to_string()),
    }
}

/// Known top categories filtered by `query`, plus search hits not already in
/// the known list, ordered by viewers (search hits without counts last).
pub fn merge_categories(games: &[Game], found: &[Game], query: &str) -> Vec<Game> {
    let q = query.to_lowercase();
    let mut list: Vec<Game> = games.iter().filter(|g| q.is_empty() || g.name.to_lowercase().contains(&q)).cloned().collect();
    for g in found {
        if !list.iter().any(|x| x.name.eq_ignore_ascii_case(&g.name)) {
            list.push(g.clone());
        }
    }
    list.sort_by_key(|g| std::cmp::Reverse(g.viewers));
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use twitch::helix::SearchCategory;

    fn category(name: &str, viewers: u64) -> Game {
        Game { id: name.to_lowercase(), name: name.to_string(), box_art: String::new(), viewers }
    }

    #[test]
    fn outcomes_map_to_distinct_statuses() {
        assert_eq!(SearchStatus::of(&SearchOutcome::<Game>::Results(vec![])), SearchStatus::Empty);
        assert_eq!(SearchStatus::of(&SearchOutcome::Results(vec![category("Fortnite", 10)])), SearchStatus::Results);
        assert_eq!(SearchStatus::of(&SearchOutcome::<Game>::NeedsSignIn), SearchStatus::NeedsSignIn);
        assert_eq!(SearchStatus::of(&SearchOutcome::<Game>::Failed), SearchStatus::Failed);
    }

    #[test]
    fn no_results_and_search_failed_read_differently() {
        let empty = channel_notice(SearchStatus::Empty, "lirik", "Press Enter to open the channel.").unwrap();
        let failed = channel_notice(SearchStatus::Failed, "lirik", "Press Enter to open the channel.").unwrap();
        assert!(empty.contains("No channels found for “lirik”."), "{empty}");
        assert!(empty.contains("Press Enter"), "{empty}");
        assert!(failed.contains("Couldn't search channels."), "{failed}");
        assert!(failed.contains("try again"), "{failed}");
        assert_ne!(empty, failed);
        assert!(!can_retry(SearchStatus::Empty));
        assert!(can_retry(SearchStatus::Failed));
        assert!(channel_notice(SearchStatus::Loading, "lirik", "").unwrap().contains("Searching"));
        assert!(channel_notice(SearchStatus::Results, "lirik", "").is_none());

        let empty = category_notice(SearchStatus::Empty, "chess").unwrap();
        let failed = category_notice(SearchStatus::Failed, "chess").unwrap();
        assert!(empty.contains("no categories match “chess”."), "{empty}");
        assert!(failed.contains("couldn't search categories"), "{failed}");
        assert!(failed.contains("try again"), "{failed}");
        assert_ne!(empty, failed);
    }

    #[test]
    fn signed_out_search_says_sign_in_and_empty_results_stay_silent() {
        let channels = channel_notice(SearchStatus::NeedsSignIn, "lirik", "Press Enter to open the channel.").unwrap();
        assert!(channels.contains("Twitch sign-in"), "{channels}");
        assert!(channels.contains("Press Enter"), "{channels}");
        let categories = category_notice(SearchStatus::NeedsSignIn, "chess").unwrap();
        assert!(categories.contains("sign in"), "{categories}");
        assert!(channel_notice(SearchStatus::Empty, "", "").is_some());
        assert!(category_notice(SearchStatus::Results, "chess").is_none());
    }

    #[tokio::test]
    async fn signed_out_searches_report_sign_in_without_calling_twitch() {
        assert_eq!(search_channels(None, "lirik".into()).await, SearchOutcome::NeedsSignIn);
        assert_eq!(search_categories(None, "chess".into()).await, SearchOutcome::NeedsSignIn);
    }

    #[test]
    fn load_phase_does_not_confuse_failure_with_loading() {
        assert_eq!(load_phase(false, true, false), LoadPhase::Loading);
        assert_eq!(load_phase(false, false, true), LoadPhase::Failed);
        assert_eq!(load_phase(false, false, false), LoadPhase::Empty);
        assert_eq!(load_phase(true, false, true), LoadPhase::Ready);
        assert_eq!(load_phase(true, true, false), LoadPhase::Ready);
    }

    #[test]
    fn category_search_results_map_to_box_art_and_unknown_viewers() {
        let game = category_game(SearchCategory {
            id: "509658".into(),
            name: "Just Chatting".into(),
            box_art_url: "https://static-cdn.jtvnw.net/ttv-boxart/509658-{width}x{height}.jpg".into(),
        });
        assert_eq!(game.id, "509658");
        assert_eq!(game.name, "Just Chatting");
        assert_eq!(game.box_art, "https://static-cdn.jtvnw.net/ttv-boxart/509658-188x250.jpg");
        assert_eq!(game.viewers, 0);
    }

    #[test]
    fn merging_categories_filters_known_dedupes_and_sorts_by_viewers() {
        let known = [category("Minecraft", 1200), category("Fortnite", 800), category("Chess", 300)];
        let found = [category("minecraft", 0), category("Chess Variants", 0), category("Chess", 0)];

        let filtered = merge_categories(&known, &[], "min");
        assert_eq!(filtered.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Minecraft"]);

        let merged = merge_categories(&known, &found, "");
        let names: Vec<&str> = merged.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Minecraft", "Fortnite", "Chess", "Chess Variants"]);

        let merged = merge_categories(&known, &found[1..], "chess");
        let names: Vec<&str> = merged.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Chess", "Chess Variants"]);
    }
}
