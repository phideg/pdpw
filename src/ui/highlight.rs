//! Keyword highlighting for the store text.
//!
//! Pure logic: given text, return byte spans tagged with their keyword.
//! Case-insensitive whole-word matching over the fixed keyword list.

/// Keywords that are highlighted in the editor, per the product spec.
pub const KEYWORDS: &[&str] = &[
    "secret",
    "token",
    "passwort",
    "password",
    "pwd",
    "user",
    "account",
    "username",
    "benutzername",
    "url",
    "key",
    "passphrase",
];

/// What kind of span a byte range is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanKind {
    /// A highlighted keyword.
    Keyword,
    /// A search hit.
    Match,
}

/// A highlighted byte range of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Byte offset of the start.
    pub start: usize,
    /// Byte offset one past the end.
    pub end: usize,
    /// What the span represents.
    pub kind: SpanKind,
}

impl Span {
    /// The byte range as a `Range<usize>`.
    #[must_use]
    pub fn range(&self) -> std::ops::Range<usize> {
        self.start..self.end
    }
}

/// Find keyword spans in `text`, sorted by start offset and non-overlapping.
///
/// Matching is case-insensitive and bounded by non-alphanumeric characters
/// (or the string edges), so `password` does not match inside `passwords`
/// and `key` does not match inside `monkey`.
#[must_use]
pub fn keyword_spans(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    for (start, _) in text.char_indices() {
        if start > 0 && is_word_byte(bytes[start - 1]) {
            continue;
        }
        for keyword in KEYWORDS {
            let end = start + keyword.len();
            if end > text.len() || !bytes[start..end].eq_ignore_ascii_case(keyword.as_bytes()) {
                continue;
            }
            let boundary = end == text.len() || !is_word_byte(bytes[end]);
            if boundary {
                spans.push(Span {
                    start,
                    end,
                    kind: SpanKind::Keyword,
                });
                break;
            }
        }
    }
    spans.sort_by_key(|span| span.start);
    spans
}

/// Find all occurrences of `needle` in `text` (case-insensitive).
///
/// Overlapping matches are not reported; an empty needle matches nothing.
#[must_use]
pub fn find_spans(text: &str, needle: &str) -> Vec<Span> {
    crate::search::find_ranges(text, needle)
        .into_iter()
        .map(|range| Span {
            start: range.start,
            end: range.end,
            kind: SpanKind::Match,
        })
        .collect()
}

/// Whether a byte can be part of a word (ASCII alphanumeric or `_`).
fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Merge keyword and search spans into one sorted, non-overlapping list.
///
/// Search matches win over keywords where they overlap so the current search
/// stays visible.
#[must_use]
pub fn merge_spans(keywords: &[Span], matches: &[Span]) -> Vec<Span> {
    let mut out: Vec<Span> = keywords.to_vec();
    out.extend_from_slice(matches);
    // At equal starts, search matches sort first so they claim the overlap.
    out.sort_by_key(|span| (span.start, span.kind != SpanKind::Match));
    let mut merged: Vec<Span> = Vec::with_capacity(out.len());
    for span in out {
        if let Some(last) = merged.last_mut()
            && span.start < last.end
        {
            if span.end > last.end && last.kind != SpanKind::Match {
                last.end = span.end;
            }
            continue;
        }
        merged.push(span);
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str) -> Vec<&str> {
        keyword_spans(text)
            .into_iter()
            .map(|span| &text[span.range()])
            .collect()
    }

    #[test]
    fn highlights_keywords_case_insensitively() {
        let text = "User: alice\nPASSWORD: hunter2\nURL: https://example.com";
        assert_eq!(texts(text), vec!["User", "PASSWORD", "URL"]);
    }

    #[test]
    fn respects_word_boundaries() {
        assert_eq!(texts("passwords monkey keyworded keys"), Vec::<&str>::new());
        assert_eq!(texts("password monkey key"), vec!["password", "key"]);
    }

    #[test]
    fn finds_all_matches_case_insensitively() {
        let text = "abc ABC abc";
        let spans = find_spans(text, "abc");
        assert_eq!(spans.len(), 3);
        assert_eq!(&text[spans[0].range()], "abc");
        assert_eq!(&text[spans[1].range()], "ABC");
        assert_eq!(&text[spans[2].range()], "abc");
    }

    #[test]
    fn empty_needle_matches_nothing() {
        assert_eq!(find_spans("anything", ""), Vec::new());
    }

    #[test]
    fn non_ascii_search_maps_back_to_original_offsets() {
        let text = "ÄÖÜ straße STRASSE";
        let spans = find_spans(text, "straße");
        assert_eq!(spans.len(), 1);
        assert_eq!(&text[spans[0].range()], "straße");
    }

    #[test]
    fn merge_prefers_search_over_keyword() {
        let text = "password";
        let keywords = keyword_spans(text);
        let matches = find_spans(text, "pass");
        let merged = merge_spans(&keywords, &matches);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].kind, SpanKind::Match);
        assert_eq!(merged[0].range(), 0..4);
    }

    #[test]
    fn keyword_spans_are_sorted_and_non_overlapping() {
        let spans = keyword_spans("key secret token");
        assert!(spans.windows(2).all(|w| w[0].end <= w[1].start));
    }
}
