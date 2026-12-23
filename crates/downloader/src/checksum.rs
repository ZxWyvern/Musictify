use sha2::{Digest, Sha256};

use crate::error::DownloadError;

/// Verifies that `bytes` match `expected_hex` using SHA-256 (case-insensitive).
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<(), DownloadError> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(DownloadError::InvalidChecksumFormat(expected));
    }

    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let actual = hex::encode(hasher.finalize());

    if actual != expected {
        return Err(DownloadError::ChecksumMismatch { expected, actual });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_matching_sha256_case_insensitive() {
        let digest = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert!(verify_sha256(b"hello", digest).is_ok());
        assert!(verify_sha256(b"hello", &digest.to_ascii_uppercase()).is_ok());
    }

    #[test]
    fn rejects_wrong_sha256() {
        let wrong = "0000000000000000000000000000000000000000000000000000000000000000";
        assert!(matches!(
            verify_sha256(b"hello", wrong),
            Err(DownloadError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn rejects_malformed_hex() {
        assert!(matches!(
            verify_sha256(b"hello", "not-a-hash"),
            Err(DownloadError::InvalidChecksumFormat(_))
        ));
    }
}
