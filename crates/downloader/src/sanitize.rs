const MAX_FILENAME_CHARS: usize = 120;

const RESERVED_WINDOWS_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_illegal_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '/' | '\\'
                | ':'
                | '*'
                | '?'
                | '"'
                | '<'
                | '>'
                | '|'
                | '\0'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// Sanitizes an untrusted filename for cross-platform safety (Windows, Linux, macOS).
///
/// - Strips path traversal sequences (`..`), slashes, backslashes, control chars, and
///   Windows-illegal characters.
/// - Neutralizes reserved Windows device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`,
///   `LPT1`-`LPT9`), even when followed by an extension (e.g. `CON.mp3`).
/// - Trims trailing dots/spaces and caps total length at 120 Unicode scalar values.
pub fn sanitize_filename(raw: &str) -> String {
    let mut cleaned = raw.replace("..", "");
    cleaned = cleaned
        .chars()
        .map(|c| if is_illegal_char(c) { '_' } else { c })
        .collect();

    // Collapse repeated underscores introduced by stripping traversal/illegal chars.
    let mut collapsed = String::with_capacity(cleaned.len());
    let mut prev_underscore = false;
    for ch in cleaned.chars() {
        if ch == '_' {
            if !prev_underscore {
                collapsed.push(ch);
            }
            prev_underscore = true;
        } else {
            collapsed.push(ch);
            prev_underscore = false;
        }
    }

    let trimmed = collapsed.trim().trim_matches(|c| c == '.' || c == ' ');
    let base = if trimmed.is_empty() {
        "untitled".to_string()
    } else {
        trimmed.to_string()
    };

    // Neutralize Windows reserved device names regardless of extension or trailing spaces.
    let (stem, ext) = match base.split_once('.') {
        Some((s, e)) => (s, Some(e)),
        None => (base.as_str(), None),
    };
    let stem_upper = stem.trim_end().to_ascii_uppercase();
    let neutralized = if RESERVED_WINDOWS_NAMES.contains(&stem_upper.as_str()) {
        match ext {
            Some(e) if !e.is_empty() => format!("_{stem}.{e}"),
            _ => format!("_{stem}"),
        }
    } else {
        base
    };

    let mut result: String = neutralized.chars().take(MAX_FILENAME_CHARS).collect();
    while result.ends_with('.') || result.ends_with(' ') {
        result.pop();
    }

    if result.is_empty() {
        "untitled".to_string()
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_path_traversal_and_separators() {
        let out = sanitize_filename("../../etc/passwd");
        assert!(!out.contains(".."));
        assert!(!out.contains('/'));
        assert!(!out.contains('\\'));
        assert_eq!(out, "_etc_passwd");
    }

    #[test]
    fn neutralizes_reserved_windows_names() {
        assert_eq!(sanitize_filename("CON.mp3"), "_CON.mp3");
        assert_eq!(sanitize_filename("nul"), "_nul");
        assert_eq!(sanitize_filename("Com1.flac"), "_Com1.flac");
        assert_eq!(sanitize_filename("LPT9.opus"), "_LPT9.opus");
    }

    #[test]
    fn caps_length_at_120_chars() {
        let long = "a".repeat(200);
        let out = sanitize_filename(&long);
        assert_eq!(out.chars().count(), 120);
    }

    #[test]
    fn strips_control_and_illegal_chars() {
        let out = sanitize_filename("Song: Best*\0Track?\n\"Live\"<1>.mp3");
        assert!(!out.chars().any(is_illegal_char));
        assert!(out.ends_with(".mp3"));
    }

    #[test]
    fn falls_back_to_untitled_when_empty() {
        assert_eq!(sanitize_filename("   ...  "), "untitled");
    }

    #[test]
    fn neutralizes_space_padded_reserved_names_and_bidi_overrides() {
        assert_eq!(sanitize_filename("CON .mp3"), "_CON .mp3");
        let spoofed = "song\u{202E}3pm.exe";
        let sanitized = sanitize_filename(spoofed);
        assert!(!sanitized.contains('\u{202E}'));
    }
}
