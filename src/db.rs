//! Local SQLite store — the source of truth for sessions.
//!
//! A **session** is one continuous span the user was present, stored as a row
//! with a UTC start/end and a reason for each edge. Invariant: at most one
//! open session (`end_utc IS NULL`) at a time.
//!
//! Core mutators take an explicit `now` so they can be unit-tested
//! deterministically; the app passes `Utc::now()`.

use std::sync::Mutex;

use chrono::{DateTime, Datelike, Local, TimeZone, Utc};
use rusqlite::{params, Connection, OptionalExtension};

/// When another account last took over, and which one it replaced.
const SWITCHED_KEY: &str = "account_switched";

/// A closed session or bounded snapshot ready to sync to the Worker.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Session {
    pub id: String,
    pub start_utc: String,
    pub end_utc: String,
    pub start_reason: String,
    pub end_reason: String,
    /// IANA timezone active when the session began (for travel-aware reports).
    pub timezone: Option<String>,
}

/// Open (or create) the on-disk database and ensure the schema exists.
pub fn open() -> rusqlite::Result<Connection> {
    let path = crate::paths::db_file().expect("resolve data dir");
    let conn = Connection::open(path)?;
    init_schema(&conn)?;
    Ok(conn)
}

/// Apply schema + pragmas. Separated so tests can use an in-memory connection.
pub fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sessions (
            id           TEXT PRIMARY KEY,
            start_utc    TEXT NOT NULL,
            end_utc      TEXT,
            start_reason TEXT NOT NULL,
            end_reason   TEXT,
            timezone     TEXT,
            synced       INTEGER NOT NULL DEFAULT 0,
            held_for     TEXT
         );
         CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
         CREATE INDEX IF NOT EXISTS idx_sessions_synced ON sessions(synced);
         CREATE INDEX IF NOT EXISTS idx_sessions_end ON sessions(end_utc);
         -- Project switches, sent and unsent. See projects.rs.
         CREATE TABLE IF NOT EXISTS project_changes (
            id         TEXT PRIMARY KEY,
            scope      TEXT NOT NULL,
            project_id TEXT,
            at_ms      INTEGER NOT NULL,
            synced     INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS idx_project_changes_time ON project_changes(scope, at_ms);
         -- Projects made, finished or reopened here and not sent yet.
         CREATE TABLE IF NOT EXISTS project_edits (
            seq        INTEGER PRIMARY KEY AUTOINCREMENT,
            kind       TEXT NOT NULL,
            scope      TEXT NOT NULL,
            project_id TEXT NOT NULL,
            name       TEXT NOT NULL,
            color      TEXT NOT NULL
         );
         -- Ids given out here, and the account's id for the same project.
         CREATE TABLE IF NOT EXISTS project_alias (local_id TEXT PRIMARY KEY, id TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS project_hidden (project_id TEXT PRIMARY KEY);",
    )?;
    // Older installs created `sessions` without these.
    let columns: Vec<String> = conn
        .prepare("PRAGMA table_info(sessions)")?
        .query_map([], |r| r.get(1))?
        .collect::<rusqlite::Result<_>>()?;
    for column in ["timezone", "held_for"] {
        if !columns.iter().any(|c| c == column) {
            let sql = format!("ALTER TABLE sessions ADD COLUMN {column} TEXT");
            if let Err(e) = conn.execute(&sql, []) {
                crate::logln!("could not add sessions.{column}: {e}");
            }
        }
    }
    if let Err(e) = drop_legacy_activity(conn) {
        crate::logln!("could not remove old app activity yet: {e}");
    }
    Ok(())
}

/// Older versions recorded which apps, window titles and sites were used. Drop
/// those tables, then rewrite the file once so nothing is left in its free pages.
fn drop_legacy_activity(conn: &Connection) -> rusqlite::Result<()> {
    const DONE: &str = "activity_dropped_v1";
    let had_tables: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master
                         WHERE type = 'table' AND name IN ('activity', 'activity_day'))",
        [],
        |r| r.get(0),
    )?;
    if had_tables {
        // An older version ran again after the cleanup: the flag no longer holds.
        conn.execute_batch(
            "BEGIN;
             DROP TABLE IF EXISTS activity;
             DROP TABLE IF EXISTS activity_day;
             DELETE FROM meta WHERE key IN
                 ('activity_dropped_v1', 'titles_scrubbed_v1', 'synced_track_projects');
             COMMIT;",
        )?;
    }
    if meta_get(conn, DONE)?.is_some() {
        return Ok(());
    }
    conn.execute_batch("VACUUM")?;
    // The write-ahead log can still hold the old pages.
    let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    if busy == 0 {
        meta_set(conn, DONE, "1")?;
    }
    Ok(())
}

