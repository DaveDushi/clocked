//! Filesystem locations for clocked's data, config, and log files.
//! Uses the platform data directory (`%APPDATA%\clocked\` on Windows,
//! `~/Library/Application Support/clocked` on macOS, and
//! `$XDG_DATA_HOME/clocked` on Linux).

use std::fs;
use std::path::PathBuf;

#[cfg(all(debug_assertions, not(test)))]
fn debug_dir() -> Option<&'static std::path::Path> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| std::env::var_os("CLOCKED_DATA_DIR").map(PathBuf::from))
        .as_deref()
}

/// A debug smoke run must leave the installed application's integration alone.
#[cfg(all(debug_assertions, not(test)))]
pub fn isolated() -> bool {
    debug_dir().is_some()
}

#[cfg(any(not(debug_assertions), test))]
pub const fn isolated() -> bool {
    false
}

#[cfg(any(debug_assertions, test))]
fn isolated_dir(dir: &std::path::Path, installed: Option<&std::path::Path>) -> Option<PathBuf> {
    if dir.as_os_str().is_empty() {
        return None;
    }
    fs::create_dir_all(dir).ok()?;
    let absolute = fs::canonicalize(dir).ok()?;
    if installed.and_then(|p| fs::canonicalize(p).ok()).as_ref() == Some(&absolute) {
        return None;
    }
    Some(absolute)
}

#[cfg(test)]
pub fn data_dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| {
        std::env::temp_dir().join(format!("clocked-test-{}", uuid::Uuid::new_v4()))
    });
    fs::create_dir_all(dir).ok()?;
    Some(dir.clone())
}

#[test]
fn tests_use_a_temporary_data_directory() {
    assert!(!isolated());
    assert!(log_file().unwrap().starts_with(std::env::temp_dir()));
    assert_eq!(db_file().unwrap().parent(), log_file().unwrap().parent());
}

#[test]
fn isolated_directory_is_created_and_never_falls_back_to_installed_data() {
    let installed = data_dir().unwrap();
    let resolve = |dir: &std::path::Path| isolated_dir(dir, Some(&installed));
    let smoke = installed.join("smoke");
    assert_eq!(resolve(&smoke), Some(fs::canonicalize(&smoke).unwrap()));
    assert_eq!(resolve(&smoke.join("..")), None);
    assert_eq!(resolve(std::path::Path::new("")), None);
    let file = smoke.join("file");
    fs::write(&file, "").unwrap();
    assert_eq!(resolve(&file), None);
}

#[cfg(not(test))]
/// Platform data directory, creating it if needed.
pub fn data_dir() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(dir) = debug_dir() {
        let installed = directories::ProjectDirs::from("", "", "clocked");
        return isolated_dir(dir, installed.as_ref().map(|pd| pd.data_dir()));
    }
    let pd = directories::ProjectDirs::from("", "", "clocked")?;
    let dir = pd.data_dir().to_path_buf();
    let _ = fs::create_dir_all(&dir);
    Some(dir)
}

pub fn db_file() -> Option<PathBuf> {
    Some(data_dir()?.join("clocked.db"))
}

pub fn config_file() -> Option<PathBuf> {
    Some(data_dir()?.join("config.toml"))
}

pub fn log_file() -> Option<PathBuf> {
    Some(data_dir()?.join("clocked.log"))
}
