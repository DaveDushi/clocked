//! Push unsynced sessions to the Cloudflare Worker.
//!
//! The desktop queues work on the UI thread. Network and SQLite work run off it.

use crate::config::Config;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

thread_local! {
    static DEADLINE: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

pub fn remaining_time() -> Option<Duration> {
    DEADLINE
        .get()
        .map(|end| end.saturating_duration_since(Instant::now()))
}

static POLICY: AtomicBool = AtomicBool::new(false);

pub fn request_policy() {
    POLICY.store(true, Ordering::Release);
}

#[derive(Default)]
pub struct Queue {
    pub running: bool,
    again: bool,
}

impl Queue {
    pub fn begin(&mut self) -> bool {
        if self.running {
            self.again = true;
            return false;
        }
        self.running = true;
        true
    }

    pub fn finish(&mut self) -> bool {
        self.running = false;
        std::mem::take(&mut self.again)
    }
}

#[derive(Default)]
struct Refresh {
    policy: bool,
    projects: bool,
}

impl Refresh {
    fn take(manual: bool) -> Self {
        Self {
            policy: POLICY.swap(false, Ordering::AcqRel) || manual,
            projects: crate::projects::take_refresh() || manual,
        }
    }
}

impl Drop for Refresh {
    fn drop(&mut self) {
        if self.policy {
            request_policy();
        }
        if self.projects {
            crate::projects::request_refresh();
        }
    }
}

/// Only a manual sync shows a notification.
#[derive(Debug, Clone)]
pub struct SyncResult {
    pub manual: bool,
    pub ok: bool,
    pub items: usize,
    pub error: Option<String>,
}

impl SyncResult {
    /// Short user-facing line for a tray balloon / notification.
    pub fn notify_body(&self) -> String {
        if self.ok {
            if self.items > 0 {
                format!(
                    "Synced {} item{}.",
                    self.items,
                    if self.items == 1 { "" } else { "s" }
                )
            } else {
                "Already up to date.".to_string()
            }
        } else {
            let detail = self
                .error
                .as_deref()
                .map(|e| truncate(e, 120))
                .unwrap_or_else(|| "see clocked.log".to_string());
            format!("Sync failed: {detail}")
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

pub fn spawn(config: Config, manual: bool, done: impl FnOnce(SyncResult) + Send + 'static) {
    // Take the flags before spawning. Later hints belong to the queued run.
    let refresh = Refresh::take(manual);
    let from_open = crate::live::take_open_refresh();
    std::thread::spawn(move || {
        crate::live::mark_open_refresh(from_open);
        let result = std::panic::catch_unwind(|| match run(&config, DEFAULT_TIMEOUT, refresh) {
            Ok(n) => {
                if n > 0 {
                    crate::logln!("synced {n} item(s)");
                } else if manual {
                    crate::logln!("sync complete (nothing pending)");
                }
                SyncResult {
                    manual,
                    ok: true,
                    items: n,
                    error: None,
                }
            }
            Err(e) => {
                crate::logln!("sync error: {e}");
                SyncResult {
                    manual,
                    ok: false,
                    items: 0,
                    error: Some(e.to_string()),
                }
            }
        })
        .unwrap_or_else(|_| SyncResult {
            manual,
            ok: false,
            items: 0,
            error: Some("sync interrupted".into()),
        });
        done(result);
    });
}

/// Sync on the calling thread, blocking until it finishes or `timeout` elapses.
/// Returns the number of items pushed (sessions + policy updates).
pub fn run_blocking(
    cfg: &Config,
    timeout: Duration,
    force_policy: bool,
) -> Result<usize, Box<dyn std::error::Error>> {
    // All requests in the final sync share one shutdown budget.
    let previous = DEADLINE.replace(Some(Instant::now() + timeout));
    let result = run(
        cfg,
        timeout,
        Refresh {
            policy: force_policy,
            projects: force_policy,
        },
    );
    DEADLINE.set(previous);
    result
}

/// Exchange the desktop Bearer sync token for a one-time browser-login URL, so
/// "Open timesheet" lands the user already signed in even in a fresh or
/// logged-out browser. Returns `None` (caller falls back to the plain dashboard
/// URL) when syncing isn't configured or the Worker is unreachable/outdated.
pub fn desktop_login_url(cfg: &Config) -> Option<String> {
    if cfg.bearer_token.trim().is_empty() {
        return None;
    }
    let endpoint = cfg.effective_worker_url().trim_end_matches('/');
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .ok()?;
    let request = client
        .post(format!("{endpoint}/api/auth/desktop/link"))
        .json(&serde_json::json!({})); // better-auth requires an application/json body
    let resp = crate::live::send(cfg, request).ok()?;
    if !resp.status().is_success() {
        return None;
    }

    #[derive(serde::Deserialize)]
    struct LinkResp {
        url: String,
    }
    let body: LinkResp = resp.json().ok()?;
    let url = body.url.trim().to_string();
    if url.is_empty() {
        None
    } else {
        Some(url)
    }
}

pub const SYNC_INTERVAL: Duration = Duration::from_secs(60);

// Timing the minute from the previous HTTP response can skip a timer tick.
pub fn periodic_refresh() {
    if !crate::live::connected() {
        crate::projects::request_refresh();
    }
}

const POLICY_INTERVAL: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
struct SyncState {
    project_refresh: Option<(String, Instant)>,
    policy_refresh: Option<(String, Instant)>,
}

impl SyncState {
    fn projects_due(&self, account: &str, now: Instant, connected: bool) -> bool {
        let interval = if connected {
            POLICY_INTERVAL
        } else {
            SYNC_INTERVAL
        };
        self.project_refresh
            .as_ref()
            .is_none_or(|(key, at)| key != account || now.duration_since(*at) >= interval)
    }

    fn policy_due(&self, account: &str, now: Instant) -> bool {
        self.policy_refresh.as_ref().is_none_or(|(previous, at)| {
            previous != account || now.duration_since(*at) >= POLICY_INTERVAL
        })
    }
}

static SYNC_LOCK: std::sync::Mutex<SyncState> = std::sync::Mutex::new(SyncState {
    project_refresh: None,
    policy_refresh: None,
});

/// Make the local data that of the account now signed in, unless a sync is still
/// running for the previous one. Cheap when nothing changed, so call it often.
pub fn settle_account(conn: &rusqlite::Connection, cfg: &Config) {
    if !cfg.is_configured() {
        return;
    }
    let Ok(_guard) = SYNC_LOCK.try_lock() else {
        return;
    };
    if let Err(e) = crate::owner::settle(conn, cfg, chrono::Utc::now()) {
        crate::logln!("could not set the account's data apart: {e}");
    }
}

/// Refuse to send anything until the local data is known to be this account's.
fn check_account(
    client: &reqwest::blocking::Client,
    conn: &rusqlite::Connection,
    cfg: &Config,
) -> Result<(), Box<dyn std::error::Error>> {
    let settled = crate::owner::is_settled(conn, cfg)?;
    if settled && !crate::owner::is_unnamed(conn)? {
        return Ok(());
    }
    if crate::account::cached(conn, cfg).is_none() {
        crate::account::fetch_with_conn(client, conn, cfg);
    }
    if crate::owner::settle(conn, cfg, chrono::Utc::now())? {
        return Ok(());
    }
    Err("could not check which account this is".into())
}

/// Spend the suspend budget on uploading time, without policy downloads.
pub fn before_suspend(cfg: &Config) -> Result<usize, Box<dyn std::error::Error>> {
    let _guard = SYNC_LOCK
        .try_lock()
        .map_err(|_| "sync already in progress")?;
    let path = crate::paths::db_file().ok_or("no data dir")?;
    let conn = rusqlite::Connection::open(path)?;
    if !crate::owner::is_settled(&conn, cfg)? {
        return Err("another account is still being set up".into());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(1500))
        .build()?;
    push_sessions(
        &client,
        &conn,
        cfg,
        cfg.effective_worker_url().trim_end_matches('/'),
    )
}

fn sync_client(timeout: Duration) -> reqwest::Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()
}

fn run(
    cfg: &Config,
    timeout: Duration,
    mut refresh: Refresh,
) -> Result<usize, Box<dyn std::error::Error>> {
    let mut state = SYNC_LOCK
        .try_lock()
        .map_err(|_| "sync already in progress")?;
    let path = crate::paths::db_file().ok_or("no data dir")?;
    let conn = rusqlite::Connection::open(path)?;
    let client = sync_client(timeout)?;
    if !crate::owner::is_settled(&conn, cfg)? {
        // This sync may have been started just before another account signed in.
        let key = crate::working_hours::account_key;
        if key(&Config::load()) != key(cfg) {
            return Err("the sign-in changed; syncing again shortly".into());
        }
    }
    check_account(&client, &conn, cfg)?;

    // The `synced` flag doesn't record *which* Worker a session went to. If the
    // endpoint changed (e.g. local dev -> the hosted domain), re-queue the whole
    // history so the new Worker gets it. Ingest is idempotent (upsert by id).
    let endpoint = cfg.effective_worker_url().trim_end_matches('/');
    if crate::db::meta_get(&conn, "synced_endpoint")?.as_deref() != Some(endpoint) {
        let n = crate::db::reset_synced(&conn)?;
        crate::db::meta_set(&conn, "synced_endpoint", endpoint)?;
        if n > 0 {
            crate::logln!("sync endpoint changed -> re-queued {n} session(s) for {endpoint}");
        }
    }

    // Upload presence before spending time on policy downloads.
    let sessions = push_sessions(&client, &conn, cfg, endpoint);
    // After the upload, so the reply already covers this computer's latest time.
    if let Err(e) = pull_today(&client, &conn, cfg, endpoint, chrono::Utc::now()) {
        crate::logln!("could not read today's time on other devices: {e}");
    }
    // Refresh settings independently of the frequent time uploads, including when uploads fail.
    let account = crate::working_hours::account_key(cfg);
    let refresh_at = Instant::now();
    refresh.projects |= state.projects_due(&account, refresh_at, crate::live::connected());
    let projects = crate::projects::sync(&client, &conn, cfg, refresh.projects);
    if refresh.projects && projects.is_ok() {
        state.project_refresh = Some((account.clone(), refresh_at));
        refresh.projects = false;
    }
    refresh.policy |= state.policy_due(&account, refresh_at);
    let (policy, inactivity) = if refresh.policy {
        let policy = crate::working_hours::pull(&client, &conn, cfg);
        let inactivity = crate::inactivity::pull(&client, &conn, cfg);
        if policy.is_ok() && inactivity.is_ok() {
            state.policy_refresh = Some((account, refresh_at));
            refresh.policy = false;
        }
        (policy, inactivity)
    } else {
        (Ok(0), Ok(0))
    };
    let mut total = 0usize;
    total += sessions?;
    total += policy?;
    total += inactivity?;
    total += projects?;
    Ok(total)
}

fn push_sessions(
    client: &reqwest::blocking::Client,
    conn: &rusqlite::Connection,
    cfg: &Config,
    endpoint: &str,
) -> Result<usize, Box<dyn std::error::Error>> {
    let pending = crate::db::unsynced(conn)?;
    if pending.is_empty() {
        return Ok(0);
    }

    let url = format!("{endpoint}/sessions");
    let request = client
        .post(url)
        .json(&serde_json::json!({ "sessions": pending }));
    let resp = crate::live::send(cfg, request)?;

    if !resp.status().is_success() {
        return Err(format!("worker returned HTTP {} on /sessions", resp.status()).into());
    }

    #[derive(serde::Deserialize)]
    struct IngestResp {
        accepted: Option<Vec<String>>,
        upserted: Option<usize>,
    }
    let body: IngestResp = resp.json().unwrap_or(IngestResp {
        accepted: None,
        upserted: None,
    });
    let ids: Vec<String> = if let Some(accepted) = body.accepted {
        accepted
    } else if body.upserted == Some(pending.len()) {
        pending.iter().map(|s| s.id.clone()).collect()
    } else {
        return Err(
            "worker response missing accepted ids; refusing to mark sessions synced".into(),
        );
    };
    if ids.is_empty() {
        return Ok(0);
    }
    crate::db::mark_uploaded(conn, &pending, &ids)?;
    Ok(ids.len())
}

/// Fetch the account's worked time today on every device, so this computer's
/// total includes the others'.
fn pull_today(
    client: &reqwest::blocking::Client,
    conn: &rusqlite::Connection,
    cfg: &Config,
    endpoint: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), Box<dyn std::error::Error>> {
    let since = crate::db::local_day_start(now).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let request = client
        .get(format!("{endpoint}/desktop/today"))
        .query(&[("since", since)]);
    let response = crate::live::send(cfg, request)?;
    match response.status().as_u16() {
        404 => return Ok(()), // Older self-hosted Workers do not have this endpoint.
        401 | 403 => {
            crate::db::clear_today_everywhere(conn)?;
            return Err("access denied".into());
        }
        _ => {}
    }
    #[derive(serde::Deserialize)]
    struct Today {
        spans: Vec<(i64, i64)>,
    }
    let body: Today = response.error_for_status()?.json()?;
    crate::db::set_today_everywhere(conn, &body.spans)?;
    Ok(())
}

#[cfg(test)]
mod session_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn separate_syncs_open_fresh_connections() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut connections = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0; 1024];
                assert!(stream.read(&mut buf).unwrap() > 0);
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
                connections.push(stream);
            }
        });
        for _ in 0..2 {
            sync_client(Duration::from_secs(3))
                .unwrap()
                .get(&url)
                .send()
                .unwrap();
        }
        server.join().unwrap();
    }

    #[test]
    fn polling_follows_the_connection_and_account() {
        let now = Instant::now();
        let state = SyncState {
            project_refresh: Some(("a".into(), now)),
            ..Default::default()
        };
        assert!(!state.projects_due("a", now + Duration::from_secs(59), false));
        assert!(state.projects_due("a", now + Duration::from_secs(60), false));
        assert!(!state.projects_due("a", now + Duration::from_secs(899), true));
        assert!(state.projects_due("a", now + Duration::from_secs(900), true));
        assert!(state.projects_due("b", now, true));
    }

    #[test]
    fn failed_policy_requests_survive_until_another_sync_without_spinning() {
        let mut queue = Queue::default();
        assert!(queue.begin());
        request_policy();
        assert!(!queue.begin());
        assert!(queue.finish());
        assert!(queue.begin());
        let mut refresh = Refresh {
            policy: POLICY.swap(false, Ordering::AcqRel),
            projects: false,
        };
        assert!(refresh.policy);
        drop(refresh);
        assert!(!queue.finish());
        refresh = Refresh {
            policy: POLICY.swap(false, Ordering::AcqRel),
            projects: false,
        };
        assert!(refresh.policy);
        refresh.policy = false;
        drop(refresh);
        assert!(!POLICY.load(Ordering::Acquire));
    }

    #[test]
    fn frequent_uploads_do_not_refresh_settings_until_due_or_account_changes() {
        let now = std::time::Instant::now();
        let mut state = SyncState::default();
        assert!(state.policy_due("account-a", now));
        state.policy_refresh = Some(("account-a".into(), now));
        assert!(!state.policy_due("account-a", now + Duration::from_secs(60)));
        assert!(!state.policy_due("account-a", now + Duration::from_secs(899)));
        assert!(state.policy_due("account-a", now + Duration::from_secs(900)));
        assert!(state.policy_due("account-b", now + Duration::from_secs(60)));
    }

    #[test]
    fn a_pasted_token_is_named_before_anything_is_sent() {
        fn reply(status: &'static str, body: &'static str) -> Config {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let config = Config {
                worker_url: format!("http://{}", listener.local_addr().unwrap()),
                bearer_token: "clk_pasted".into(),
                ..Config::default()
            };
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut bytes = Vec::new();
                let mut byte = [0u8; 1];
                while !bytes.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    bytes.push(byte[0]);
                }
                assert!(bytes.starts_with(b"GET /desktop/me "));
                let length = body.len();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
            });
            config
        }
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let client = reqwest::blocking::Client::new();
        let first = Config {
            bearer_token: "clk_first".into(),
            ..Config::default()
        };
        let info = crate::account::AccountInfo {
            name: String::new(),
            email: "first@test".into(),
        };
        crate::account::save(&conn, &first, &info);
        check_account(&client, &conn, &first).unwrap();
        let end = chrono::Utc::now();
        crate::db::insert_closed(&conn, "manual", end - chrono::Duration::hours(1), end).unwrap();

        let unknown = reply("503 Busy", "");
        assert!(check_account(&client, &conn, &unknown).is_err());
        assert_eq!(crate::db::unsynced(&conn).unwrap().len(), 1);

        let second = reply("200 OK", r#"{"name":"","email":"second@test"}"#);
        check_account(&client, &conn, &second).unwrap();
        assert!(crate::db::unsynced(&conn).unwrap().is_empty());
        // Known from now on, without asking again.
        check_account(&client, &conn, &second).unwrap();
    }

    #[test]
    fn uploads_live_work_before_lid_close_and_then_final_end() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let start = chrono::DateTime::parse_from_rfc3339("2026-10-29T09:18:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        crate::db::clock_in(&conn, "unlock", start).unwrap();
        crate::db::heartbeat(&conn, start + chrono::Duration::hours(7)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut ends = Vec::new();
            let mut session_ids = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut byte = [0u8; 1];
                while !bytes.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    bytes.push(byte[0]);
                }
                let headers = String::from_utf8(bytes).unwrap();
                assert!(headers.starts_with("POST /sessions "));
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse().unwrap())
                    })
                    .unwrap();
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                let session = &body["sessions"][0];
                ends.push(session["end_utc"].as_str().unwrap().to_owned());
                session_ids.push(session["id"].as_str().unwrap().to_owned());
                let response =
                    serde_json::json!({"accepted":[session["id"]],"upserted":1}).to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                )
                .unwrap();
            }
            assert_eq!(session_ids[0], session_ids[1]);
            ends
        });
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let cfg = Config::default();
        assert_eq!(push_sessions(&client, &conn, &cfg, &endpoint).unwrap(), 1);
        crate::db::clock_out(&conn, "suspend", start + chrono::Duration::minutes(421)).unwrap();
        assert_eq!(push_sessions(&client, &conn, &cfg, &endpoint).unwrap(), 1);
        assert!(crate::db::unsynced(&conn).unwrap().is_empty());
        let ends = server.join().unwrap();
        assert_eq!(
            ends,
            vec!["2026-10-29T16:18:00+00:00", "2026-10-29T16:19:00+00:00"]
        );
    }
}
