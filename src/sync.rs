//! Push unsynced sessions to the Cloudflare Worker.
//!
//! The desktop queues work on the UI thread. Network and SQLite work run off it.

use crate::config::Config;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

type AnyError = Box<dyn std::error::Error>;

/// The Worker refused this sign-in, with this HTTP status.
#[derive(Debug)]
pub struct Denied(pub u16, pub Route);

/// What was refused. The Worker does not judge every route alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The only one that takes a self-hosted Worker's legacy global token.
    Sessions,
    /// Answers 401 for an account waiting for approval too, where others say 403.
    Projects,
    Other,
}

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the server refused this sign-in (HTTP {})", self.0)
    }
}

impl std::error::Error for Denied {}

/// Other failures leave the rest of a run to go on; a refusal ends it.
fn unless_denied<T>(result: Result<T, AnyError>) -> Result<Result<T, AnyError>, AnyError> {
    match result {
        Err(e) if e.is::<Denied>() => Err(e),
        result => Ok(result),
    }
}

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

static TODAY: AtomicBool = AtomicBool::new(false);

/// Read today's time on the account's other devices on the next sync.
pub fn request_today() {
    TODAY.store(true, Ordering::Release);
}

/// Something is waiting for the next sync to fetch it.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn refresh_requested() -> bool {
    POLICY.load(Ordering::Acquire)
        || TODAY.load(Ordering::Acquire)
        || crate::projects::refresh_requested()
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
    today: bool,
}

