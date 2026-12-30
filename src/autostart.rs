//! Start-at-login, per user, no admin required.
//! - Windows: the `HKCU\...\Run` registry value.
//! - macOS: a `LaunchAgent` plist in `~/Library/LaunchAgents`.

#[cfg(windows)]
use windows_impl as platform;

#[cfg(target_os = "macos")]
use macos_impl as platform;

#[cfg(target_os = "linux")]
use linux_impl as platform;

pub fn is_enabled() -> bool {
    !crate::paths::isolated() && platform::is_enabled()
}

pub fn enable() -> std::io::Result<()> {
    if crate::paths::isolated() {
        return Ok(());
    }
    platform::enable()
}

pub fn disable() -> std::io::Result<()> {
    if crate::paths::isolated() {
        return Ok(());
    }
    platform::disable()
}

#[cfg(target_os = "macos")]
pub fn remove_stale_job() {
    if !crate::paths::isolated() {
        platform::remove_stale_job();
    }
}

/// The LaunchAgent label / Keychain-style bundle id, shared by autostart and
/// keepalive on macOS (they govern the same agent).
#[cfg(target_os = "macos")]
pub const LAUNCH_AGENT_LABEL: &str = "com.daviddusi.clocked";

#[cfg(windows)]
mod windows_impl {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
    use winreg::RegKey;

    const RUN_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "clocked";

    fn run_key() -> std::io::Result<RegKey> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_PATH, KEY_READ | KEY_WRITE)
    }

    /// True if we're registered to launch at login.
    pub fn is_enabled() -> bool {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(RUN_PATH)
            .and_then(|k| k.get_value::<String, _>(VALUE_NAME))
            .is_ok()
    }

    pub fn enable() -> std::io::Result<()> {
        let exe = std::env::current_exe()?;
        // Quote the path so spaces in the exe location are handled.
        let value = format!("\"{}\"", exe.display());
        run_key()?.set_value(VALUE_NAME, &value)
    }

    pub fn disable() -> std::io::Result<()> {
        match run_key()?.delete_value(VALUE_NAME) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    //! One LaunchAgent covers both "start at login" (`RunAtLoad`) and "keep
    //! running" (`KeepAlive` — relaunch if the app quits). launchd has no direct
    //! screen-unlock trigger like the Windows scheduled task, but RunAtLoad +
    //! KeepAlive keeps tracking alive across logout/login and app exit.

    use std::path::PathBuf;
    use std::process::Command;

    use super::LAUNCH_AGENT_LABEL;

    pub(crate) fn plist_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join("Library/LaunchAgents")
                .join(format!("{LAUNCH_AGENT_LABEL}.plist")),
        )
    }

    pub fn is_enabled() -> bool {
        plist_path().map(|p| p.exists()).unwrap_or(false)
    }

    pub fn enable() -> std::io::Result<()> {
        let exe = std::env::current_exe()?;
        let path = plist_path()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no HOME"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, plist(&exe.to_string_lossy()))?;
        // Best-effort load into the running GUI session so it takes effect now,
        // not only after the next login. Ignore "already loaded" style errors.
        let _ = Command::new("launchctl")
            .args(["load", "-w"])
            .arg(&path)
            .output();
        Ok(())
    }

    /// launchd sets XPC_SERVICE_NAME to the job's label.
    fn is_launch_agent(service: Option<&str>) -> bool {
        service == Some(LAUNCH_AGENT_LABEL)
    }

    fn quit_must_remove_job(service: Option<&str>, plist_exists: bool) -> bool {
        is_launch_agent(service) && !plist_exists
    }

    pub fn remove_stale_job() {
        let service = std::env::var("XPC_SERVICE_NAME").ok();
        if quit_must_remove_job(service.as_deref(), is_enabled()) {
            // Wait for launchd to remove the job before KeepAlive can restart us.
            if let Err(e) = Command::new("launchctl")
                .args(["remove", LAUNCH_AGENT_LABEL])
                .status()
            {
                crate::logln!("could not remove the login item job: {e}");
            }
        }
    }

    pub fn disable() -> std::io::Result<()> {
        let Some(path) = plist_path() else {
            return Ok(());
        };
        if path.exists() {
            // Unloading our own job would kill this process before the file is gone.
            // Without the file, launchd forgets the job at logout.
            if !is_launch_agent(std::env::var("XPC_SERVICE_NAME").ok().as_deref()) {
                let _ = Command::new("launchctl").arg("unload").arg(&path).output();
            }
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    fn plist(exe: &str) -> String {
        let exe = xml_escape(exe);
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
        )
    }

    #[cfg(test)]
    mod tests {
        use super::{is_launch_agent, quit_must_remove_job};

        #[test]
        fn quit_removes_the_job_only_after_start_at_login_was_turned_off() {
            assert!(quit_must_remove_job(Some("com.daviddusi.clocked"), false));
            assert!(!quit_must_remove_job(Some("com.daviddusi.clocked"), true));
            assert!(!quit_must_remove_job(
                Some("application.com.daviddusi.clocked.1.2"),
                false
            ));
            assert!(!quit_must_remove_job(Some("0"), false));
            assert!(!quit_must_remove_job(None, false));
        }

        #[test]
        fn only_the_login_item_job_counts_as_the_launch_agent() {
            assert!(is_launch_agent(Some("com.daviddusi.clocked")));
            // Started from Finder, from a terminal, or without launchd.
            for service in [
                Some("application.com.daviddusi.clocked.123.456"),
                Some("0"),
                None,
            ] {
                assert!(!is_launch_agent(service), "{service:?}");
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_impl {
    //! XDG autostart works across Hyprland, GNOME, KDE, and other desktops.

    use std::path::PathBuf;

    fn desktop_file() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("autostart/clocked.desktop"))
    }

    pub fn is_enabled() -> bool {
        desktop_file().is_some_and(|p| p.exists())
    }

    pub fn enable() -> std::io::Result<()> {
        let exe = std::env::current_exe()?;
        let path = desktop_file()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no config dir"))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let escaped = exe
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace(' ', "\\ ");
        std::fs::write(
            path,
            format!(
                "[Desktop Entry]\nType=Application\nName=clocked\nComment=Automatic time tracking\nExec={escaped}\nIcon=clocked\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
            ),
        )
    }

    pub fn disable() -> std::io::Result<()> {
        let Some(path) = desktop_file() else {
            return Ok(());
        };
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}