/// UTC instant of local midnight for the calendar day containing `now`. Used to
/// bound "today" queries to the user's wall-clock day.
pub fn local_day_start(now: DateTime<Utc>) -> DateTime<Utc> {
    let local_now = now.with_timezone(&Local);
    let day_start_local = Local
        .with_ymd_and_hms(
            local_now.year(),
            local_now.month(),
            local_now.day(),
            0,
            0,
            0,
        )
        .single()
        .unwrap_or(local_now);
    day_start_local.with_timezone(&Utc)
}

fn fmt(ts: DateTime<Utc>) -> String {
    ts.to_rfc3339()
}

fn parse(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|e| {
            // Today's sessions are read every few seconds, and the log is only
            // rotated at startup.
            static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
            let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
            if seen.len() < 32 && !seen.iter().any(|known| known == s) {
                seen.push(s.to_string());
                crate::logln!("invalid RFC 3339 timestamp {s:?}: {e}");
            }
            Utc::now()
        })
}

const OPEN_SESSION_START: &str = "SELECT start_utc FROM sessions WHERE end_utc IS NULL LIMIT 1";

/// Start time of the currently open session, if any.
pub fn open_session_start(conn: &Connection) -> rusqlite::Result<Option<DateTime<Utc>>> {
    let v: Option<String> = conn
        .prepare_cached(OPEN_SESSION_START)?
        .query_row([], |r| r.get(0))
        .optional()?;
    Ok(v.map(|s| parse(&s)))
}

/// Open a new session. No-op (returns `false`) if one is already open.
pub fn clock_in(conn: &Connection, reason: &str, now: DateTime<Utc>) -> rusqlite::Result<bool> {
    let timezone = iana_time_zone::get_timezone().ok();
    clock_in_with_timezone(conn, reason, now, timezone.as_deref())
}

fn clock_in_with_timezone(
    conn: &Connection,
    reason: &str,
    now: DateTime<Utc>,
    timezone: Option<&str>,
) -> rusqlite::Result<bool> {
    if open_session_start(conn)?.is_some() {
        return Ok(false);
    }
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO sessions (id, start_utc, start_reason, timezone, synced)
         VALUES (?1, ?2, ?3, ?4, 0)",
        params![id, fmt(now), reason, timezone],
    )?;
    Ok(true)
}

/// Set the sessions of account `old` aside and bring back those of `new`. A
/// running session ends for `old` and goes on as a new one for `new`.
pub fn switch_account(
    conn: &Connection,
    old: &str,
    new: &str,
    now: DateTime<Utc>,
) -> rusqlite::Result<()> {
    let running = open_session_start(conn)?.is_some_and(|start| now > start);
    if running {
        conn.execute(
            "INSERT INTO sessions (id, start_utc, start_reason, timezone, synced, held_for)
             SELECT ?1, ?2, start_reason, timezone, 0, ?3 FROM sessions WHERE end_utc IS NULL",
            params![uuid::Uuid::new_v4().to_string(), fmt(now), new],
        )?;
        conn.execute(
            "UPDATE sessions SET end_utc = ?1, end_reason = 'account', synced = 0
              WHERE end_utc IS NULL AND held_for IS NULL",
            [fmt(now)],
        )?;
    } else {
        conn.execute(
            "UPDATE sessions SET held_for = ?1 WHERE end_utc IS NULL",
            [new],
        )?;
    }
    conn.execute(
        "UPDATE sessions SET held_for = ?1 WHERE held_for IS NULL",
        [old],
    )?;
    conn.execute(
        "UPDATE sessions SET held_for = NULL WHERE held_for = ?1",
        [new],
    )?;
    meta_set(conn, SWITCHED_KEY, &format!("{} {old}", fmt(now)))
}

/// The other account that `start` belongs to, if it is from before a switch.
fn earlier_account(conn: &Connection, start: DateTime<Utc>) -> rusqlite::Result<Option<String>> {
    let last = meta_get(conn, SWITCHED_KEY)?;
    Ok(last.and_then(|last| {
        let (at, old) = last.split_once(' ')?;
        (start < parse(at)).then(|| old.to_string())
    }))
}

