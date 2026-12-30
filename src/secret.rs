//! OS-protected storage for the desktop sync bearer token.
//!
//! The token never lands in `config.toml`. Each platform seals it with the OS
//! credential store, keyed to the current user:
//! - Windows: DPAPI (`CryptProtectData`/`CryptUnprotectData`) → `token.dpapi`.
//! - macOS: Keychain (Security.framework generic password).
//!
//! Both expose the same API — `load_token()` (empty if missing/unreadable) and
//! `save_token()` (empty token clears the secret).

#[cfg(windows)]
pub use windows_impl::{load_token, save_token};

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use unix::{load_token, save_token};

// The keyring item is shared with the installed copy, so isolated debug runs
// keep a plain token file in their own data directory.
#[cfg(any(test, target_os = "macos", target_os = "linux"))]
fn load_smoke(dir: &std::path::Path) -> String {
    std::fs::read_to_string(dir.join("token.smoke"))
        .map(|token| token.trim().to_owned())
        .unwrap_or_default()
}

#[cfg(any(test, target_os = "macos", target_os = "linux"))]
fn save_smoke(dir: &std::path::Path, token: &str) -> std::io::Result<()> {
    let path = dir.join("token.smoke");
    let token = token.trim();
    if token.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        // Replacing the file also fixes the permissions of a pre-seeded token.
        let tmp = dir.join(format!(".token.smoke.{}", uuid::Uuid::new_v4()));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(token.as_bytes())
            .and_then(|()| std::fs::rename(&tmp, path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(tmp);
            })
    }
    #[cfg(not(unix))]
    std::fs::write(path, token)
}

#[test]
fn smoke_token_survives_a_restart_and_clears() {
    let dir = crate::paths::data_dir().unwrap().join("smoke-token");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("token.smoke");
    assert_eq!(load_smoke(&dir), "");
    save_smoke(&dir, "  clk_test \n").unwrap();
    assert_eq!(load_smoke(&dir), "clk_test");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "clk_test");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        save_smoke(&dir, "clk_replaced").unwrap();
        assert_eq!(load_smoke(&dir), "clk_replaced");
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    save_smoke(&dir, "").unwrap();
    assert_eq!(load_smoke(&dir), "");
    assert!(!file.exists());
    save_smoke(&dir, "  ").unwrap();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod unix {
    #[cfg(target_os = "linux")]
    use super::linux_impl as platform;
    #[cfg(target_os = "macos")]
    use super::macos_impl as platform;

    pub fn load_token() -> String {
        if crate::paths::isolated() {
            return crate::paths::data_dir()
                .map(|dir| super::load_smoke(&dir))
                .unwrap_or_default();
        }
        platform::load_token()
    }

    pub fn save_token(token: &str) -> std::io::Result<()> {
        if crate::paths::isolated() {
            let dir = crate::paths::data_dir()
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no data dir"))?;
            return super::save_smoke(&dir, token);
        }
        platform::save_token(token)
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::fs;
    use std::path::PathBuf;
    use std::ptr;

    use windows::core::PWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn token_path() -> Option<PathBuf> {
        Some(crate::paths::data_dir()?.join("token.dpapi"))
    }

    /// Load the bearer token from DPAPI storage (empty if missing/unreadable).
    pub fn load_token() -> String {
        let Some(path) = token_path() else {
            return String::new();
        };
        let Ok(bytes) = fs::read(&path) else {
            return String::new();
        };
        match unprotect(&bytes) {
            Ok(s) => s,
            Err(e) => {
                crate::logln!("token.dpapi unprotect failed: {e}");
                String::new()
            }
        }
    }

    /// Persist the bearer token with DPAPI. Empty token deletes the file.
    pub fn save_token(token: &str) -> std::io::Result<()> {
        let path = token_path()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no data dir"))?;
        if token.trim().is_empty() {
            let _ = fs::remove_file(&path);
            return Ok(());
        }
        let sealed = protect(token.trim())
            .map_err(|e| std::io::Error::other(format!("DPAPI protect failed: {e}")))?;
        fs::write(path, sealed)
    }

    fn protect(plain: &str) -> Result<Vec<u8>, String> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        unsafe {
            CryptProtectData(
                &input,
                PWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
            .map_err(|e| e.to_string())?;
            let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
            let out = slice.to_vec();
            let _ = LocalFree(Some(HLOCAL(output.pbData as *mut _)));
            Ok(out)
        }
    }

    fn unprotect(blob: &[u8]) -> Result<String, String> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: blob.len() as u32,
            pbData: blob.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        unsafe {
            CryptUnprotectData(
                &input,
                Some(ptr::null_mut()),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
            .map_err(|e| e.to_string())?;
            let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
            let s = String::from_utf8_lossy(slice).into_owned();
            let _ = LocalFree(Some(HLOCAL(output.pbData as *mut _)));
            Ok(s)
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    // Keychain coordinates for the sync token. SERVICE mirrors the bundle id so
    // the item is clearly attributable in Keychain Access.
    const SERVICE: &str = "com.daviddusi.clocked";
    const ACCOUNT: &str = "sync-bearer-token";

    /// Load the bearer token from the login Keychain (empty if absent/unreadable).
    pub fn load_token() -> String {
        match get_generic_password(SERVICE, ACCOUNT) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(_) => String::new(),
        }
    }

    /// Store the bearer token in the login Keychain. Empty token deletes the item.
    pub fn save_token(token: &str) -> std::io::Result<()> {
        let token = token.trim();
        if token.is_empty() {
            let _ = delete_generic_password(SERVICE, ACCOUNT);
            return Ok(());
        }
        set_generic_password(SERVICE, ACCOUNT, token.as_bytes())
            .map_err(|e| std::io::Error::other(format!("keychain store failed: {e}")))
    }
}

#[cfg(target_os = "linux")]
mod linux_impl {
    //! Store the token in the desktop Secret Service (GNOME Keyring/KWallet)
    //! through `secret-tool`, which is available on the supported desktops.

    use std::io::Write;
    use std::process::{Command, Stdio};

    const ATTRS: [&str; 4] = ["application", "clocked", "account", "sync-bearer-token"];

    pub fn load_token() -> String {
        Command::new("secret-tool")
            .arg("lookup")
            .args(ATTRS)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    }

    pub fn save_token(token: &str) -> std::io::Result<()> {
        let token = token.trim();
        if token.is_empty() {
            let status = Command::new("secret-tool")
                .arg("clear")
                .args(ATTRS)
                .status()?;
            return if status.success() {
                Ok(())
            } else {
                Err(std::io::Error::other("secret-tool clear failed"))
            };
        }

        let mut child = Command::new("secret-tool")
            .args(["store", "--label=clocked sync token"])
            .args(ATTRS)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("secret-tool stdin unavailable"))?
            .write_all(token.as_bytes())?;
        let status = child.wait()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other("secret-tool store failed"))
        }
    }
}
