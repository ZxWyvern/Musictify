//! User-scoped installer, shortcut creator, and uninstaller for Rustune.
//!
//! Installs Rustune binaries into a user-writable directory (default:
//! `%LOCALAPPDATA%\Programs\Rustune` on Windows, `~/.local/bin` on Linux,
//! `~/Applications/Rustune` on macOS) so no administrator privileges are
//! needed and future in-app updates & migrations stay seamless.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::net::is_symlink_or_reparse;
#[cfg(windows)]
use crate::net::quiet_command;

#[cfg(windows)]
const UNINSTALL_REG_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Rustune";

/// Options for the first-run user-scoped installer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOptions {
    pub install_dir: PathBuf,
    pub create_desktop_shortcut: bool,
    pub create_start_menu_shortcut: bool,
}

/// Summary returned after installing Rustune into the user directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    pub install_dir: PathBuf,
    pub gui_exe: PathBuf,
    pub shortcuts_created: usize,
}

/// Options for uninstalling Rustune.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallOptions {
    pub install_dir: PathBuf,
    pub data_dir: PathBuf,
    pub remove_user_data: bool,
}

/// Summary returned after uninstalling Rustune.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallReport {
    pub removed_shortcuts: usize,
    pub removed_user_data: bool,
    pub scheduled_self_cleanup: bool,
}

/// Returns the default user-scoped install directory (no admin rights required).
pub fn default_user_install_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            if !local.is_empty() {
                return PathBuf::from(local).join("Programs").join("Rustune");
            }
        }
        if let Some(appdata) = env::var_os("APPDATA") {
            if !appdata.is_empty() {
                return PathBuf::from(appdata).join("Rustune").join("bin");
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join("Applications").join("Rustune");
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(home) = env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join(".local").join("bin");
            }
        }
    }

    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Returns `true` if the running executable is already inside `install_dir`.
pub fn is_running_from_install_dir(install_dir: &Path) -> bool {
    let Ok(exe) = env::current_exe() else {
        return false;
    };
    let Some(parent) = exe.parent() else {
        return false;
    };
    paths_match(parent, install_dir)
}

fn paths_match(a: &Path, b: &Path) -> bool {
    let norm_a = fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let norm_b = fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    if cfg!(windows) {
        norm_a
            .to_string_lossy()
            .eq_ignore_ascii_case(&norm_b.to_string_lossy())
    } else {
        norm_a == norm_b
    }
}

fn is_protected_directory(dir: &Path) -> bool {
    if dir.as_os_str().is_empty() || !dir.is_absolute() || dir.parent().is_none() {
        return true;
    }

    let protected_vars = [
        "USERPROFILE",
        "HOME",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "SystemRoot",
        "WINDIR",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "CommonProgramFiles",
        "PUBLIC",
    ];
    for var in protected_vars {
        if let Some(val) = env::var_os(var).filter(|v| !v.is_empty()) {
            let p = PathBuf::from(val);
            if paths_match(dir, &p) {
                return true;
            }
            if var == "LOCALAPPDATA" && paths_match(dir, &p.join("Programs")) {
                return true;
            }
        }
    }

    if let Ok(cwd) = env::current_dir() {
        if paths_match(dir, &cwd) {
            return true;
        }
    }

    let lower = dir.to_string_lossy().to_ascii_lowercase();
    let trimmed = lower.trim_end_matches(['\\', '/']);
    matches!(
        trimmed,
        "" | "/" | "/usr" | "/bin" | "/etc" | "/var" | "/home" | "/users" | "/applications"
    )
}

fn validate_install_dir(dir: &Path) -> Result<(), String> {
    let text = dir.to_string_lossy();
    if dir.as_os_str().is_empty() || !dir.is_absolute() {
        return Err("Install directory must be an absolute path.".to_string());
    }
    if text.chars().any(|c| c.is_control() || c == '"') {
        return Err("Install directory contains invalid characters.".to_string());
    }
    if is_symlink_or_reparse(dir) {
        return Err(format!(
            "Refusing to use symlink or junction as directory: {}",
            dir.display()
        ));
    }
    if is_protected_directory(dir) {
        return Err(format!(
            "Refusing to operate on protected system or user folder: {}",
            dir.display()
        ));
    }
    Ok(())
}

