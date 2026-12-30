// No console window in release on Windows; keep it in debug for live logs.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[macro_use]
mod log;

// Portable core — compiles on every platform.
mod account;
mod autostart;
mod clock;
mod config;
mod db;
mod desktop;
mod events;
mod idle;
mod inactivity;
// "Keep running" relaunch is a Windows scheduled-task concept; on macOS the
// LaunchAgent's KeepAlive (see `autostart`) covers it, so the module is Win-only.
#[cfg(windows)]
mod keepalive;
mod live;
mod managed;
mod media;
mod owner;
mod paths;
// Projects: the local list and switches, and their sync.
mod projects;
mod secret;
mod signin;
mod sync;
mod update;
mod working_hours;

// Shared clock/idle/after-hours policy both platform UI layers drive.
mod engine;

// Shared by the native edge windows on Windows and macOS.
#[cfg(any(windows, target_os = "macos"))]
mod edge;
#[cfg(any(windows, target_os = "macos"))]
mod flyout_model;
#[cfg(any(windows, target_os = "macos"))]
mod icon;
#[cfg(any(windows, target_os = "macos"))]
mod palette;
#[cfg_attr(target_os = "linux", allow(dead_code))]
mod settings_model;

// Windows UI layer.
#[cfg(windows)]
mod flyout;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod time_picker;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod window;

// macOS UI layer: NSApplication run loop, status-bar item, workspace observers.
#[cfg(target_os = "macos")]
mod macos;

// Linux UI layer: GTK/AppIndicator tray + Wayland/logind session integration.
#[cfg(target_os = "linux")]
mod linux;

fn main() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        crate::log::log_line(&format!("panic: {}", info.to_string().replace('\n', " | ")));
        previous(info);
    }));

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(("project", rest)) = args.split_first().map(|(a, rest)| (a.as_str(), rest)) {
        std::process::exit(project_command(rest));
    }

    #[cfg(windows)]
    if let Some(code) = handle_cli_flags() {
        std::process::exit(code);
    }

    if let Some(path) = paths::log_file() {
        log::rotate_if_large(&path, 1024 * 1024);
    }
    logln!("clocked starting");
    if let Err(e) = run() {
        logln!("fatal: {e}");
    }
    logln!("clocked stopped");
}

/// Runs next to the tray app, so it neither takes nor needs the single-instance lock.
fn project_command(args: &[String]) -> i32 {
    #[cfg(windows)]
    unsafe {
        // A windowed program starts without the console it was typed into.
        use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
    match projects::command(args) {
        Ok(done) => {
            println!("{done}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

// Installer operations must also work while the tray app owns the mutex.
#[cfg(windows)]
fn handle_cli_flags() -> Option<i32> {
    let mut handled = false;
    let mut code = 0;
    for flag in std::env::args().skip(1) {
        let result = match flag.as_str() {
            "--enable-autostart" => crate::autostart::enable(),
            "--disable-autostart" => crate::autostart::disable(),
            "--enable-keepalive" => crate::keepalive::enable(),
            "--disable-keepalive" => crate::keepalive::disable(),
            _ => continue,
        };
        handled = true;
        if let Err(e) = result {
            logln!("{flag} failed: {e}");
            code = 1;
        }
    }
    handled.then_some(code)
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
