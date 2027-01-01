use crate::mentions::fuzzy_score;

pub const MAX_PALETTE_ITEMS: usize = 12;
pub const PALETTE_RECENT_LIMIT: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub id: String,
    pub title: String,
    pub description: String,
    pub hint: String,
    pub keywords: Vec<String>,
}

impl PaletteItem {
    pub fn new(
        id: &str,
        title: &str,
        description: &str,
        hint: &str,
        keywords: &[&str],
    ) -> Self {
        Self {
            id: id.to_string(),
            title: title.to_string(),
            description: description.to_string(),
            hint: hint.to_string(),
            keywords: keywords.iter().map(|keyword| keyword.to_string()).collect(),
        }
    }
}

pub fn score_item(query: &str, item: &PaletteItem) -> Option<i32> {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let mut best: Option<i32> = None;
    let mut consider = |score: i32| {
        best = Some(match best {
            Some(current) => current.max(score),
            None => score,
        });
    };
    let lower_title = item.title.to_ascii_lowercase();
    if let Some(score) = fuzzy_score(&query, &item.title) {
        let prefix = if lower_title.starts_with(&query) {
            40
        } else {
            0
        };
        consider(score * 4 + 60 + prefix);
    }
    if let Some(position) = lower_title.find(&query) {
        consider(500 - (position as i32 * 2));
    }
    for keyword in item.keywords.iter().chain(std::iter::once(&item.id)) {
        if let Some(score) = fuzzy_score(&query, keyword) {
            consider(score * 2 + 25);
        }
    }
    if let Some(score) = fuzzy_score(&query, &item.hint) {
        consider(score * 2 + 10);
    }
    if let Some(score) = fuzzy_score(&query, &item.description) {
        consider(score);
    }
    best
}

pub fn rank_items(query: &str, items: &[PaletteItem], recent: &[String]) -> Vec<PaletteItem> {
    if query.trim().is_empty() {
        let mut ordered: Vec<PaletteItem> = Vec::new();
        for id in recent {
            if let Some(item) = items.iter().find(|item| &item.id == id) {
                if !ordered.iter().any(|existing| existing.id == item.id) {
                    ordered.push(item.clone());
                }
            }
        }
        for item in items {
            if !ordered.iter().any(|existing| existing.id == item.id) {
                ordered.push(item.clone());
            }
        }
        ordered.truncate(MAX_PALETTE_ITEMS);
        return ordered;
    }
    let mut scored: Vec<(i32, usize, &PaletteItem)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| score_item(query, item).map(|score| (score, index, item)))
        .collect();
    scored.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.cmp(&right.1))
    });
    scored
        .into_iter()
        .take(MAX_PALETTE_ITEMS)
        .map(|(_, _, item)| item.clone())
        .collect()
}

pub fn remember(recent: &mut Vec<String>, id: &str) {
    recent.retain(|existing| existing != id);
    recent.insert(0, id.to_string());
    recent.truncate(PALETTE_RECENT_LIMIT);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_items() -> Vec<PaletteItem> {
        vec![
            PaletteItem::new(
                "session.new",
                "New session",
                "Start a fresh session",
                "Ctrl+N",
                &["new", "session", "start"],
            ),
            PaletteItem::new(
                "session.switch",
                "Switch session",
                "Resume or pick another session",
                "/sessions",
                &["switch", "resume", "sessions"],
            ),
            PaletteItem::new(
                "theme.forest",
                "Theme: forest",
                "Switch colour theme",
                "/theme",
                &["theme", "colour", "forest"],
            ),
            PaletteItem::new(
                "help",
                "Keybinding help",
                "Show keys and shortcuts",
                "?",
                &["help", "keys", "shortcuts"],
            ),
            PaletteItem::new(
                "tab.diff",
                "Panel: Diff",
                "Side panel workspace changes",
                "2",
                &["panel", "tab", "diff"],
            ),
        ]
    }

    #[test]
    fn empty_query_puts_recent_choices_first() {
        let items = sample_items();
        let recent = vec!["theme.forest".to_string(), "session.new".to_string()];
        let ranked = rank_items("", &items, &recent);
        assert_eq!(ranked[0].id, "theme.forest");
        assert_eq!(ranked[1].id, "session.new");
        assert_eq!(ranked[2].id, "session.switch");
        assert_eq!(ranked.len(), items.len());
    }

    #[test]
    fn query_ranks_title_matches_before_description_only_matches() {
        let items = sample_items();
        let ranked = rank_items("help", &items, &[]);
        assert_eq!(ranked[0].id, "help");
        let ranked = rank_items("new", &items, &[]);
        assert_eq!(ranked[0].id, "session.new");
        let forest = rank_items("thf", &items, &[]);
        assert_eq!(forest[0].id, "theme.forest");
    }

    #[test]
    fn fuzzy_queries_use_keywords_and_reject_non_matches() {
        let items = sample_items();
        let ranked = rank_items("resume", &items, &[]);
        assert_eq!(ranked[0].id, "session.switch");
        let ranked = rank_items("shortcut", &items, &[]);
        assert_eq!(ranked[0].id, "help");
        assert!(rank_items("zzzzqqq", &items, &[]).is_empty());
    }

    #[test]
    fn ranking_prefers_title_prefix_and_is_capped() {
        let items = sample_items();
        let ranked = rank_items("new", &items, &[]);
        assert_eq!(ranked[0].id, "session.new");
        let session_matches = rank_items("session", &items, &[]);
        assert_eq!(session_matches.len(), 2);
        assert!(session_matches.iter().any(|item| item.id == "session.new"));
        assert!(session_matches.iter().any(|item| item.id == "session.switch"));
        assert!(ranked.len() <= MAX_PALETTE_ITEMS);
    }

    #[test]
    fn remember_moves_choice_to_front_and_caps_history() {
        let mut recent = Vec::new();
        for index in 0..10 {
            remember(&mut recent, &format!("item.{index}"));
        }
        assert_eq!(recent.len(), PALETTE_RECENT_LIMIT);
        assert_eq!(recent[0], "item.9");
        remember(&mut recent, "item.5");
        assert_eq!(recent[0], "item.5");
        assert_eq!(recent.iter().filter(|id| *id == "item.5").count(), 1);
    }
}