fn looks_like_rustune_dir(dir: &Path, is_data_dir: bool) -> bool {
    let name_matches = dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().contains("rustune"));
    if name_matches {
        return true;
    }
    if is_data_dir {
        dir.join("rustune_library.db").is_file() || dir.join("rustune_settings.json").is_file()
    } else {
        ["rustune-gui.exe", "rustune.exe", "rustune-gui", "rustune"]
            .iter()
            .any(|bin| dir.join(bin).is_file())
    }
}

fn validate_uninstall_target(dir: &Path, is_data_dir: bool) -> Result<(), String> {
    validate_install_dir(dir)?;
    if dir.exists() && !looks_like_rustune_dir(dir, is_data_dir) {
        return Err(format!(
            "Refusing to delete {}: directory does not appear to belong to Rustune.",
            dir.display()
        ));
    }
    Ok(())
}

/// Installs the current Rustune binary (and sibling CLI/GUI binary if present)
/// into `opts.install_dir`, creates requested shortcuts, and registers the
/// Windows Add/Remove Programs uninstaller under `HKCU`.
///
/// # Errors
/// Returns an error if the current executable cannot be resolved, `install_dir`
/// fails safety validation, or copying binaries fails.
pub fn install_to_user_dir(opts: &InstallOptions) -> Result<InstallReport, String> {
    let current_exe =
        env::current_exe().map_err(|err| format!("Could not locate current executable: {err}"))?;
    let source_dir = current_exe
        .parent()
        .ok_or_else(|| "Current executable has no parent directory.".to_string())?;

    install_from_source_dir(source_dir, &current_exe, opts)
}

/// Core installer logic parameterized by `source_dir` for unit testing.
///
/// # Errors
/// Returns an error if `opts.install_dir` fails path validation or if creating
/// the directory / copying binaries fails.
pub fn install_from_source_dir(
    source_dir: &Path,
    current_exe: &Path,
    opts: &InstallOptions,
) -> Result<InstallReport, String> {
    validate_install_dir(&opts.install_dir)?;

    fs::create_dir_all(&opts.install_dir).map_err(|err| {
        format!(
            "Could not create install directory {}: {err}",
            opts.install_dir.display()
        )
    })?;
    if is_symlink_or_reparse(&opts.install_dir) {
        return Err("Install directory resolved to a symlink or junction.".to_string());
    }

    let gui_name = if cfg!(target_os = "windows") {
        "rustune-gui.exe"
    } else {
        "rustune-gui"
    };
    let cli_name = if cfg!(target_os = "windows") {
        "rustune.exe"
    } else {
        "rustune"
    };

    let mut installed_gui = opts.install_dir.join(gui_name);
    let mut copied_any = false;

    for bin_name in [gui_name, cli_name] {
        let src = source_dir.join(bin_name);
        if src.is_file() && !is_symlink_or_reparse(&src) {
            let dst = opts.install_dir.join(bin_name);
            if is_symlink_or_reparse(&dst) {
                return Err(format!("Refusing to overwrite symlink {}", dst.display()));
            }
            if !paths_match(&src, &dst) {
                fs::copy(&src, &dst).map_err(|err| {
                    format!(
                        "Could not copy {} to {}: {err}",
                        src.display(),
                        dst.display()
                    )
                })?;
            }
            if bin_name == gui_name {
                installed_gui = dst;
            }
            copied_any = true;
        }
    }

    if !copied_any && !is_symlink_or_reparse(current_exe) {
        if let Some(file_name) = current_exe.file_name() {
            let dst = opts.install_dir.join(file_name);
            if is_symlink_or_reparse(&dst) {
                return Err(format!("Refusing to overwrite symlink {}", dst.display()));
            }
            if !paths_match(current_exe, &dst) {
                fs::copy(current_exe, &dst).map_err(|err| {
                    format!(
                        "Could not copy {} to {}: {err}",
                        current_exe.display(),
                        dst.display()
                    )
                })?;
            }
            installed_gui = dst;
        }
    }

    #[cfg(target_os = "windows")]
    let mut shortcuts_created = 0usize;
    #[cfg(not(target_os = "windows"))]
    let shortcuts_created = 0usize;
    #[cfg(target_os = "windows")]
    {
        if opts.create_start_menu_shortcut {
            if let Some(start_menu) = start_menu_shortcut_path() {
                if create_windows_shortcut(&start_menu, &installed_gui, &opts.install_dir).is_ok() {
                    shortcuts_created += 1;
                }
            }
        }
        if opts.create_desktop_shortcut {
            if let Some(desktop) = desktop_shortcut_path() {
                if create_windows_shortcut(&desktop, &installed_gui, &opts.install_dir).is_ok() {
                    shortcuts_created += 1;
                }
            }
        }
        let _ = register_windows_uninstaller(&opts.install_dir, &installed_gui);
    }

    Ok(InstallReport {
        install_dir: opts.install_dir.clone(),
        gui_exe: installed_gui,
        shortcuts_created,
    })
}

