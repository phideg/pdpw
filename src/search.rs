//! Case-insensitive text search: all occurrences of a needle as byte ranges.
//!
//! Pure logic, shared by the UI (highlighting) and the app (stepping through
//! hits and moving the cursor).

use std::ops::Range;

/// Find all occurrences of `needle` in `text` (case-insensitive).
///
/// Overlapping matches are not reported; an empty needle matches nothing.
#[must_use]
pub fn find_ranges(text: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let haystack = text.to_lowercase();
    let needle_lower = needle.to_lowercase();
    // Lowercasing can change byte lengths for non-ASCII; fall back to a
    // char-wise scan over the original text in that case.
    if haystack.len() != text.len() || needle_lower.len() != needle.len() {
        return find_charwise(text, needle);
    }
    let mut ranges = Vec::new();
    let mut from = 0;
    while let Some(index) = haystack
        .get(from..)
        .and_then(|rest| rest.find(&needle_lower))
    {
        let start = from + index;
        let end = start + needle_lower.len();
        ranges.push(start..end);
        from = end;
    }
    ranges
}

/// Case-insensitive search for non-ASCII needles: compare lowercased chars
/// and map back to original byte offsets.
fn find_charwise(text: &str, needle: &str) -> Vec<Range<usize>> {
    let needle_lower: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if needle_lower.is_empty() {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let mut j = 0;
        let mut k = i;
        while k < chars.len() && j < needle_lower.len() {
            let mut lowered = chars[k].1.to_lowercase();
            let next = lowered.next();
            if next != Some(needle_lower[j]) || lowered.next().is_some() {
                break;
            }
            k += 1;
            j += 1;
        }
        if j == needle_lower.len() {
            let start = chars[i].0;
            let end = chars.get(k).map_or(text.len(), |(offset, _)| *offset);
            ranges.push(start..end);
            i = k;
        } else {
            i += 1;
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_all_matches_case_insensitively() {
        let text = "abc ABC abc";
        assert_eq!(find_ranges(text, "abc"), vec![0..3, 4..7, 8..11]);
    }

    #[test]
    fn empty_needle_matches_nothing() {
        assert_eq!(find_ranges("anything", ""), Vec::new());
    }

    #[test]
    fn non_ascii_search_maps_back_to_original_offsets() {
        let text = "ÄÖÜ straße STRASSE";
        let ranges = find_ranges(text, "straße");
        assert_eq!(ranges.len(), 1);
        assert_eq!(&text[ranges[0].clone()], "straße");
    }
}