/// Record a finished span next to whatever session is open, e.g. away time the
/// user says was worked. No-op (returns `false`) when the span is empty.
pub fn insert_closed(
    conn: &Connection,
    reason: &str,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> rusqlite::Result<bool> {
    if end <= start {
        return Ok(false);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let timezone = iana_time_zone::get_timezone().ok();
    conn.execute(
        "INSERT INTO sessions (id, start_utc, end_utc, start_reason, end_reason, timezone, synced, held_for)
         VALUES (?1, ?2, ?3, ?4, ?4, ?5, 0, ?6)",
        params![
            id,
            fmt(start),
            fmt(end),
            reason,
            timezone,
            earlier_account(conn, start)?
        ],
    )?;
    Ok(true)
}

/// Outcome of a `clock_out`.
#[derive(Debug, PartialEq, Eq)]
pub enum ClockOut {
    /// Nothing was open — no-op.
    None,
    /// An open session with real elapsed time was closed.
    Closed,
    /// The open session had zero duration (e.g. an automatic wake immediately
    /// followed by a lock) and was discarded rather than recorded.
    DroppedEmpty,
}

/// Close the open session. Returns `None` if none is open. A session whose end
/// wouldn't advance past its start (no time elapsed) is deleted rather than
/// recorded, so unattended wake/lock blips never reach the timesheet.
pub fn clock_out(
    conn: &Connection,
    reason: &str,
    now: DateTime<Utc>,
) -> rusqlite::Result<ClockOut> {
    let Some(start) = open_session_start(conn)? else {
        return Ok(ClockOut::None);
    };
    if now <= start {
        conn.execute("DELETE FROM sessions WHERE end_utc IS NULL", [])?;
        return Ok(ClockOut::DroppedEmpty);
    }
    conn.execute(
        "UPDATE sessions
            SET end_utc = ?1, end_reason = ?2, synced = 0
          WHERE end_utc IS NULL",
        params![fmt(now), reason],
    )?;
    Ok(ClockOut::Closed)
}

/// Record a liveness timestamp (used to recover from crashes/hard power-off).
pub fn heartbeat(conn: &Connection, now: DateTime<Utc>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('last_alive', ?1)
         ON CONFLICT(key) DO UPDATE SET value = ?1",
        params![fmt(now)],
    )?;
    Ok(())
}

pub fn last_alive(conn: &Connection) -> rusqlite::Result<Option<DateTime<Utc>>> {
    let v: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = 'last_alive'", [], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(v.map(|s| parse(&s)))
}

/// On startup: if a session was left open (crash / hard power-off), close it at
/// the last heartbeat time with reason `crash` (never before its start).
pub fn recover_crashed(conn: &Connection, now: DateTime<Utc>) -> rusqlite::Result<bool> {
    let Some(start) = open_session_start(conn)? else {
        return Ok(false);
    };
    let end = last_alive(conn)?.unwrap_or(now);
    if end <= start {
        // No time elapsed before the crash — drop it rather than record a blip.
        conn.execute("DELETE FROM sessions WHERE end_utc IS NULL", [])?;
        return Ok(false);
    }
    conn.execute(
        "UPDATE sessions
            SET end_utc = ?1, end_reason = 'crash', synced = 0
          WHERE end_utc IS NULL",
        params![fmt(end)],
    )?;
    Ok(true)
}

const OTHER_DEVICES_KEY: &str = "today_everywhere";

/// Remember the account's worked time on every device, as the Worker last
/// reported it in milliseconds.
pub fn set_today_everywhere(conn: &Connection, spans: &[(i64, i64)]) -> rusqlite::Result<()> {
    let raw = serde_json::to_string(spans).expect("plain data");
    meta_set(conn, OTHER_DEVICES_KEY, &raw)
}

/// Forget it, when the account it describes is no longer the one signed in.
pub fn clear_today_everywhere(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM meta WHERE key = ?1", [OTHER_DEVICES_KEY])?;
    Ok(())
}

/// The time worked in the local calendar day containing `now` on any of the
/// account's devices, each moment once. This computer's sessions count as they
/// happen (the open one up to `now`), other devices' as of the last sync.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn today_spans(
    conn: &Connection,
    now: DateTime<Utc>,
) -> rusqlite::Result<Vec<(DateTime<Utc>, DateTime<Utc>)>> {
    let day_start = local_day_start(now);
    let mut spans = local_today_spans(conn, now, day_start)?;
    let elsewhere: Vec<(i64, i64)> = meta_get(conn, OTHER_DEVICES_KEY)?
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    for (start, end) in elsewhere {
        let (Some(start), Some(end)) = (
            DateTime::from_timestamp_millis(start),
            DateTime::from_timestamp_millis(end),
        ) else {
            continue;
        };
        let (start, end) = (start.max(day_start), end.min(now));
        if end > start {
            spans.push((start, end));
        }
    }
    spans.sort();
    let mut merged: Vec<(DateTime<Utc>, DateTime<Utc>)> = Vec::new();
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    Ok(merged)
}