/// Removes shortcuts, Windows `HKCU` uninstall registry entry, installed
/// binaries, and optionally user data (`%APPDATA%\Rustune`).
///
/// # Errors
/// Returns an error if `opts.install_dir` or `opts.data_dir` fails safety
/// validation or if deleting the directory fails.
pub fn uninstall_rustune(opts: &UninstallOptions) -> Result<UninstallReport, String> {
    validate_uninstall_target(&opts.install_dir, false)?;
    if opts.remove_user_data {
        validate_uninstall_target(&opts.data_dir, true)?;
    }

    #[cfg(target_os = "windows")]
    let mut removed_shortcuts = 0usize;
    #[cfg(not(target_os = "windows"))]
    let removed_shortcuts = 0usize;

    #[cfg(target_os = "windows")]
    {
        for shortcut in [start_menu_shortcut_path(), desktop_shortcut_path()]
            .into_iter()
            .flatten()
        {
            if !is_symlink_or_reparse(&shortcut)
                && shortcut.is_file()
                && fs::remove_file(&shortcut).is_ok()
            {
                removed_shortcuts += 1;
            }
        }
        let _ = quiet_command("reg.exe")
            .args(["delete", UNINSTALL_REG_KEY, "/f"])
            .output();
    }

    let mut removed_user_data = false;
    if opts.remove_user_data && opts.data_dir.is_dir() && !is_symlink_or_reparse(&opts.data_dir) {
        fs::remove_dir_all(&opts.data_dir).map_err(|err| {
            format!(
                "Could not remove user data directory {}: {err}",
                opts.data_dir.display()
            )
        })?;
        removed_user_data = true;
    }

    let mut scheduled_self_cleanup = false;
    if opts.install_dir.is_dir() && !is_symlink_or_reparse(&opts.install_dir) {
        let running_inside = is_running_from_install_dir(&opts.install_dir);
        if running_inside {
            scheduled_self_cleanup = schedule_delayed_dir_removal(&opts.install_dir);
        } else {
            fs::remove_dir_all(&opts.install_dir).map_err(|err| {
                format!(
                    "Could not remove install directory {}: {err}",
                    opts.install_dir.display()
                )
            })?;
        }
    }

    Ok(UninstallReport {
        removed_shortcuts,
        removed_user_data,
        scheduled_self_cleanup,
    })
}

#[cfg(target_os = "windows")]
fn start_menu_shortcut_path() -> Option<PathBuf> {
    let appdata = env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Rustune.lnk"),
    )
}

#[cfg(target_os = "windows")]
fn desktop_shortcut_path() -> Option<PathBuf> {
    let profile = env::var_os("USERPROFILE")?;
    Some(PathBuf::from(profile).join("Desktop").join("Rustune.lnk"))
}

