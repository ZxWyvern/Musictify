/// Allowed cookie domains for YouTube Music synchronization.
const ALLOWED_COOKIE_DOMAINS: &[&str] = &["music.youtube.com", ".youtube.com"];

fn is_allowed_domain(domain: &str) -> bool {
    let normalized = domain.trim().to_ascii_lowercase();
    ALLOWED_COOKIE_DOMAINS
        .iter()
        .any(|allowed| normalized == *allowed)
}

/// Filters raw cookies in either Netscape cookie-file format or HTTP `Cookie:` header format.
///
/// For Netscape lines (7 tab-separated columns), keeps ONLY rows whose domain column is
/// strictly `music.youtube.com` or `.youtube.com` and drops all other domains immediately.
///
/// For HTTP header lines (`name=value; name2=value2`), keeps the header only if it does not
/// carry an explicit disallowed `domain=` attribute.
///
/// Returns the sanitized cookie payload (empty string if nothing survived filtering).
pub fn filter_youtube_cookies(raw_netscape_or_header: &str) -> String {
    let mut kept_lines: Vec<String> = Vec::new();
    let mut saw_netscape = false;

    for line in raw_netscape_or_header.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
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
            saw_netscape = true;
            let domain = cols[0];
            if is_allowed_domain(domain) {
                kept_lines.push(format!("{prefix}{effective}"));
            }
            continue;
        }

        // If this input is not Netscape-formatted, treat it as an HTTP Cookie header line.
        if !saw_netscape {
            let header_value = effective
                .strip_prefix("Cookie:")
                .or_else(|| effective.strip_prefix("cookie:"))
                .unwrap_or(effective)
                .trim();

            let mut explicit_domain: Option<String> = None;
            let mut pairs: Vec<&str> = Vec::new();
            for part in header_value.split(';') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                if let Some((k, v)) = p.split_once('=') {
                    if k.trim().eq_ignore_ascii_case("domain") {
                        explicit_domain = Some(v.trim().to_string());
                        continue;
                    }
                    pairs.push(p);
                }
            }

            let domain_ok = match explicit_domain {
                Some(ref d) => is_allowed_domain(d),
                None => true,
            };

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
}
