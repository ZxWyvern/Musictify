use url::Url;

use crate::error::DownloadError;

const ALLOWED_HOSTS: &[&str] = &[
    "music.youtube.com",
    "youtube.com",
    "www.youtube.com",
    "m.youtube.com",
    "youtu.be",
];

// `&` is intentionally allowed: it is a normal query separator in YouTube
// share URLs (`watch?v=...&list=...`). Commands are always invoked via argv
// without a shell, so shell metacharacters do not create injection risk.
const FORBIDDEN_CHARS: &[char] = &[';', '|', '$', '`', '>', '<', '\\', '\n', '\r', '\0'];

/// Strictly validates a YouTube or YouTube Music URL.
///
/// Enforces:
/// - No control or shell-dangerous characters (including backslash)
/// - `https` scheme only and standard port (443 or omitted)
/// - Host in the exact YouTube allowlist (case-insensitive)
/// - No embedded userinfo (`user:pass@host`)
pub fn validate_youtube_url(raw: &str) -> Result<Url, DownloadError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DownloadError::InvalidUrl("URL is empty".into()));
    }

    if trimmed
        .chars()
        .any(|c| c.is_control() || FORBIDDEN_CHARS.contains(&c))
    {
        return Err(DownloadError::ForbiddenCharacters);
    }

    let parsed = Url::parse(trimmed).map_err(|e| DownloadError::InvalidUrl(e.to_string()))?;

    if parsed.scheme() != "https" {
        return Err(DownloadError::DisallowedScheme(parsed.scheme().to_string()));
    }

    if let Some(port) = parsed.port() {
        if port != 443 {
            return Err(DownloadError::InvalidUrl(format!(
                "disallowed port {port}; only standard HTTPS port 443 is permitted"
            )));
        }
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(DownloadError::InvalidUrl(
            "userinfo is not permitted in URLs".into(),
        ));
    }

    let host = parsed
        .host_str()
        .ok_or_else(|| DownloadError::InvalidUrl("missing host".into()))?
        .to_ascii_lowercase();

    if !ALLOWED_HOSTS.contains(&host.as_str()) {
        return Err(DownloadError::DisallowedHost(host));
    }

    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_youtube_urls() {
        let valid = [
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/playlist?list=PL123",
            "https://m.youtube.com/watch?v=abc123",
            "https://youtu.be/dQw4w9WgXcQ",
            "https://MUSIC.YOUTUBE.COM/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=RDdQw4w9WgXcQ&index=2",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=share-token",
        ];
        for raw in valid {
            assert!(validate_youtube_url(raw).is_ok(), "should accept {raw}");
        }
    }

    #[test]
    fn rejects_non_https_and_unknown_hosts() {
        assert!(matches!(
            validate_youtube_url("http://music.youtube.com/watch?v=abc"),
            Err(DownloadError::DisallowedScheme(_))
        ));
        assert!(matches!(
            validate_youtube_url("file:///etc/passwd"),
            Err(DownloadError::DisallowedScheme(_))
        ));
        assert!(matches!(
            validate_youtube_url("https://evil.com/watch?v=abc"),
            Err(DownloadError::DisallowedHost(_))
        ));
        assert!(matches!(
            validate_youtube_url("https://youtube.com.evil.com/watch?v=abc"),
            Err(DownloadError::DisallowedHost(_))
        ));
    }

    #[test]
    fn rejects_shell_injection_and_userinfo() {
        let bad = [
            "https://youtube.com/watch?v=abc;rm -rf /",
            "https://youtube.com/watch?v=abc|cat /etc/passwd",
            "https://youtube.com/watch?v=$(id)",
            "https://youtube.com/watch?v=`id`",
            "https://youtube.com/watch?v=abc\nwhoami",
            "https://youtube.com/watch?v=abc>out.txt",
            "https://user:pass@youtube.com/watch?v=abc",
            "https://youtube.com:8443/watch?v=abc",
            "https://youtube.com\\@evil.com/watch?v=abc",
        ];
        for raw in bad {
            assert!(validate_youtube_url(raw).is_err(), "should reject {raw}");
        }
        assert!(validate_youtube_url("https://music.youtube.com:443/watch?v=abc").is_ok());
    }
}
