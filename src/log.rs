//! Minimal file logger. Since the release build has no console
//! (`windows_subsystem = "windows"`), diagnostics go to
//! `%APPDATA%\clocked\clocked.log`.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use chrono::Local;

pub fn rotate_if_large(path: &Path, max_bytes: u64) {
    if path.metadata().is_ok_and(|meta| meta.len() > max_bytes) {
        let mut old = path.as_os_str().to_owned();
        old.push(".old");
        let _ = std::fs::rename(path, old);
    }
}

pub fn log_line(msg: &str) {
    if let Some(path) = crate::paths::log_file() {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{} {}", Local::now().format("%Y-%m-%d %H:%M:%S"), msg);
        }
    }
    #[cfg(debug_assertions)]
    if !std::thread::panicking() {
        eprintln!("{msg}");
    }
}

#[macro_export]
macro_rules! logln {
    ($($arg:tt)*) => { $crate::log::log_line(&format!($($arg)*)) };
}

#[test]
fn rotation_only_replaces_the_backup_above_the_limit() {
    let dir = crate::paths::data_dir().unwrap();
    let path = dir.join("rotation.log");
    let old = dir.join("rotation.log.old");
    std::fs::write(&path, "test").unwrap();
    std::fs::write(&old, "previous").unwrap();

    rotate_if_large(&path, 5);
    rotate_if_large(&path, 4);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "test");
    assert_eq!(std::fs::read_to_string(&old).unwrap(), "previous");

    rotate_if_large(&path, 3);
    assert!(!path.exists());
    assert_eq!(std::fs::read_to_string(&old).unwrap(), "test");
}
