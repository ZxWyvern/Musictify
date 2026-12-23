//! Workspace architectural dependency and security boundary tests (Audit P2).
//!
//! Enforces:
//! - Crate dependency isolation (`rustune-audio` free of `tokio`/`rustune-ui`,
//!   `rustune-core` free of internal crates/`tokio`/`rusqlite`, no non-UI crate
//!   depending on `rustune-ui`).
//! - Serialization and fail-closed security invariants (`AppSettings`,
//!   `QueueConfig`, `BackupManifest` traversal rejection & secret exclusion).
//! - Source-level isolation (`crates/audio/src` free of `tokio::` and
//!   `crates/ui/src` free of raw SQLite maintenance bypasses).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rustune_core::AppConfig;
use rustune_downloader::QueueConfig;
use rustune_library::backup::{
    export_musicbak, import_musicbak, BackupManifest, MUSICBAK_FORMAT_VERSION,
};
use rustune_library::LibraryDb;
use rustune_ui::settings::AppSettings;
use serde_json::Value;

const FORBIDDEN_SECRET_KEY_FRAGMENTS: &[&str] = &[
    "credential",
    "cookie",
    "token",
    "secret",
    "password",
    "passwd",
    "api_key",
    "apikey",
    "session_id",
    "auth_header",
];

fn workspace_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .expect("workspace root should resolve from CARGO_MANIFEST_DIR");
    assert!(
        root.join("Cargo.toml").is_file(),
        "expected workspace Cargo.toml at {}",
        root.display()
    );
    root
}

