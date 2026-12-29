// No console window in release on Windows; keep it in debug for live logs.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[macro_use]
mod log;

// Portable core — compiles on every platform.
mod activity;
mod autostart;
mod bridge;
mod config;
mod context;
mod db;
mod desktop;
mod events;
// Foreground-app capture + rules-based classification into projects.
mod foreground;
mod idle;
mod inactivity;
mod privacy;
mod rules;
// "Keep running" relaunch is a Windows scheduled-task concept; on macOS the
// LaunchAgent's KeepAlive (see `autostart`) covers it, so the module is Win-only.
#[cfg(windows)]
mod keepalive;
mod media;
mod paths;
mod secret;
mod signin;
mod sync;
mod update;
mod working_hours;

// Shared clock/idle/after-hours policy both platform UI layers drive.
mod engine;

// Windows UI layer: hidden Win32 window + message loop, tray, native settings.
#[cfg(windows)]
mod flyout;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod window;

// macOS UI layer: NSApplication run loop, status-bar item, workspace observers.
#[cfg(target_os = "macos")]
mod macos;

// Linux UI layer: GTK/AppIndicator tray + Wayland/logind session integration.
#[cfg(target_os = "linux")]
mod linux;

fn main() {
    logln!("clocked starting");
    if let Err(e) = run() {
        logln!("fatal: {e}");
    }
    logln!("clocked stopped");
}

#[cfg(windows)]
fn run() -> windows::core::Result<()> {
    window::run()
}

#[cfg(target_os = "macos")]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    macos::run()
}

#[cfg(target_os = "linux")]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    linux::run()
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    Err("clocked supports Windows, macOS, and Linux only".into())
}
