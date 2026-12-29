//! Filesystem locations for clocked's data, config, and log files.
//! Uses the platform data directory (`%APPDATA%\clocked\` on Windows,
//! `~/Library/Application Support/clocked` on macOS, and
//! `$XDG_DATA_HOME/clocked` on Linux).

use std::fs;
use std::path::PathBuf;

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
    assert!(log_file().unwrap().starts_with(std::env::temp_dir()));
    assert_eq!(db_file().unwrap().parent(), log_file().unwrap().parent());
}

#[cfg(not(test))]
/// Platform data directory, creating it if needed.
pub fn data_dir() -> Option<PathBuf> {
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
