//! Output caps shared by every operation.

use crate::contract::{Page, Truncation};

/// Default number of results in a listing.
pub const DEFAULT_RESULTS: usize = 100;
/// Default number of lines shown from one file.
pub const DEFAULT_LINES: usize = 200;
/// Most text one response should carry, in bytes.
pub const MAX_OUTPUT_BYTES: usize = 40_000;
/// Longest line shown, in characters.
pub const MAX_LINE_CHARS: usize = 400;
/// Entries shown per folder by `tree`.
pub const DEFAULT_TREE_ENTRIES: usize = 40;
/// `rm` refuses more items than this unless told otherwise.
pub const DEFAULT_MAX_REMOVE: usize = 100;
/// Largest file kept in history.
pub const MAX_SNAPSHOT_BYTES: u64 = 50 * 1024 * 1024;

/// Cuts a long line. The second value is true when something was cut.
pub fn clip_line(line: &str) -> (String, bool) {
    match line.char_indices().nth(MAX_LINE_CHARS) {
        Some((end, _)) => (format!("{}…", &line[..end]), true),
        None => (line.to_owned(), false),
    }
}

/// Takes one page out of a complete list.
pub fn paginate<T>(items: Vec<T>, page: &Page, default: usize) -> (Vec<T>, Option<Truncation>) {
    let total = items.len();
    let limit = page.limit.unwrap_or(default).max(1);
    let shown: Vec<T> = items.into_iter().skip(page.offset).take(limit).collect();
    let end = page.offset.saturating_add(shown.len());
    let truncation = (end < total && !shown.is_empty()).then_some(Truncation {
        shown: shown.len(),
        total: Some(total),
        next_offset: Some(end),
    });
    (shown, truncation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_on_character_boundaries() {
        let long = "é".repeat(MAX_LINE_CHARS + 1);
        let (cut, clipped) = clip_line(&long);
        assert!(clipped);
        assert_eq!(cut.chars().count(), MAX_LINE_CHARS + 1);
        assert_eq!(clip_line("short"), ("short".to_owned(), false));
    }

    #[test]
    fn pages_cover_everything_once() {
        let mut seen = Vec::new();
        let mut page = Page {
            limit: Some(3),
            offset: 0,
        };
        loop {
            let (items, more) = paginate((0..8).collect(), &page, 100);
            seen.extend(items);
            match more {
                Some(t) => page.offset = t.next_offset.unwrap(),
                None => break,
            }
        }
        assert_eq!(seen, (0..8).collect::<Vec<_>>());
    }

    #[test]
    fn offset_past_the_end_is_empty_and_final() {
        let page = Page {
            limit: None,
            offset: 50,
        };
        let (items, more) = paginate(vec![1, 2], &page, 10);
        assert!(items.is_empty() && more.is_none());
    }
}