fn read_crate_manifest(root: &Path, crate_dir: &str) -> String {
    let path = root.join("crates").join(crate_dir).join("Cargo.toml");
    fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double {
            match ch {
                '\\' => escaped = true,
                '"' => in_double = false,
                _ => {}
            }
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        match ch {
            '"' => in_double = true,
            '\'' => in_single = true,
            '#' => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote_toml_ident(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn split_toml_path(header: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    for (idx, ch) in header.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double {
            match ch {
                '\\' => escaped = true,
                '"' => in_double = false,
                _ => {}
            }
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        match ch {
            '"' => in_double = true,
            '\'' => in_single = true,
            '.' => {
                let seg = header[start..idx].trim();
                if !seg.is_empty() {
                    parts.push(unquote_toml_ident(seg));
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = header[start..].trim();
    if !tail.is_empty() {
        parts.push(unquote_toml_ident(tail));
    }
    parts
}

fn is_dep_section_name(seg: &str) -> bool {
    matches!(
        seg,
        "dependencies" | "dev-dependencies" | "build-dependencies"
    )
}

enum SectionKind {
    None,
    DepTable,
    DepSubtable(String),
}

fn classify_toml_header(header: &str) -> SectionKind {
    let parts = split_toml_path(header);
    match parts.as_slice() {
        [sec] if is_dep_section_name(sec) => SectionKind::DepTable,
        [sec, pkg, ..] if is_dep_section_name(sec) => SectionKind::DepSubtable(pkg.clone()),
        [target, _, sec] if target == "target" && is_dep_section_name(sec) => SectionKind::DepTable,
        [target, _, sec, pkg, ..] if target == "target" && is_dep_section_name(sec) => {
            SectionKind::DepSubtable(pkg.clone())
        }
        _ => SectionKind::None,
    }
}

fn update_nesting_depth(text: &str, depth: &mut usize) {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    for ch in text.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double {
            match ch {
                '\\' => escaped = true,
                '"' => in_double = false,
                _ => {}
            }
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        match ch {
            '"' => in_double = true,
            '\'' => in_single = true,
            '{' | '[' => *depth += 1,
            '}' | ']' => *depth = depth.saturating_sub(1),
            _ => {}
        }
    }
}

fn parse_cargo_dependencies(toml_src: &str) -> BTreeSet<String> {
    let mut deps = BTreeSet::new();
    let mut in_deps = false;
    let mut nesting_depth = 0usize;

    for raw_line in toml_src.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }

        if nesting_depth == 0 && line.starts_with('[') && line.ends_with(']') {
            let inner = line.trim_start_matches('[').trim_end_matches(']').trim();
            if line.starts_with("[[") {
                in_deps = false;
                continue;
            }
            match classify_toml_header(inner) {
                SectionKind::None => in_deps = false,
                SectionKind::DepTable => in_deps = true,
                SectionKind::DepSubtable(pkg) => {
                    in_deps = true;
                    deps.insert(pkg);
                }
            }
            continue;
        }

        if !in_deps {
            continue;
        }

        if nesting_depth == 0 {
            if let Some((lhs, rhs)) = line.split_once('=') {
                if let Some(pkg) = split_toml_path(lhs.trim()).into_iter().next() {
                    deps.insert(pkg);
                }
                update_nesting_depth(rhs, &mut nesting_depth);
            }
        } else {
            update_nesting_depth(line, &mut nesting_depth);
        }
    }

    deps
}

fn assert_no_forbidden_json_keys(value: &Value, allowed_keys: &[&str], context: &str) {
    match value {
        Value::Object(map) => {
            for (key, val) in map {
                let lower = key.to_ascii_lowercase();
                let is_allowed = allowed_keys
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(key));
                if !is_allowed {
                    for forbidden in FORBIDDEN_SECRET_KEY_FRAGMENTS {
                        assert!(
                            !lower.contains(forbidden),
                            "{context}: serialized JSON must not expose secret/credential key '{key}' (matched '{forbidden}')"
                        );
                    }
                }
                assert_no_forbidden_json_keys(val, allowed_keys, context);
            }
        }
        Value::Array(items) => {
            for item in items {
                assert_no_forbidden_json_keys(item, allowed_keys, context);
            }
        }
        _ => {}
    }
}

fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("failed to read directory {}: {err}", dir.display()));
    for entry in entries {
        let entry = entry.expect("directory entry should be readable");
        let path = entry.path();
        if path.is_dir() {
            collect_rust_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn strip_rust_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    let mut block_depth = 0usize;

    while i < len {
        if block_depth > 0 {
            if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_depth += 1;
                i += 2;
            } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                i += 2;
                if block_depth == 0 {
                    out.push(' ');
                }
            } else {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            continue;
        }

        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            block_depth = 1;
            i += 2;
            continue;
        }

        if bytes[i] == b'"' {
            out.push('"');
            i += 1;
            while i < len {
                let ch = src[i..].chars().next().expect("valid utf-8 char");
                out.push(ch);
                i += ch.len_utf8();
                if ch == '\\' && i < len {
                    let esc = src[i..].chars().next().expect("valid utf-8 char");
                    out.push(esc);
                    i += esc.len_utf8();
                } else if ch == '"' {
                    break;
                }
            }
            continue;
        }

        // Preserve single-character literals like `'/'` so slashes inside them
        // are not mistaken for comment openers, without consuming lifetimes like `'a`.
        if bytes[i] == b'\'' {
            if let Some(after_open) = src[i + 1..].chars().next() {
                if after_open == '\\' {
                    let rest = &src[i + 1 + after_open.len_utf8()..];
                    if let Some(esc) = rest.chars().next() {
                        let after_esc = i + 1 + after_open.len_utf8() + esc.len_utf8();
                        if after_esc < len && bytes[after_esc] == b'\'' {
                            out.push_str(&src[i..=after_esc]);
                            i = after_esc + 1;
                            continue;
                        }
                    }
                } else {
                    let after_ch = i + 1 + after_open.len_utf8();
                    if after_ch < len && bytes[after_ch] == b'\'' {
                        out.push_str(&src[i..=after_ch]);
                        i = after_ch + 1;
                        continue;
                    }
                }
            }
        }

        let ch = src[i..].chars().next().expect("valid utf-8 char");
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

#[test]
fn audio_crate_has_no_tokio_or_ui_dependencies() {
    let root = workspace_root();
    let deps = parse_cargo_dependencies(&read_crate_manifest(&root, "audio"));

    assert!(
        !deps.contains("tokio"),
        "rustune-audio/Cargo.toml must NOT depend on tokio; found deps: {deps:?}"
    );
    assert!(
        !deps.contains("rustune-ui"),
        "rustune-audio/Cargo.toml must NOT depend on rustune-ui; found deps: {deps:?}"
    );
}

#[test]
fn core_crate_has_zero_internal_tokio_or_rusqlite_dependencies() {
    let root = workspace_root();
    let deps = parse_cargo_dependencies(&read_crate_manifest(&root, "core"));

    let forbidden_internal = [
        "rustune-core",
        "rustune-audio",
        "rustune-library",
        "rustune-downloader",
        "rustune-sync",
        "rustune-stats",
        "rustune-platform",
        "rustune-ui",
    ];

    for dep in &deps {
        assert!(
            !dep.starts_with("rustune-") && !forbidden_internal.contains(&dep.as_str()),
            "rustune-core/Cargo.toml must not depend on internal workspace crate '{dep}'; found deps: {deps:?}"
        );
    }

    for forbidden in ["tokio", "rusqlite", "cpal"] {
        assert!(
            !deps.contains(forbidden),
            "rustune-core/Cargo.toml must NOT depend on '{forbidden}'; found deps: {deps:?}"
        );
    }
}

#[test]
fn non_ui_crates_never_depend_on_rustune_ui() {
    let root = workspace_root();
    let non_ui_crates = [
        "core",
        "audio",
        "library",
        "downloader",
        "sync",
        "stats",
        "platform",
    ];

    for crate_dir in non_ui_crates {
        let deps = parse_cargo_dependencies(&read_crate_manifest(&root, crate_dir));
        assert!(
            !deps.contains("rustune-ui"),
            "crates/{crate_dir}/Cargo.toml must NOT depend on rustune-ui; found deps: {deps:?}"
        );
    }
}

#[test]
fn app_settings_serialized_json_contains_no_credential_fields() {
    let default_json =
        serde_json::to_value(AppSettings::default()).expect("default AppSettings should serialize");
    assert_no_forbidden_json_keys(&default_json, &[], "AppSettings::default()");

    let populated = AppSettings {
        library_roots: vec!["D:/Music".to_string()],
        download_dir: "D:/Music/Downloads".to_string(),
        offline_strict: true,
        consent_accepted: false,
        setup_completed: true,
        install_dir: "C:/Users/Test/AppData/Local/Programs/Rustune".to_string(),
    };
    let populated_json =
        serde_json::to_value(&populated).expect("populated AppSettings should serialize");
    assert_no_forbidden_json_keys(&populated_json, &[], "AppSettings");

    let defaults = AppSettings::default();
    assert!(
        defaults.offline_strict,
        "AppSettings::default() must enable offline_strict by default"
    );
    assert!(
        !defaults.consent_accepted,
        "AppSettings::default() must keep consent_accepted = false (fail-closed)"
    );
}

#[test]
fn downloader_queue_config_defaults_are_fail_closed() {
    let config = QueueConfig::default();
    assert!(
        !config.consent_accepted,
        "QueueConfig::default().consent_accepted must be false (fail-closed)"
    );
    assert!(
        config.offline_strict,
        "QueueConfig::default().offline_strict must be true (fail-closed)"
    );
}

#[test]
fn backup_manifest_rejects_traversal_and_contains_no_credential_fields() {
    let temp = tempfile::tempdir().expect("tempdir");
    let src_db_path = temp.path().join("library.db");
    let db = LibraryDb::open(&src_db_path).expect("open source LibraryDb");
    let bundle_dir = temp.path().join("portable.musicbak");

    let manifest = export_musicbak(&db, &bundle_dir, &AppConfig::default())
        .expect("export_musicbak should succeed");
    assert!(
        !manifest.contains_credentials,
        "exported BackupManifest must set contains_credentials = false"
    );

    let manifest_json =
        serde_json::to_value(&manifest).expect("BackupManifest should serialize to JSON");
    assert_eq!(
        manifest_json.get("contains_credentials"),
        Some(&Value::Bool(false)),
        "BackupManifest JSON must explicitly report contains_credentials = false"
    );
    assert_no_forbidden_json_keys(&manifest_json, &["contains_credentials"], "BackupManifest");

    let exported_config_raw =
        fs::read_to_string(bundle_dir.join("config.json")).expect("config.json should exist");
    let exported_config_json: Value =
        serde_json::from_str(&exported_config_raw).expect("config.json should be valid JSON");
    assert_no_forbidden_json_keys(&exported_config_json, &[], "backup config.json");

    // Verify traversal and credential-bearing manifests are rejected without touching target DB.
    let target_db = temp.path().join("live.db");
    fs::write(&target_db, b"existing-library-db").expect("seed target db");

    let bad_manifests = [
        BackupManifest {
            format_version: MUSICBAK_FORMAT_VERSION,
            schema_version: manifest.schema_version,
            created_at_ms: 0,
            contains_credentials: true,
            db_filename: "library.db".to_string(),
            config_filename: "config.json".to_string(),
        },
        BackupManifest {
            format_version: MUSICBAK_FORMAT_VERSION,
            schema_version: manifest.schema_version,
            created_at_ms: 0,
            contains_credentials: false,
            db_filename: "../escape.db".to_string(),
            config_filename: "config.json".to_string(),
        },
        BackupManifest {
            format_version: MUSICBAK_FORMAT_VERSION,
            schema_version: manifest.schema_version,
            created_at_ms: 0,
            contains_credentials: false,
            db_filename: "library.db".to_string(),
            config_filename: "../secrets.json".to_string(),
        },
        BackupManifest {
            format_version: MUSICBAK_FORMAT_VERSION,
            schema_version: manifest.schema_version,
            created_at_ms: 0,
            contains_credentials: false,
            db_filename: "nested/library.db".to_string(),
            config_filename: "config.json".to_string(),
        },
        BackupManifest {
            format_version: MUSICBAK_FORMAT_VERSION,
            schema_version: manifest.schema_version,
            created_at_ms: 0,
            contains_credentials: false,
            db_filename: "library.db".to_string(),
            config_filename: "nested\\config.json".to_string(),
        },
    ];

    let poisoned_bundle = temp.path().join("poisoned.musicbak");
    fs::create_dir_all(&poisoned_bundle).expect("create poisoned bundle dir");
    fs::copy(
        bundle_dir.join("library.db"),
        poisoned_bundle.join("library.db"),
    )
    .expect("copy valid db");

    for (idx, bad) in bad_manifests.iter().enumerate() {
        let raw = serde_json::to_string(bad).expect("serialize bad manifest");
        fs::write(poisoned_bundle.join("manifest.json"), raw).expect("write bad manifest");
        let res = import_musicbak(&poisoned_bundle, &target_db);
        assert!(
            res.is_err(),
            "import_musicbak must reject invalid manifest case #{idx}: {bad:?}"
        );
        assert_eq!(
            fs::read(&target_db).expect("read target db"),
            b"existing-library-db",
            "rejected import must leave existing target DB untouched (case #{idx})"
        );
    }
}

#[test]
fn ui_src_does_not_bypass_library_db_with_raw_sqlite_maintenance() {
    let root = workspace_root();
    let ui_src = root.join("crates").join("ui").join("src");
    let mut files = Vec::new();
    collect_rust_files(&ui_src, &mut files);
    assert!(
        !files.is_empty(),
        "expected Rust source files in {}",
        ui_src.display()
    );

    for file in files {
        let src = fs::read_to_string(&file)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", file.display()));
        let code_only = strip_rust_comments(&src);
        let lower = code_only.to_ascii_lowercase();

        assert!(
            !lower.contains("vacuum"),
            "{} must not issue raw VACUUM statements; delegate to rustune-library",
            file.display()
        );
        assert!(
            !lower.contains("wal_checkpoint"),
            "{} must not issue raw PRAGMA wal_checkpoint statements; delegate to rustune-library",
            file.display()
        );
        assert!(
            !code_only.contains("rusqlite::"),
            "{} must not call rusqlite directly; delegate to rustune-library",
            file.display()
        );
    }
}

#[test]
fn audio_sources_contain_no_tokio_usage() {
    let root = workspace_root();
    let audio_src = root.join("crates").join("audio").join("src");
    let output_rs = audio_src.join("output.rs");
    assert!(
        output_rs.is_file(),
        "expected audio callback source at {}",
        output_rs.display()
    );

    let mut files = Vec::new();
    collect_rust_files(&audio_src, &mut files);
    assert!(
        !files.is_empty(),
        "expected Rust source files in {}",
        audio_src.display()
    );

    for file in files {
        let src = fs::read_to_string(&file)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", file.display()));
        let code_only = strip_rust_comments(&src);

        assert!(
            !code_only.contains("tokio::"),
            "{} must not reference tokio:: on the audio path",
            file.display()
        );
        assert!(
            !code_only.contains("use tokio"),
            "{} must not import tokio on the audio path",
            file.display()
        );
    }
}

#[test]
fn cargo_toml_parser_handles_workspace_and_subtable_syntax() {
    let sample = r#"
[package]
name = "sample"

[workspace.dependencies]
tokio = "1"

[dependencies]
rustune-core.workspace = true
serde = {
    version = "1",
    features = ["derive"]
}
# commented-out-dep = "0.1"

[dependencies.ringbuf]
workspace = true

[target.'cfg(windows)'.dependencies]
winapi = "0.3"
"#;

    let deps = parse_cargo_dependencies(sample);
    assert!(deps.contains("rustune-core"));
    assert!(deps.contains("serde"));
    assert!(deps.contains("ringbuf"));
    assert!(deps.contains("winapi"));
    assert!(!deps.contains("tokio"));
    assert!(!deps.contains("commented-out-dep"));
    assert!(!deps.contains("version"));
    assert!(!deps.contains("features"));
}
