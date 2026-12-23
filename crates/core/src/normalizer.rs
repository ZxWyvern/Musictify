use std::collections::HashSet;

const TOPIC_SUFFIX: &str = " - topic";

/// Normalizes an artist name by trimming whitespace, collapsing repeated spaces,
/// and stripping a trailing `" - Topic"` suffix (case-insensitive) commonly added
/// by YouTube Music auto-generated channels (PRD F-20).
pub fn normalize_artist_name(raw: &str) -> String {
    let collapsed = collapse_whitespace(raw);
    let lower = collapsed.to_ascii_lowercase();
    if lower.ends_with(TOPIC_SUFFIX) {
        let new_len = collapsed.len() - TOPIC_SUFFIX.len();
        collapsed[..new_len].trim().to_string()
    } else {
        collapsed
    }
}

/// Splits a combined artist string into individual normalized artist names.
///
/// Handles `feat.`, `ft.`, `featuring` (case-insensitive, word-bounded), `,`,
/// and `&`, deduplicating case-insensitively while preserving first-seen order
/// and casing.
pub fn split_artists(raw: &str) -> Vec<String> {
    let normalized = normalize_artist_name(raw);
    if normalized.is_empty() {
        return Vec::new();
    }

    let mut tokens = Vec::new();
    let mut seen = HashSet::new();

    for chunk in split_on_delimiters(&normalized) {
        let artist = normalize_artist_name(chunk);
        if artist.is_empty() {
            continue;
        }
        let key = artist.to_lowercase();
        if seen.insert(key) {
            tokens.push(artist);
        }
    }

    tokens
}

fn collapse_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn split_on_delimiters(input: &str) -> Vec<&str> {
    // First pass: split on ',' / '&' and case-insensitive word-bounded
    // feat./ft./featuring tokens at valid UTF-8 char boundaries.
    let mut parts = Vec::new();
    let mut start = 0;
    let mut iter = input.char_indices();

    while let Some((i, ch)) = iter.next() {
        if ch == ',' || ch == '&' {
            parts.push(&input[start..i]);
            start = i + ch.len_utf8();
            continue;
        }

        if let Some(len) = match_feat_token(input, i) {
            parts.push(&input[start..i]);
            start = i + len;
            // Advance iterator past the matched ASCII token.
            while let Some((next_i, _)) = iter.clone().next() {
                if next_i >= start {
                    break;
                }
                iter.next();
            }
            continue;
        }
    }

    parts.push(&input[start..]);
    parts
}

fn match_feat_token(input: &str, pos: usize) -> Option<usize> {
    const TOKENS: &[&str] = &["feat.", "ft.", "featuring"];

    // Must be preceded by start-of-string or a non-alphanumeric character (including Unicode letters).
    if let Some(prev) = input[..pos].chars().next_back() {
        if prev.is_alphanumeric() {
            return None;
        }
    }

    let rest = input.get(pos..)?;
    for token in TOKENS {
        if rest.len() >= token.len()
            && rest.is_char_boundary(token.len())
            && rest[..token.len()].eq_ignore_ascii_case(token)
        {
            let after = &rest[token.len()..];
            // Require whitespace or end-of-string after token so words like "ftw" don't match.
            if after.chars().next().is_none_or(char::is_whitespace) {
                return Some(token.len());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_topic_suffix_and_whitespace() {
        assert_eq!(normalize_artist_name("  Daft Punk - Topic  "), "Daft Punk");
        assert_eq!(normalize_artist_name("Nujabes - topic"), "Nujabes");
        assert_eq!(normalize_artist_name("The   Weeknd"), "The Weeknd");
        assert_eq!(normalize_artist_name("   "), "");
    }

    #[test]
    fn splits_artists_on_common_delimiters_and_deduplicates() {
        assert_eq!(
            split_artists("Daft Punk feat. Pharrell Williams, Nile Rodgers & daft punk - Topic"),
            vec!["Daft Punk", "Pharrell Williams", "Nile Rodgers"]
        );
        assert_eq!(
            split_artists("Artist A ft. Artist B & Artist C"),
            vec!["Artist A", "Artist B", "Artist C"]
        );
        assert_eq!(split_artists("Solo Artist - Topic"), vec!["Solo Artist"]);
        assert!(split_artists(" , & ").is_empty());
    }

    #[test]
    fn does_not_split_inside_regular_words() {
        assert_eq!(split_artists("Leftfield"), vec!["Leftfield"]);
        assert_eq!(split_artists("Daft. Punk"), vec!["Daft. Punk"]);
        assert_eq!(split_artists("Caféfeat. Mocha"), vec!["Caféfeat. Mocha"]);
        assert_eq!(
            split_artists("Björk feat. Ólafur Arnalds"),
            vec!["Björk", "Ólafur Arnalds"]
        );
    }
}
