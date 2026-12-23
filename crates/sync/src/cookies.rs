/// Allowed cookie domains for YouTube Music synchronization.
const ALLOWED_COOKIE_DOMAINS: &[&str] = &["music.youtube.com", ".youtube.com"];

fn is_allowed_domain(domain: &str) -> bool {
    let normalized = domain.trim().to_ascii_lowercase();
    ALLOWED_COOKIE_DOMAINS
        .iter()
        .any(|allowed| normalized == *allowed)
}

fn has_forbidden_control_chars(s: &str) -> bool {
    s.chars().any(|c| c.is_control() && c != '\t')
}

/// Filters raw cookies in either Netscape cookie-file format or HTTP `Cookie:` header format.
///
/// For Netscape lines (7 tab-separated columns), keeps ONLY rows whose domain column is
/// strictly `music.youtube.com` or `.youtube.com` and drops all other domains immediately.
///
/// For HTTP header lines (`name=value; name2=value2`), keeps the header only if every
/// explicit `domain=` attribute (if any) matches the YouTube Music allowlist.
///
/// Returns the sanitized cookie payload (empty string if nothing survived filtering).
pub fn filter_youtube_cookies(raw_netscape_or_header: &str) -> String {
    let is_netscape_payload = raw_netscape_or_header.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.contains('\t')
            || trimmed.starts_with("# Netscape")
            || trimmed.starts_with("# HTTP Cookie")
            || trimmed.starts_with("#HttpOnly_")
    });

    let mut kept_lines: Vec<String> = Vec::new();

    for line in raw_netscape_or_header.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || has_forbidden_control_chars(trimmed) {
            continue;
        }

        // Netscape comment lines are dropped unless they are #HttpOnly_ prefixed cookie rows.
        if trimmed.starts_with('#') && !trimmed.starts_with("#HttpOnly_") {
            continue;
        }

        let (prefix, effective) = if let Some(rest) = trimmed.strip_prefix("#HttpOnly_") {
            ("#HttpOnly_", rest)
        } else {
            ("", trimmed)
        };

        let cols: Vec<&str> = effective.split('\t').collect();
        if cols.len() >= 7 {
            let domain = cols[0];
            let name = cols[5].trim();
            if !name.is_empty() && is_allowed_domain(domain) {
                kept_lines.push(format!("{prefix}{effective}"));
            }
            continue;
        }

        // Never fall back to HTTP header parsing for malformed Netscape payloads.
        if !is_netscape_payload && !effective.contains('\t') {
            let header_value = effective
                .strip_prefix("Cookie:")
                .or_else(|| effective.strip_prefix("cookie:"))
                .unwrap_or(effective)
                .trim();

            let mut domain_ok = true;
            let mut pairs: Vec<&str> = Vec::new();
            for part in header_value.split(';') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                if let Some((k, v)) = p.split_once('=') {
                    let key = k.trim();
                    if key.is_empty() || key.chars().any(char::is_whitespace) {
                        continue;
                    }
                    if key.eq_ignore_ascii_case("domain") {
                        if !is_allowed_domain(v) {
                            domain_ok = false;
                            break;
                        }
                        continue;
                    }
                    pairs.push(p);
                }
            }

            if domain_ok && !pairs.is_empty() {
                kept_lines.push(pairs.join("; "));
            }
        }
    }

    kept_lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_youtube_domains_in_netscape_format() {
        let raw = "\
# Netscape HTTP Cookie File
.google.com\tTRUE\t/\tTRUE\t1800000000\tSID\tgoogle-secret
.youtube.com\tTRUE\t/\tTRUE\t1800000000\tSAPISID\tyt-sapisid
music.youtube.com\tFALSE\t/\tTRUE\t1800000000\t__Secure-3PAPISID\tytm-secret
#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1800000000\tLOGIN_INFO\tlogin-val
.accounts.google.com\tTRUE\t/\tTRUE\t1800000000\tLSID\taccounts-secret
.example.com\tTRUE\t/\tTRUE\t1800000000\tTRACK\tevil-val
";
        let filtered = filter_youtube_cookies(raw);
        assert!(filtered.contains("SAPISID\tyt-sapisid"));
        assert!(filtered.contains("music.youtube.com\tFALSE"));
        assert!(filtered.contains("#HttpOnly_.youtube.com"));
        assert!(!filtered.contains("google-secret"));
        assert!(!filtered.contains("accounts-secret"));
        assert!(!filtered.contains("evil-val"));
    }

    #[test]
    fn filters_http_cookie_header_with_disallowed_domain() {
        let ok = filter_youtube_cookies("Cookie: SAPISID=abc; Domain=.youtube.com; PREF=1");
        assert_eq!(ok, "SAPISID=abc; PREF=1");

        let blocked = filter_youtube_cookies("Cookie: SID=secret; Domain=.google.com");
        assert!(blocked.is_empty());
    }

    #[test]
    fn drops_all_unrelated_cookies() {
        let raw = ".facebook.com\tTRUE\t/\tTRUE\t1800000000\tc_user\t123\n";
        assert!(filter_youtube_cookies(raw).is_empty());
    }

    #[test]
    fn blocks_malformed_netscape_fallback_and_multi_domain_header_bypass() {
        // Malformed 4-column Netscape line for .google.com must not fall back to HTTP header mode.
        let malformed_netscape = ".google.com\tTRUE\tSID\tgoogle-secret\n\
            music.youtube.com\tTRUE\t/\tTRUE\t1800000000\tSAPISID\tyt-secret";
        let out = filter_youtube_cookies(malformed_netscape);
        assert!(!out.contains("google-secret"));
        assert!(out.contains("yt-secret"));

        // Second allowed Domain= must not override an earlier disallowed Domain=.
        let multi_domain = "Cookie: SID=secret; Domain=.google.com; Domain=.youtube.com";
        assert!(filter_youtube_cookies(multi_domain).is_empty());

        // Control characters / NUL bytes must be dropped.
        assert!(filter_youtube_cookies("Cookie: SAPISID=abc\0def").is_empty());
    }
}