// Disjoint ranges so both lookups can use the end-time index.
const LOCAL_TODAY_SPANS: &str =
    "SELECT start_utc, end_utc FROM sessions WHERE end_utc IS NULL AND held_for IS NULL
     UNION ALL
     SELECT start_utc, end_utc FROM sessions WHERE end_utc >= ?1 AND held_for IS NULL";

fn local_today_spans(
    conn: &Connection,
    now: DateTime<Utc>,
    day_start: DateTime<Utc>,
) -> rusqlite::Result<Vec<(DateTime<Utc>, DateTime<Utc>)>> {
    let mut stmt = conn.prepare_cached(LOCAL_TODAY_SPANS)?;
    let rows = stmt.query_map(params![fmt(day_start)], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
    })?;

    let mut spans = Vec::new();
    for row in rows {
        let (s, e) = row?;
        let start = parse(&s);
        let end = e.map(|x| parse(&x)).unwrap_or(now);
        let seg_start = start.max(day_start);
        let seg_end = end.min(now);
        if seg_end > seg_start {
            spans.push((seg_start, seg_end));
        }
    }
    Ok(spans)
}

/// Total seconds worked so far today, on every device.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn today_total_secs(conn: &Connection, now: DateTime<Utc>) -> rusqlite::Result<i64> {
    let spans = today_spans(conn, now)?;
    Ok(spans.iter().map(|(s, e)| (*e - *s).num_seconds()).sum())
}

/// Closed sessions and a snapshot of live presence through the last heartbeat.
pub fn unsynced(conn: &Connection) -> rusqlite::Result<Vec<Session>> {
    let mut stmt = conn.prepare(
        "SELECT id, start_utc,
                COALESCE(end_utc, (SELECT value FROM meta WHERE key = 'last_alive')),
                start_reason, COALESCE(end_reason, 'checkpoint'), timezone
           FROM sessions
          WHERE synced = 0 AND held_for IS NULL AND (end_utc IS NOT NULL OR
                julianday((SELECT value FROM meta WHERE key = 'last_alive')) > julianday(start_utc))
          ORDER BY start_utc",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Session {
            id: r.get(0)?,
            start_utc: r.get(1)?,
            end_utc: r.get(2)?,
            start_reason: r.get(3)?,
            end_reason: r.get(4)?,
            timezone: r.get(5)?,
        })
    })?;
    rows.collect()
}

/// Whether any session, running or finished, still has to reach the Worker.
pub fn has_unsynced(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sessions WHERE synced = 0 AND held_for IS NULL)",
        [],
        |r| r.get(0),
    )
}

/// Acknowledge only the exact closed version uploaded. Live snapshots stay pending.
pub fn mark_uploaded(
    conn: &Connection,
    uploaded: &[Session],
    ids: &[String],
) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    for session in uploaded.iter().filter(|session| ids.contains(&session.id)) {
        tx.execute(
            "UPDATE sessions SET synced = 1 WHERE id = ?1 AND end_utc = ?2",
            params![session.id, session.end_utc],
        )?;
    }
    tx.commit()
}

/// Clear the synced flag on every session of this account, re-queuing them all for upload.
/// Returns the number of rows reset. Used when the sync endpoint changes so a
/// new Worker receives the full history (the flag is endpoint-agnostic).
pub fn reset_synced(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE sessions SET synced = 0 WHERE synced = 1 AND held_for IS NULL",
        [],
    )
}