impl Refresh {
    fn take(manual: bool) -> Self {
        // Whatever asks for projects shows today's total next to them.
        let projects = crate::projects::take_refresh() || manual;
        Self {
            policy: POLICY.swap(false, Ordering::AcqRel) || manual,
            projects,
            today: TODAY.swap(false, Ordering::AcqRel) || projects,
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
        if self.today {
            request_today();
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
        let result = std::panic::catch_unwind(|| {
            match run(&config, DEFAULT_TIMEOUT, refresh, Scope::Full, manual) {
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

/// Upload what is pending on the calling thread, for quitting or a session that
/// is ending. Returns the number of items sent.
pub fn run_blocking(cfg: &Config, timeout: Duration) -> Result<usize, AnyError> {
    blocking(cfg, timeout, Scope::Flush)
}

/// Send project changes and fetch the list back, for the command line.
pub fn projects_blocking(cfg: &Config, timeout: Duration) -> Result<usize, AnyError> {
    blocking(cfg, timeout, Scope::Projects)
}

fn blocking(cfg: &Config, timeout: Duration, scope: Scope) -> Result<usize, AnyError> {
    // All requests in the run share one budget.
    let previous = DEADLINE.replace(Some(Instant::now() + timeout));
    let result = run(cfg, timeout, Refresh::default(), scope, false);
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
/// While connected with nothing to upload. Other computers' uploads are not announced.
const TODAY_IDLE_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Whether the timer should start a sync at all. While nobody is there and nothing
/// is pending, the live socket says when there is something to fetch.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn periodic_due(
    connected: bool,
    clocked_in: bool,
    idle_secs: u64,
    pending: bool,
    since_last: Option<Duration>,
) -> bool {
    !connected
        || clocked_in
        || idle_secs < 300
        || pending
        || since_last.is_none_or(|elapsed| elapsed >= POLICY_INTERVAL)
}

/// The account it was for, and when.
type Stamp = Option<(String, Instant)>;

#[derive(Default)]
struct SyncState {
    project_refresh: Stamp,
    policy_refresh: Stamp,
    today_refresh: Stamp,
    /// The last 401. Retrying each minute cannot help until the user signs in again.
    denied: Stamp,
    /// Whether that 401 was for uploading. Otherwise uploads may still be welcome.
    upload_refused: bool,
}

fn is_due(last: &Stamp, account: &str, now: Instant, interval: Duration) -> bool {
    last.as_ref()
        .is_none_or(|(key, at)| key != account || now.duration_since(*at) >= interval)
}

impl SyncState {
    fn projects_due(&self, account: &str, now: Instant, connected: bool) -> bool {
        let interval = if connected {
            POLICY_INTERVAL
        } else {
            SYNC_INTERVAL
        };
        is_due(&self.project_refresh, account, now, interval)
    }

    fn policy_due(&self, account: &str, now: Instant) -> bool {
        is_due(&self.policy_refresh, account, now, POLICY_INTERVAL)
    }

    fn today_due(&self, account: &str, now: Instant, connected: bool) -> bool {
        let interval = if connected {
            // Runs start a minute apart but get here after slightly different delays.
            TODAY_IDLE_INTERVAL - SYNC_INTERVAL / 2
        } else {
            SYNC_INTERVAL
        };
        is_due(&self.today_refresh, account, now, interval)
    }
}

static SYNC_LOCK: Mutex<SyncState> = Mutex::new(SyncState {
    project_refresh: None,
    policy_refresh: None,
    today_refresh: None,
    denied: None,
    upload_refused: false,
});

/// Take the lock, waiting for a running sync only `until` then. A sync that panicked
/// leaves nothing behind that the next one cannot use.
fn lock_until<T>(
    mutex: &Mutex<T>,
    until: Option<Instant>,
) -> Result<MutexGuard<'_, T>, &'static str> {
    loop {
        match mutex.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
            Err(TryLockError::WouldBlock) => {
                if until.is_none_or(|until| Instant::now() >= until) {
                    return Err("sync already in progress");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

/// Make the local data that of the account now signed in, unless a sync is still
/// running for the previous one. Cheap when nothing changed, so call it often.
pub fn settle_account(conn: &rusqlite::Connection, cfg: &Config) {
    if !cfg.is_configured() {
        return;
    }
    let Ok(_guard) = lock_until(&SYNC_LOCK, None) else {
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

/// Waiting for a running sync and the upload together hold up sleep this long at most.
const SUSPEND_BUDGET: Duration = Duration::from_millis(1500);

/// Spend the suspend budget on uploading time, without policy downloads.
pub fn before_suspend(cfg: &Config) -> Result<usize, Box<dyn std::error::Error>> {
    let deadline = Instant::now() + SUSPEND_BUDGET;
    let _guard = lock_until(&SYNC_LOCK, Some(deadline))?;
    let path = crate::paths::db_file().ok_or("no data dir")?;
    let conn = rusqlite::Connection::open(path)?;
    if !crate::owner::is_settled(&conn, cfg)? {
        return Err("another account is still being set up".into());
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("no time left before suspend".into());
    }
    let client = sync_client(remaining)?;
    let endpoint = cfg.effective_worker_url().trim_end_matches('/');
    Ok(push_sessions(&client, &conn, cfg, endpoint, 1, false)?.sessions)
}

fn sync_client(timeout: Duration) -> reqwest::Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Full,
    /// Uploads only, while the app or the computer is going away.
    Flush,
    Projects,
}

fn run(
    cfg: &Config,
    timeout: Duration,
    mut refresh: Refresh,
    scope: Scope,
    manual: bool,
) -> Result<usize, AnyError> {
    // Quitting waits its turn; a background sync leaves it to the running one.
    let mut state = lock_until(&SYNC_LOCK, DEADLINE.get())?;
    let path = crate::paths::db_file().ok_or("no data dir")?;
    let conn = rusqlite::Connection::open(path)?;
    let client = sync_client(timeout)?;
    if !crate::owner::is_settled(&conn, cfg)? {
        // This sync may have been started just before another account signed in.
        if Config::load().account_key() != cfg.account_key() {
            return Err("the sign-in changed; syncing again shortly".into());
        }
    }
    run_with(&client, &conn, cfg, &mut state, &mut refresh, scope, manual)
}

fn run_with(
    client: &reqwest::blocking::Client,
    conn: &rusqlite::Connection,
    cfg: &Config,
    state: &mut SyncState,
    refresh: &mut Refresh,
    scope: Scope,
    manual: bool,
) -> Result<usize, AnyError> {
    let account = cfg.account_key();
    let now = Instant::now();
    // Still ask now and then: only an answered request lets the live socket resume.
    if !manual && !is_due(&state.denied, &account, now, POLICY_INTERVAL) {
        let may_upload = !state.upload_refused && scope != Scope::Projects;
        if !may_upload || !crate::db::has_unsynced(conn).unwrap_or(true) {
            return Ok(0);
        }
    }
    let result = run_scope(client, conn, cfg, state, refresh, scope);
    let denial = result.as_ref().err().and_then(|e| e.downcast_ref());
    if let Some(&Denied(status, route)) = denial {
        if let Err(e) = forget_managed(conn) {
            crate::logln!("could not clear a refused account's settings: {e}");
        }
        // Fetch everything again as soon as the account is let back in.
        *state = SyncState::default();
        // A 403 is an account waiting for approval, which should be noticed soon.
        // The next run asks another route about a 401 for projects.
        if status == 401 && route != Route::Projects {
            state.denied = Some((account, now));
            state.upload_refused = route == Route::Sessions;
        }
    } else {
        state.denied = None;
    }
    result
}

/// What a device keeps only while the account may use it.
fn forget_managed(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    crate::db::clear_today_everywhere(conn)?;
    crate::working_hours::clear(conn)?;
    crate::inactivity::clear(conn)
}

fn run_scope(
    client: &reqwest::blocking::Client,
    conn: &rusqlite::Connection,
    cfg: &Config,
    state: &mut SyncState,
    refresh: &mut Refresh,
    scope: Scope,
) -> Result<usize, AnyError> {
    check_account(client, conn, cfg)?;

    // The `synced` flag doesn't record *which* Worker a session went to. If the
    // endpoint changed (e.g. local dev -> the hosted domain), re-queue the whole
    // history so the new Worker gets it. Ingest is idempotent (upsert by id).
    let endpoint = cfg.effective_worker_url().trim_end_matches('/');
    if crate::db::meta_get(conn, "synced_endpoint")?.as_deref() != Some(endpoint) {
        let n = crate::db::reset_synced(conn)?;
        crate::db::meta_set(conn, "synced_endpoint", endpoint)?;
        if n > 0 {
            crate::logln!("sync endpoint changed -> re-queued {n} session(s) for {endpoint}");
        }
    }

    match scope {
        Scope::Full => run_full(client, conn, cfg, endpoint, state, refresh),
        Scope::Flush => {
            let sessions = unless_denied(push_sessions(
                client,
                conn,
                cfg,
                endpoint,
                SESSION_REQUESTS_PER_RUN,
                false,
            ))?;
            let projects = crate::projects::push_pending(client, conn, cfg);
            Ok(sessions?.sessions + projects?)
        }
        Scope::Projects => crate::projects::sync(client, conn, cfg, false),
    }
}

fn run_full(
    client: &reqwest::blocking::Client,
    conn: &rusqlite::Connection,
    cfg: &Config,
    endpoint: &str,
    state: &mut SyncState,
    refresh: &mut Refresh,
) -> Result<usize, AnyError> {
    let account = cfg.account_key();
    let connected = crate::live::connected();
    let refresh_at = Instant::now();
    // Upload presence before spending time on policy downloads.
    let sessions = unless_denied(push_sessions(
        client,
        conn,
        cfg,
        endpoint,
        SESSION_REQUESTS_PER_RUN,
        true,
    ))?;
    let (idle, delivered) = match &sessions {
        Ok(upload) => (upload.sessions == 0, upload.today),
        Err(_) => (false, false),
    };
    if delivered {
        state.today_refresh = Some((account.clone(), refresh_at));
        refresh.today = false;
    } else if !idle || refresh.today || state.today_due(&account, refresh_at, connected) {
        // After the upload, so the reply already covers this computer's latest time.
        match unless_denied(pull_today(client, conn, cfg, endpoint, chrono::Utc::now()))? {
            Ok(()) => {
                state.today_refresh = Some((account.clone(), refresh_at));
                refresh.today = false;
            }
            Err(e) => {
                crate::logln!("could not read today's time on other devices: {e}");
                refresh.today = true;
            }
        }
    }
    // Refresh settings independently of the frequent time uploads, including when uploads fail.
    refresh.projects |= state.projects_due(&account, refresh_at, connected);
    let projects = unless_denied(crate::projects::sync(client, conn, cfg, refresh.projects))?;
    if refresh.projects && projects.is_ok() {
        state.project_refresh = Some((account.clone(), refresh_at));
        refresh.projects = false;
    }
    refresh.policy |= state.policy_due(&account, refresh_at);
    let (policy, inactivity) = if refresh.policy {
        let policy = unless_denied(crate::working_hours::pull(client, conn, cfg))?;
        let inactivity = unless_denied(crate::inactivity::pull(client, conn, cfg))?;
        if policy.is_ok() && inactivity.is_ok() {
            state.policy_refresh = Some((account, refresh_at));
            refresh.policy = false;
        }
        (policy, inactivity)
    } else {
        (Ok(0), Ok(0))
    };
    let mut total = 0usize;
    total += sessions?.sessions;
    total += policy?;
    total += inactivity?;
    total += projects?;
    Ok(total)
}

/// The Worker accepts at most 500 (`MAX_SESSIONS_PER_REQUEST` in worker/src/ingest.ts).
const SESSIONS_PER_REQUEST: usize = 200;
/// The Worker limits uploads per minute for a whole address, which an office shares.
/// The rest of a backlog goes with the next runs.
const SESSION_REQUESTS_PER_RUN: usize = 10;

#[derive(Debug, Default, PartialEq, Eq)]
struct Upload {
    sessions: usize,
    /// The reply also brought today's time on every device.
    today: bool,
}

fn push_sessions(
    client: &reqwest::blocking::Client,
    conn: &rusqlite::Connection,
    cfg: &Config,
    endpoint: &str,
    max_requests: usize,
    want_today: bool,
) -> Result<Upload, AnyError> {
    #[derive(Default, serde::Deserialize)]
    struct IngestResp {
        accepted: Option<Vec<String>>,
        upserted: Option<usize>,
        // Any shape, so that a surprise here cannot lose the acknowledgement.
        today: Option<serde_json::Value>,
    }
    let pending = crate::db::unsynced(conn)?;
    let mut upload = Upload::default();
    let mut refused = None;
    // Newest first, so that current work never waits behind a backlog.
    let mut chunks = pending
        .rchunks(SESSIONS_PER_REQUEST)
        .take(max_requests)
        .peekable();
    while let Some(chunk) = chunks.next() {
        let mut request = client
            .post(format!("{endpoint}/sessions"))
            .json(&serde_json::json!({ "sessions": chunk }));
        if want_today && chunks.peek().is_none() {
            request = request.query(&[("since", today_since(chrono::Utc::now()))]);
        }
        let resp = crate::live::send(cfg, request)?;
        let status = resp.status();
        if matches!(status.as_u16(), 401 | 403) {
            return Err(Denied(status.as_u16(), Route::Sessions).into());
        }
        if !status.is_success() {
            let error = format!("worker returned HTTP {status} on /sessions");
            // With an `accepted` list, the Worker looked at these sessions and took
            // none. That says nothing about the others.
            let only_these = matches!(status.as_u16(), 400 | 409)
                && resp
                    .json::<IngestResp>()
                    .is_ok_and(|body| body.accepted.is_some());
            if !only_these {
                return Err(error.into());
            }
            refused.get_or_insert(error);
            continue;
        }
        let body: IngestResp = resp.json().unwrap_or_default();
        let ids: Vec<String> = if let Some(accepted) = body.accepted {
            accepted
        } else if body.upserted == Some(chunk.len()) {
            chunk.iter().map(|s| s.id.clone()).collect()
        } else {
            return Err(
                "worker response missing accepted ids; refusing to mark sessions synced".into(),
            );
        };
        crate::db::mark_uploaded(conn, chunk, &ids)?;
        upload.sessions += ids.len();
        upload.today = body
            .today
            .and_then(|today| serde_json::from_value::<Vec<(i64, i64)>>(today).ok())
            .is_some_and(|spans| crate::db::set_today_everywhere(conn, &spans).is_ok());
    }
    match refused {
        Some(error) => Err(error.into()),
        None => Ok(upload),
    }
}

/// This computer's midnight, the way the Worker is asked about today.
fn today_since(now: chrono::DateTime<chrono::Utc>) -> String {
    crate::db::local_day_start(now).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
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
    let request = client
        .get(format!("{endpoint}/desktop/today"))
        .query(&[("since", today_since(now))]);
    let response = crate::live::send(cfg, request)?;
    match response.status().as_u16() {
        404 => return Ok(()), // Older self-hosted Workers do not have this endpoint.
        status @ (401 | 403) => {
            crate::db::clear_today_everywhere(conn)?;
            return Err(Denied(status, Route::Other).into());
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
    fn a_busy_lock_is_waited_for_and_a_panic_does_not_keep_it() {
        // Not SYNC_LOCK: other tests use it at the same time.
        let mutex = std::sync::Arc::new(Mutex::new(1));
        let (held, ready) = std::sync::mpsc::channel();
        let other = mutex.clone();
        let holder = std::thread::spawn(move || {
            let _guard = other.lock().unwrap();
            held.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(200));
        });
        ready.recv().unwrap();
        assert!(lock_until(&mutex, None).is_err());
        assert!(lock_until(&mutex, Some(Instant::now())).is_err());
        let patient = Some(Instant::now() + Duration::from_secs(5));
        assert!(lock_until(&mutex, patient).is_ok());
        holder.join().unwrap();

        let other = mutex.clone();
        let panicked = std::thread::spawn(move || {
            let _guard = other.lock().unwrap();
            panic!("on purpose");
        });
        assert!(panicked.join().is_err());
        assert!(mutex.is_poisoned());
        assert_eq!(lock_until(&mutex, None).map(|guard| *guard), Ok(1));
    }

    #[test]
    fn the_timer_rests_only_while_connected_away_and_idle_with_nothing_pending() {
        let recent = Some(Duration::from_secs(899));
        assert!(!periodic_due(true, false, 300, false, recent));
        assert!(periodic_due(false, false, 300, false, recent));
        assert!(periodic_due(true, true, 300, false, recent));
        assert!(periodic_due(true, false, 299, false, recent));
        assert!(periodic_due(true, false, 300, true, recent));
        assert!(periodic_due(true, false, 300, false, None));
        let quarter = Some(Duration::from_secs(900));
        assert!(periodic_due(true, false, 300, false, quarter));
    }

    #[test]
    fn todays_time_is_read_less_often_only_while_connected() {
        let now = Instant::now();
        let mut state = SyncState::default();
        assert!(state.today_due("a", now, true));
        state.today_refresh = Some(("a".into(), now));
        assert!(!state.today_due("a", now + Duration::from_secs(59), false));
        assert!(state.today_due("a", now + Duration::from_secs(60), false));
        assert!(!state.today_due("a", now + Duration::from_secs(240), true));
        assert!(state.today_due("a", now + Duration::from_secs(299), true));
        assert!(state.today_due("a", now + Duration::from_secs(300), true));
        assert!(state.today_due("b", now, true));
    }

    #[test]
    fn todays_time_is_read_after_an_upload_or_when_asked_for() {
        let up = std::sync::Arc::new(AtomicBool::new(true));
        let answers = up.clone();
        let worker = FakeWorker::new(move |line, body| {
            if line.starts_with("GET /desktop/today") && !answers.load(Ordering::SeqCst) {
                return (500, serde_json::json!({}));
            }
            agree(line, body)
        });
        let conn = worker.database();
        let key = worker.config.account_key();
        let stamp = Some((key, Instant::now()));
        let mut state = SyncState {
            project_refresh: stamp.clone(),
            policy_refresh: stamp.clone(),
            today_refresh: stamp,
            ..Default::default()
        };
        let mut refresh = Refresh::default();
        let mut run = |refresh: &mut Refresh| {
            worker.run(&conn, &mut state, refresh, Scope::Full).unwrap();
            worker.paths()
        };
        assert!(run(&mut refresh).is_empty(), "nothing to say or ask");

        up.store(false, Ordering::SeqCst);
        refresh.today = true;
        assert_eq!(run(&mut refresh), ["GET /desktop/today"]);
        assert!(refresh.today, "still wanted after a failure");
        up.store(true, Ordering::SeqCst);
        assert_eq!(run(&mut refresh), ["GET /desktop/today"]);
        assert!(!refresh.today);

        finished_sessions(&conn, 1);
        assert_eq!(run(&mut refresh), ["POST /sessions", "GET /desktop/today"]);
        assert!(run(&mut refresh).is_empty());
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
            ..Default::default()
        };
        assert!(refresh.policy);
        drop(refresh);
        assert!(!queue.finish());
        refresh = Refresh {
            policy: POLICY.swap(false, Ordering::AcqRel),
            ..Default::default()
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

    type Requests = std::sync::Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>;

    /// A Worker that records what it is asked and answers from `handler`.
    struct FakeWorker {
        config: Config,
        requests: Requests,
    }

    impl FakeWorker {
        fn new(
            mut handler: impl FnMut(&str, &serde_json::Value) -> (u16, serde_json::Value)
                + Send
                + 'static,
        ) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let config = Config {
                worker_url: format!("http://{}", listener.local_addr().unwrap()),
                bearer_token: "clk_test".into(),
                ..Config::default()
            };
            let requests = Requests::default();
            let seen = requests.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let (mut head, mut byte) = (Vec::new(), [0u8; 1]);
                    while !head.ends_with(b"\r\n\r\n") {
                        stream.read_exact(&mut byte).unwrap();
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8(head).unwrap();
                    let length = head
                        .to_lowercase()
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: ")?.parse().ok())
                        .unwrap_or(0);
                    let mut body = vec![0; length];
                    stream.read_exact(&mut body).unwrap();
                    let body = serde_json::from_slice(&body).unwrap_or_default();
                    let line = head.lines().next().unwrap();
                    let line = line.trim_end_matches(" HTTP/1.1").to_string();
                    let (status, reply) = handler(&line, &body);
                    seen.lock().unwrap().push((line, body));
                    let reply = reply.to_string();
                    write!(
                        stream,
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .unwrap();
                }
            });
            Self { config, requests }
        }

        /// Accepts everything, with nothing to say about projects or policies.
        fn agreeable() -> Self {
            Self::new(agree)
        }

        /// What arrived since the last call, without query strings.
        fn paths(&self) -> Vec<String> {
            self.take()
                .into_iter()
                .map(|(line, _)| line.split('?').next().unwrap().to_string())
                .collect()
        }

        fn take(&self) -> Vec<(String, serde_json::Value)> {
            std::mem::take(&mut self.requests.lock().unwrap())
        }

        /// A database already known to belong to this account.
        fn database(&self) -> rusqlite::Connection {
            let conn = rusqlite::Connection::open_in_memory().unwrap();
            crate::db::init_schema(&conn).unwrap();
            let info = crate::account::AccountInfo {
                name: String::new(),
                email: "me@test".into(),
            };
            crate::account::save(&conn, &self.config, &info);
            check_account(&reqwest::blocking::Client::new(), &conn, &self.config).unwrap();
            conn
        }

        fn run(
            &self,
            conn: &rusqlite::Connection,
            state: &mut SyncState,
            refresh: &mut Refresh,
            scope: Scope,
        ) -> Result<usize, AnyError> {
            let client = sync_client(Duration::from_secs(5)).unwrap();
            run_with(&client, conn, &self.config, state, refresh, scope, false)
        }

        fn run_manual(
            &self,
            conn: &rusqlite::Connection,
            state: &mut SyncState,
        ) -> Result<usize, AnyError> {
            let client = sync_client(Duration::from_secs(5)).unwrap();
            let mut refresh = Refresh::default();
            let (cfg, scope) = (&self.config, Scope::Full);
            run_with(&client, conn, cfg, state, &mut refresh, scope, true)
        }
    }

    fn accept(body: &serde_json::Value) -> serde_json::Value {
        let sessions = body["sessions"].as_array().unwrap();
        let ids: Vec<_> = sessions.iter().map(|s| s["id"].clone()).collect();
        serde_json::json!({ "upserted": ids.len(), "accepted": ids })
    }

    fn agree(line: &str, body: &serde_json::Value) -> (u16, serde_json::Value) {
        use serde_json::json;
        let reply = match line.split('?').next().unwrap() {
            "POST /sessions" => accept(body),
            "GET /desktop/today" => json!({ "spans": [] }),
            "GET /desktop/projects" => json!({
                "enabled": true, "activeScope": "",
                "scopes": [{ "scope": "", "name": "Personal", "canArchive": true,
                    "canCreate": true, "activeProjectId": null, "projects": [] }],
            }),
            "POST /desktop/projects/enabled" => json!({ "enabled": true }),
            "GET /desktop/working-hours" => json!({ "schedule": null }),
            "GET /desktop/inactivity" => json!({ "policy": null }),
            other => panic!("unexpected request: {other}"),
        };
        (200, reply)
    }

    /// Record `count` separate finished sessions, the last one an hour ago.
    fn finished_sessions(conn: &rusqlite::Connection, count: i64) {
        let now = chrono::Utc::now();
        let tx = conn.unchecked_transaction().unwrap();
        for i in 0..count {
            let start = now - chrono::Duration::hours(2) - chrono::Duration::minutes(2 * i);
            let end = start + chrono::Duration::minutes(1);
            crate::db::insert_closed(&tx, "test", start, end).unwrap();
        }
        tx.commit().unwrap();
    }

    #[test]
    fn each_scope_sends_only_what_it_is_for() {
        let worker = FakeWorker::agreeable();
        let fill = || {
            let conn = worker.database();
            finished_sessions(&conn, 1);
            crate::projects::set_enabled(&conn, true).unwrap();
            conn
        };
        let run = |scope| {
            let mut state = SyncState::default();
            worker
                .run(&fill(), &mut state, &mut Refresh::default(), scope)
                .unwrap()
        };
        run(Scope::Full);
        assert_eq!(
            worker.paths(),
            [
                "POST /sessions",
                "GET /desktop/today",
                "POST /desktop/projects/enabled",
                "GET /desktop/projects",
                "GET /desktop/working-hours",
                "GET /desktop/inactivity",
            ]
        );
        assert_eq!(run(Scope::Flush), 2);
        assert_eq!(
            worker.paths(),
            ["POST /sessions", "POST /desktop/projects/enabled"]
        );
        assert_eq!(run(Scope::Projects), 1);
        assert_eq!(
            worker.paths(),
            ["POST /desktop/projects/enabled", "GET /desktop/projects"]
        );
    }

    impl FakeWorker {
        fn push(&self, conn: &rusqlite::Connection, max_requests: usize) -> Result<usize, String> {
            let client = sync_client(Duration::from_secs(5)).unwrap();
            let endpoint = &self.config.worker_url;
            push_sessions(&client, conn, &self.config, endpoint, max_requests, false)
                .map(|upload| upload.sessions)
                .map_err(|e| e.to_string())
        }

        fn uploaded(&self) -> Vec<Vec<String>> {
            let ids = |body: serde_json::Value| {
                let sessions = body["sessions"].as_array().unwrap();
                sessions
                    .iter()
                    .map(|s| s["id"].as_str().unwrap().to_string())
                    .collect()
            };
            self.take().into_iter().map(|(_, body)| ids(body)).collect()
        }
    }

    fn unsynced_ids(conn: &rusqlite::Connection) -> Vec<String> {
        let sessions = crate::db::unsynced(conn).unwrap();
        sessions.into_iter().map(|s| s.id).collect()
    }

    #[test]
    fn a_backlog_drains_in_chunks_the_worker_accepts_newest_first() {
        let worker = FakeWorker::new(|_, body| {
            if body["sessions"].as_array().unwrap().len() > 500 {
                return (413, serde_json::json!({ "error": "too many sessions" }));
            }
            (200, accept(body))
        });
        let conn = worker.database();
        finished_sessions(&conn, 501);
        let ids = unsynced_ids(&conn);

        assert_eq!(worker.push(&conn, 1), Ok(200));
        assert_eq!(worker.uploaded(), [&ids[301..]]);
        assert_eq!(unsynced_ids(&conn), ids[..301]);

        crate::db::reset_synced(&conn).unwrap();
        assert_eq!(worker.push(&conn, SESSION_REQUESTS_PER_RUN), Ok(501));
        assert_eq!(
            worker.uploaded(),
            [&ids[301..], &ids[101..301], &ids[..101]]
        );
        assert!(unsynced_ids(&conn).is_empty());
        assert_eq!(worker.push(&conn, SESSION_REQUESTS_PER_RUN), Ok(0));
        assert!(worker.take().is_empty());
    }

    #[test]
    fn a_failed_chunk_keeps_what_was_already_acknowledged() {
        use serde_json::json;
        for (status, reply) in [
            (500, json!({})),
            (429, json!({ "error": "too many requests" })),
            (409, json!({ "error": "Tracking is turned off." })),
        ] {
            let mut calls = 0;
            let worker = FakeWorker::new(move |_, body| {
                calls += 1;
                if calls == 2 {
                    (status, reply.clone())
                } else {
                    (200, accept(body))
                }
            });
            let conn = worker.database();
            finished_sessions(&conn, 501);
            let ids = unsynced_ids(&conn);
            let error = worker.push(&conn, SESSION_REQUESTS_PER_RUN).unwrap_err();
            assert!(error.contains(&format!("HTTP {status}")), "{error}");
            assert_eq!(worker.take().len(), 2);
            assert_eq!(unsynced_ids(&conn), ids[..301]);
        }
    }

    #[test]
    fn sessions_the_worker_refuses_do_not_hold_up_older_ones() {
        let mut calls = 0;
        let worker = FakeWorker::new(move |_, body| {
            calls += 1;
            if calls == 1 {
                return (
                    400,
                    serde_json::json!({ "error": "no valid sessions", "accepted": [] }),
                );
            }
            (200, accept(body))
        });
        let conn = worker.database();
        finished_sessions(&conn, 201);
        let ids = unsynced_ids(&conn);
        assert!(worker.push(&conn, 10).unwrap_err().contains("HTTP 400"));
        assert_eq!(worker.take().len(), 2);
        assert_eq!(unsynced_ids(&conn), ids[1..]);
    }

    #[test]
    fn todays_time_comes_with_the_upload_when_the_worker_sends_it() {
        use serde_json::json;
        let now = chrono::Utc::now();
        let (from, to) = (now.timestamp_millis() - 60_000, now.timestamp_millis());
        for (today, asks_again) in [
            (Some(json!([[from, to]])), false),
            (Some(json!([])), false),
            (None, true),
            (Some(json!({ "spans": [] })), true),
            (Some(json!([["soon", null]])), true),
            (Some(json!(null)), true),
        ] {
            let reply = today.clone();
            let worker = FakeWorker::new(move |line, body| {
                let (status, mut answer) = agree(line, body);
                if let (true, Some(today)) = (line.contains("/sessions?since="), &reply) {
                    answer["today"] = today.clone();
                }
                (status, answer)
            });
            let conn = worker.database();
            finished_sessions(&conn, 201);
            let mut state = SyncState::default();
            let mut refresh = Refresh::default();
            let sent = worker.run(&conn, &mut state, &mut refresh, Scope::Full);
            // The first answer about each of the two policies counts as a change.
            assert_eq!(sent.unwrap(), 201 + 2);
            assert!(crate::db::unsynced(&conn).unwrap().is_empty());

            let lines: Vec<_> = worker.take().into_iter().map(|(line, _)| line).collect();
            assert_eq!(lines[0], "POST /sessions");
            let since = lines[1].strip_prefix("POST /sessions?since=").unwrap();
            assert!(!since.contains(['+', ':', ' ']), "{since}");
            let asked: Vec<_> = lines[2..]
                .iter()
                .filter_map(|line| line.strip_prefix("GET /desktop/today?since="))
                .collect();
            assert_eq!(asked, vec![since; usize::from(asks_again)], "{today:?}");
            let stored = crate::db::meta_get(&conn, "today_everywhere").unwrap();
            let expected = match &today {
                Some(spans) if !asks_again => spans.to_string(),
                _ => "[]".into(),
            };
            assert_eq!(stored, Some(expected));
        }
    }

    const MANAGED: [&str; 3] = [
        "today_everywhere",
        "managed_working_hours",
        "managed_inactivity",
    ];

    fn managed(conn: &rusqlite::Connection) -> Vec<&'static str> {
        let kept = |key: &&str| crate::db::meta_get(conn, key).unwrap().is_some();
        MANAGED.into_iter().filter(kept).collect()
    }

    #[test]
    fn a_refused_sign_in_ends_the_run_and_only_401_backs_off() {
        for status in [401, 403] {
            let refusing = std::sync::Arc::new(AtomicBool::new(true));
            let refuses = refusing.clone();
            let worker = FakeWorker::new(move |line, body| {
                if refuses.load(Ordering::SeqCst) {
                    return (status, serde_json::json!({ "error": "denied" }));
                }
                agree(line, body)
            });
            let conn = worker.database();
            for key in MANAGED {
                crate::db::meta_set(&conn, key, "[]").unwrap();
            }
            let now = Instant::now();
            let key = worker.config.account_key();
            let mut state = SyncState {
                policy_refresh: Some((key.clone(), now)),
                ..Default::default()
            };
            let mut refresh = Refresh::default();
            let error = worker
                .run(&conn, &mut state, &mut refresh, Scope::Full)
                .unwrap_err();
            assert!(error.to_string().contains(&status.to_string()), "{error}");
            assert_eq!(worker.paths(), ["GET /desktop/today"]);
            assert!(managed(&conn).is_empty());

            if status == 401 {
                let again = worker.run(&conn, &mut state, &mut refresh, Scope::Full);
                assert_eq!(again.unwrap(), 0);
                assert!(worker.paths().is_empty());
            }

            // Only a refused upload holds back later ones.
            finished_sessions(&conn, 1);
            crate::projects::set_enabled(&conn, true).unwrap();
            for scope in [Scope::Full, Scope::Flush] {
                let again = worker.run(&conn, &mut state, &mut refresh, scope);
                if status == 401 && scope == Scope::Flush {
                    assert_eq!(again.unwrap(), 0);
                    assert!(worker.paths().is_empty());
                } else {
                    assert!(again.unwrap_err().is::<Denied>());
                    assert_eq!(worker.paths(), ["POST /sessions"]);
                }
            }
            assert!(worker.run_manual(&conn, &mut state).is_err());
            assert_eq!(worker.paths(), ["POST /sessions"]);

            // Let back in: the settings that were dropped are fetched at once.
            refusing.store(false, Ordering::SeqCst);
            assert!(worker.run_manual(&conn, &mut state).is_ok());
            assert!(state.denied.is_none());
            assert_eq!(worker.paths().len(), 6);
            assert_eq!(managed(&conn), MANAGED);
        }
    }

    #[test]
    fn a_token_that_may_only_upload_keeps_uploading() {
        // A self-hosted Worker with ALLOW_LEGACY_BEARER_TOKEN.
        let worker = FakeWorker::new(|line, body| {
            if line.starts_with("POST /sessions") {
                (200, accept(body))
            } else {
                (401, serde_json::json!({ "error": "unauthorized" }))
            }
        });
        let conn = worker.database();
        let mut state = SyncState::default();
        let mut refresh = Refresh::default();
        for _ in 0..2 {
            finished_sessions(&conn, 1);
            let run = worker.run(&conn, &mut state, &mut refresh, Scope::Full);
            assert!(run.unwrap_err().is::<Denied>());
            assert_eq!(worker.paths(), ["POST /sessions", "GET /desktop/today"]);
            assert!(crate::db::unsynced(&conn).unwrap().is_empty());

            let idle = worker.run(&conn, &mut state, &mut refresh, Scope::Full);
            assert_eq!(idle.unwrap(), 0);
            assert!(worker.paths().is_empty());
        }
        finished_sessions(&conn, 1);
        let quit = worker.run(&conn, &mut state, &mut refresh, Scope::Flush);
        assert_eq!(quit.unwrap(), 1);
        assert_eq!(worker.paths(), ["POST /sessions"]);
        assert!(crate::db::unsynced(&conn).unwrap().is_empty());
    }

    #[test]
    fn a_401_for_projects_alone_does_not_back_off() {
        // How the Worker answers for an account waiting for approval.
        let worker = FakeWorker::new(|line, _| {
            let status = if line.contains("/desktop/projects") {
                401
            } else {
                403
            };
            (status, serde_json::json!({ "error": "denied" }))
        });
        let conn = worker.database();
        let key = worker.config.account_key();
        let stamp = Some((key, Instant::now()));
        let mut state = SyncState {
            today_refresh: stamp.clone(),
            policy_refresh: stamp,
            ..Default::default()
        };
        let mut refresh = Refresh::default();
        for asked in ["GET /desktop/projects", "GET /desktop/today"] {
            let run = worker.run(&conn, &mut state, &mut refresh, Scope::Full);
            assert!(run.unwrap_err().is::<Denied>());
            assert_eq!(worker.paths(), [asked]);
            assert!(state.denied.is_none());
        }
    }

    #[test]
    fn a_refusal_expires_and_does_not_outlive_the_sign_in() {
        let worker = FakeWorker::new(|_, _| (401, serde_json::json!({})));
        let conn = worker.database();
        let now = Instant::now();
        let mut state = SyncState {
            denied: Some(("another".into(), now)),
            ..Default::default()
        };
        let mut refresh = Refresh::default();
        let run = worker.run(&conn, &mut state, &mut refresh, Scope::Full);
        assert!(run.unwrap_err().is::<Denied>());
        assert_eq!(worker.take().len(), 1);

        let key = worker.config.account_key();
        let again = |after| is_due(&state.denied, &key, now + after, POLICY_INTERVAL);
        assert!(!again(POLICY_INTERVAL - Duration::from_secs(1)));
        assert!(again(POLICY_INTERVAL + Duration::from_secs(60)));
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
        assert_eq!(
            push_sessions(&client, &conn, &cfg, &endpoint, 1, false)
                .unwrap()
                .sessions,
            1
        );
        crate::db::clock_out(&conn, "suspend", start + chrono::Duration::minutes(421)).unwrap();
        assert_eq!(
            push_sessions(&client, &conn, &cfg, &endpoint, 1, false)
                .unwrap()
                .sessions,
            1
        );
        assert!(crate::db::unsynced(&conn).unwrap().is_empty());
        let ends = server.join().unwrap();
        assert_eq!(
            ends,
            vec!["2026-10-29T16:18:00+00:00", "2026-10-29T16:19:00+00:00"]
        );
    }
}