#[cfg(target_os = "windows")]
fn create_windows_shortcut(
    shortcut_path: &Path,
    target_exe: &Path,
    working_dir: &Path,
) -> Result<(), String> {
    if let Some(parent) = shortcut_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let script = concat!(
        "$ws = New-Object -ComObject WScript.Shell; ",
        "$s = $ws.CreateShortcut($env:RUSTUNE_SHORTCUT); ",
        "$s.TargetPath = $env:RUSTUNE_TARGET; ",
        "$s.WorkingDirectory = $env:RUSTUNE_WORKDIR; ",
        "$s.IconLocation = $env:RUSTUNE_TARGET; ",
        "$s.Description = 'Rustune Offline-First Music Player'; ",
        "$s.Save()"
    );
    let output = quiet_command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("RUSTUNE_SHORTCUT", shortcut_path)
        .env("RUSTUNE_TARGET", target_exe)
        .env("RUSTUNE_WORKDIR", working_dir)
        .output()
        .map_err(|err| format!("Could not create shortcut: {err}"))?;

    if !output.status.success() {
        return Err("Shortcut creation failed.".to_string());
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn register_windows_uninstaller(install_dir: &Path, gui_exe: &Path) -> Result<(), String> {
    let uninstall_cmd = format!("\"{}\" --uninstall", gui_exe.display());
    let install_loc = install_dir.to_string_lossy().into_owned();
    let icon_loc = gui_exe.to_string_lossy().into_owned();
    let version = env!("CARGO_PKG_VERSION");

    let entries = [
        ("DisplayName", "Rustune"),
        ("DisplayVersion", version),
        ("Publisher", "ZxWyvern / Rustune"),
        ("InstallLocation", install_loc.as_str()),
        ("DisplayIcon", icon_loc.as_str()),
        ("UninstallString", uninstall_cmd.as_str()),
    ];

    for (name, value) in entries {
        let _ = quiet_command("reg.exe")
            .args([
                "add",
                UNINSTALL_REG_KEY,
                "/v",
                name,
                "/t",
                "REG_SZ",
                "/d",
                value,
                "/f",
            ])
            .output();
    }
    Ok(())
}

fn schedule_delayed_dir_removal(dir: &Path) -> bool {
    if validate_uninstall_target(dir, false).is_err() {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        let script = concat!(
            "Start-Sleep -Milliseconds 900; ",
            "$d = $env:RUSTUNE_CLEANUP_DIR; ",
            "if ($d -and (Test-Path -LiteralPath $d)) { ",
            "$item = Get-Item -LiteralPath $d -Force; ",
            "if (-not ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { ",
            "Remove-Item -LiteralPath $d -Recurse -Force -ErrorAction SilentlyContinue ",
            "} }"
        );
        quiet_command("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("RUSTUNE_CLEANUP_DIR", dir)
            .spawn()
            .is_ok()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = dir;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn install_and_uninstall_round_trip_without_touching_data_by_default() {
        let root = tempdir().expect("tempdir");
        let src_dir = root.path().join("portable");
        let install_dir = root.path().join("UserPrograms").join("Rustune");
        let data_dir = root.path().join("AppData").join("Rustune");

        fs::create_dir_all(&src_dir).expect("create src_dir");
        fs::create_dir_all(&data_dir).expect("create data_dir");
        fs::write(data_dir.join("rustune_library.db"), b"keep-my-music").expect("write db");

        let gui_name = if cfg!(target_os = "windows") {
            "rustune-gui.exe"
        } else {
            "rustune-gui"
        };
        let src_gui = src_dir.join(gui_name);
        fs::write(&src_gui, b"gui-binary").expect("write gui");

        let report = install_from_source_dir(
            &src_dir,
            &src_gui,
            &InstallOptions {
                install_dir: install_dir.clone(),
                create_desktop_shortcut: false,
                create_start_menu_shortcut: false,
            },
        )
        .expect("install should succeed");
        assert!(report.gui_exe.is_file());

        // Uninstall keeping user data
        uninstall_rustune(&UninstallOptions {
            install_dir: install_dir.clone(),
            data_dir: data_dir.clone(),
            remove_user_data: false,
        })
        .expect("uninstall should succeed");
        assert!(!install_dir.exists());
        assert!(data_dir.join("rustune_library.db").is_file());
    }

    #[test]
    fn uninstall_rejects_protected_or_unrelated_directories() {
        let root = tempdir().expect("tempdir");
        let unrelated = root.path().join("SomeUserDocs");
        fs::create_dir_all(&unrelated).expect("create unrelated dir");
        fs::write(unrelated.join("important.txt"), b"keep").expect("write user file");

        let err = uninstall_rustune(&UninstallOptions {
            install_dir: unrelated.clone(),
            data_dir: root.path().join("RustuneData"),
            remove_user_data: false,
        })
        .expect_err("unrelated directory must be rejected");
        assert!(err.contains("does not appear to belong to Rustune"));
        assert!(unrelated.join("important.txt").is_file());

        let rel_err = uninstall_rustune(&UninstallOptions {
            install_dir: PathBuf::from("relative/Rustune"),
            data_dir: root.path().join("RustuneData"),
            remove_user_data: false,
        })
        .expect_err("relative path must be rejected");
        assert!(rel_err.contains("absolute"));

        if let Some(local) = env::var_os("LOCALAPPDATA") {
            let protected = PathBuf::from(local);
            let prot_err = uninstall_rustune(&UninstallOptions {
                install_dir: protected,
                data_dir: root.path().join("RustuneData"),
                remove_user_data: false,
            })
            .expect_err("LOCALAPPDATA must be rejected");
            assert!(prot_err.contains("protected"));
        }
    }
}