/// Read a value from the `meta` key/value table (None if unset).
pub fn meta_get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.prepare_cached("SELECT value FROM meta WHERE key = ?1")?
        .query_row(params![key], |r| r.get(0))
        .optional()
}

/// Upsert a value into the `meta` key/value table.
pub fn meta_set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = ?2",
        params![key, value],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        conn
    }

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn invalid_timestamp_is_logged_before_falling_back_to_now() {
        let before = Utc::now();
        let fallback = parse("invalid-session-time");
        assert!((before..=Utc::now()).contains(&fallback));
        let log = std::fs::read_to_string(crate::paths::log_file().unwrap()).unwrap();
        assert!(log.contains("invalid RFC 3339 timestamp \"invalid-session-time\""));
    }

    #[test]
    fn a_repeated_invalid_timestamp_is_logged_once() {
        for _ in 0..3 {
            parse("repeated-bad-time");
        }
        let log = std::fs::read_to_string(crate::paths::log_file().unwrap()).unwrap();
        assert_eq!(log.matches("\"repeated-bad-time\"").count(), 1);
    }

    #[test]
    fn unsynced_sessions_of_another_account_do_not_count_as_pending() {
        let c = mem();
        assert!(!has_unsynced(&c).unwrap());
        let (start, end) = (t("2026-07-02T09:00:00Z"), t("2026-07-02T10:00:00Z"));
        insert_closed(&c, "manual", start, end).unwrap();
        assert!(has_unsynced(&c).unwrap());
        c.execute("UPDATE sessions SET held_for = 'other@test'", [])
            .unwrap();
        assert!(!has_unsynced(&c).unwrap());
        c.execute("UPDATE sessions SET held_for = NULL, synced = 1", [])
            .unwrap();
        assert!(!has_unsynced(&c).unwrap());
    }

    #[test]
    fn open_session_and_today_lookups_use_the_end_index() {
        let c = mem();
        for (sql, params) in [
            (OPEN_SESSION_START, &[][..]),
            (LOCAL_TODAY_SPANS, &["2026-06-29T00:00:00Z"][..]),
        ] {
            let plan = c
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(rusqlite::params_from_iter(params), |row| {
                    row.get::<_, String>(3)
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert!(
                plan.iter().any(|row| row.contains("idx_sessions_end")),
                "{plan:?}"
            );
            assert!(!plan.iter().any(|row| row.contains("SCAN")), "{plan:?}");
        }
    }

    #[test]
    fn today_counts_other_devices_once_and_only_today() {
        let c = mem();
        let midnight = local_day_start(t("2026-06-29T12:00:00Z"));
        let at = |minutes: i64| midnight + chrono::Duration::minutes(minutes);
        let ms = |minutes: i64| at(minutes).timestamp_millis();
        insert_closed(&c, "manual", at(540), at(600)).unwrap();
        clock_in(&c, "unlock", at(700)).unwrap();
        assert_eq!(today_total_secs(&c, at(720)).unwrap(), 80 * 60);

        // Yesterday evening into today, an overlap with this computer, and a
        // session the other device has reported past this computer's clock.
        set_today_everywhere(
            &c,
            &[(ms(-60), ms(30)), (ms(570), ms(630)), (ms(710), ms(900))],
        )
        .unwrap();
        assert_eq!(
            today_spans(&c, at(720)).unwrap(),
            [(at(0), at(30)), (at(540), at(630)), (at(700), at(720))]
        );
        assert_eq!(today_total_secs(&c, at(720)).unwrap(), 140 * 60);

        clear_today_everywhere(&c).unwrap();
        assert_eq!(today_total_secs(&c, at(720)).unwrap(), 80 * 60);
    }

    #[test]
    fn clock_in_is_idempotent_while_open() {
        let c = mem();
        assert!(clock_in(&c, "resume", t("2026-06-29T10:00:00Z")).unwrap());
        // Second clock-in while already open does nothing.
        assert!(!clock_in(&c, "unlock", t("2026-06-29T10:05:00Z")).unwrap());
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        assert!(open_session_start(&c).unwrap().is_some());
    }

    #[test]
    fn session_keeps_timezone_captured_at_clock_in() {
        let c = mem();
        assert!(clock_in_with_timezone(
            &c,
            "resume",
            t("2026-09-01T13:00:00Z"),
            Some("America/New_York"),
        )
        .unwrap());
        clock_out(&c, "lock", t("2026-09-01T14:00:00Z")).unwrap();

        let pending = unsynced(&c).unwrap();
        assert_eq!(pending[0].timezone.as_deref(), Some("America/New_York"));
    }

    #[test]
    fn clock_out_closes_and_is_idempotent() {
        let c = mem();
        clock_in(&c, "resume", t("2026-06-29T10:00:00Z")).unwrap();
        assert_eq!(
            clock_out(&c, "lock", t("2026-06-29T18:00:00Z")).unwrap(),
            ClockOut::Closed
        );
        assert!(open_session_start(&c).unwrap().is_none());
        // Second clock-out with nothing open is a no-op.
        assert_eq!(
            clock_out(&c, "suspend", t("2026-06-29T18:05:00Z")).unwrap(),
            ClockOut::None
        );
        let (end, reason): (String, String) = c
            .query_row(
                "SELECT end_utc, end_reason FROM sessions LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(reason, "lock");
        assert_eq!(parse(&end), t("2026-06-29T18:00:00Z"));
    }

    #[test]
    fn clock_out_drops_zero_length_session() {
        // The 10:24 blip: an automatic wake clocks in on `resume`, then the
        // machine re-locks in the same instant. No time elapsed, so the session
        // is discarded outright rather than left as a 0-second row.
        let c = mem();
        clock_in(&c, "resume", t("2026-07-07T10:24:16Z")).unwrap();
        assert_eq!(
            clock_out(&c, "lock", t("2026-07-07T10:24:16Z")).unwrap(),
            ClockOut::DroppedEmpty
        );
        assert!(open_session_start(&c).unwrap().is_none());
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        assert!(unsynced(&c).unwrap().is_empty());
    }

    #[test]
    fn crash_recovery_closes_open_session_at_last_alive() {
        let c = mem();
        clock_in(&c, "resume", t("2026-06-29T10:00:00Z")).unwrap();
        heartbeat(&c, t("2026-06-29T12:34:00Z")).unwrap();
        assert!(recover_crashed(&c, t("2026-06-30T09:00:00Z")).unwrap());
        let (end, reason): (String, String) = c
            .query_row(
                "SELECT end_utc, end_reason FROM sessions LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(reason, "crash");
        assert_eq!(parse(&end), t("2026-06-29T12:34:00Z"));
    }

    #[test]
    fn no_recovery_when_all_closed() {
        let c = mem();
        clock_in(&c, "resume", t("2026-06-29T10:00:00Z")).unwrap();
        clock_out(&c, "lock", t("2026-06-29T11:00:00Z")).unwrap();
        assert!(!recover_crashed(&c, t("2026-06-29T12:00:00Z")).unwrap());
    }

    #[test]
    fn checkpoint_survives_weekend_without_final_upload() {
        let c = mem();
        clock_in(&c, "unlock", t("2026-10-29T09:18:00Z")).unwrap();
        heartbeat(&c, t("2026-10-29T16:18:00Z")).unwrap();
        let snapshot = unsynced(&c).unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(parse(&snapshot[0].end_utc), t("2026-10-29T16:18:00Z"));
        let ids = vec![snapshot[0].id.clone()];
        mark_uploaded(&c, &snapshot, &ids).unwrap();
        assert_eq!(unsynced(&c).unwrap().len(), 1);
        clock_out(&c, "suspend", t("2026-10-29T16:19:00Z")).unwrap();
        mark_uploaded(&c, &snapshot, &ids).unwrap();
        let final_upload = unsynced(&c).unwrap();
        assert_eq!(
            final_upload.len(),
            1,
            "old acknowledgement must not clear the final close"
        );
        assert_eq!(parse(&final_upload[0].end_utc), t("2026-10-29T16:19:00Z"));
        mark_uploaded(&c, &final_upload, &ids).unwrap();
        assert!(unsynced(&c).unwrap().is_empty());
    }

    #[test]
    fn unsynced_lists_only_completed_and_mark_clears() {
        let c = mem();
        clock_in(&c, "resume", t("2026-06-29T10:00:00Z")).unwrap();
        clock_out(&c, "lock", t("2026-06-29T11:00:00Z")).unwrap();
        clock_in(&c, "unlock", t("2026-06-29T12:00:00Z")).unwrap(); // still open
        let pending = unsynced(&c).unwrap();
        assert_eq!(pending.len(), 1);
        let ids: Vec<String> = pending.iter().map(|s| s.id.clone()).collect();
        mark_uploaded(&c, &pending, &ids).unwrap();
        assert_eq!(unsynced(&c).unwrap().len(), 0);
    }

    #[test]
    fn reset_synced_requeues_all_completed_sessions() {
        let c = mem();
        // Two completed sessions, both marked synced (as if pushed to a Worker).
        clock_in(&c, "resume", t("2026-06-29T10:00:00Z")).unwrap();
        clock_out(&c, "lock", t("2026-06-29T11:00:00Z")).unwrap();
        clock_in(&c, "unlock", t("2026-06-29T12:00:00Z")).unwrap();
        clock_out(&c, "lock", t("2026-06-29T13:00:00Z")).unwrap();
        let ids: Vec<String> = unsynced(&c).unwrap().iter().map(|s| s.id.clone()).collect();
        let pending = unsynced(&c).unwrap();
        mark_uploaded(&c, &pending, &ids).unwrap();
        assert_eq!(unsynced(&c).unwrap().len(), 0);

        // Switching endpoints re-queues both for the new Worker.
        assert_eq!(reset_synced(&c).unwrap(), 2);
        assert_eq!(unsynced(&c).unwrap().len(), 2);
        // Second reset is a no-op (nothing left marked synced).
        assert_eq!(reset_synced(&c).unwrap(), 0);
    }

    #[test]
    fn meta_get_set_round_trips_and_overwrites() {
        let c = mem();
        assert_eq!(meta_get(&c, "synced_endpoint").unwrap(), None);
        meta_set(&c, "synced_endpoint", "https://a.example").unwrap();
        assert_eq!(
            meta_get(&c, "synced_endpoint").unwrap().as_deref(),
            Some("https://a.example")
        );
        meta_set(&c, "synced_endpoint", "https://b.example").unwrap();
        assert_eq!(
            meta_get(&c, "synced_endpoint").unwrap().as_deref(),
            Some("https://b.example")
        );
    }

    #[test]
    fn insert_closed_leaves_the_open_session_running() {
        let c = mem();
        clock_in(&c, "active", t("2026-06-29T10:30:00Z")).unwrap();
        let (start, end) = (t("2026-06-29T10:00:00Z"), t("2026-06-29T10:30:00Z"));
        assert!(insert_closed(&c, "reclaimed", start, end).unwrap());
        assert!(!insert_closed(&c, "reclaimed", end, end).unwrap());
        assert_eq!(open_session_start(&c).unwrap(), Some(end));

        let pending = unsynced(&c).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(parse(&pending[0].start_utc), start);
        assert_eq!(parse(&pending[0].end_utc), end);
    }

    #[test]
    fn legacy_app_activity_is_erased_from_the_file() {
        const SECRET: &str = "Quarterly-Merger-Secret-Title";
        let dir = std::env::temp_dir().join(format!("clocked-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clocked.db");
        let holds_secret = || {
            std::fs::read_dir(&dir).unwrap().any(|entry| {
                let bytes = std::fs::read(entry.unwrap().path()).unwrap();
                bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes())
            })
        };
        let add_legacy_tables = |c: &Connection| {
            c.execute_batch(
                "CREATE TABLE activity (id INTEGER PRIMARY KEY, title TEXT NOT NULL);
                 CREATE TABLE activity_day (day TEXT PRIMARY KEY, app TEXT NOT NULL);",
            )
            .unwrap();
            for _ in 0..200 {
                c.execute("INSERT INTO activity (title) VALUES (?1)", [SECRET])
                    .unwrap();
            }
        };
        let tables = |c: &Connection| -> i64 {
            c.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'activity%'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };

        {
            let c = Connection::open(&path).unwrap();
            init_schema(&c).unwrap();
            clock_in(&c, "resume", t("2026-06-29T10:00:00Z")).unwrap();
            // An older version writes its tables, before or after the cleanup ran.
            add_legacy_tables(&c);
            assert!(holds_secret());
            init_schema(&c).unwrap();
            assert_eq!(tables(&c), 0);
            assert!(!holds_secret());
            assert!(meta_get(&c, "activity_dropped_v1").unwrap().is_some());
            assert!(open_session_start(&c).unwrap().is_some());
            init_schema(&c).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
