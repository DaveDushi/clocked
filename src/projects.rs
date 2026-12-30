//! Projects: what worked time is spent on, always chosen by hand.
//!
//! Every action is written to the local database first and takes effect at once,
//! signed in or not. [`sync`] later sends what is pending and fetches the
//! account's own list, which wins except where something is still pending.
//!
//! Who worked on what is a list of switches: a project (or none) from a moment
//! on. The Worker never overwrites a switch, and between two at the same moment
//! the one it received last wins. Correcting the past therefore means adding
//! switches at the same moments, never editing old ones.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, Local, Utc};
use reqwest::blocking::{Client, RequestBuilder};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::config::Config;

const SNAPSHOT_KEY: &str = "project_snapshot";
/// `1` or `0` while the account does not know about the choice yet.
const ENABLED_KEY: &str = "projects_enabled_pending";
/// The last local day that was checked for a morning peek.
const PEEK_KEY: &str = "project_peek_day";

/// Longest project name, in UTF-16 units, that the Worker accepts.
pub const MAX_NAME: usize = 128;
/// How far back a switch can be corrected.
const SINCE_WINDOW_MS: i64 = 60 * 60_000;
const SWITCHES_PER_REQUEST: usize = 100;

const COLORS: [&str; 8] = [
    "#f2a950", "#4f8fe8", "#3fb27f", "#c76bd6", "#e5646e", "#35b5c4", "#9a86f0", "#d4b13c",
];

type AnyError = Box<dyn std::error::Error>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub color: String,
    #[serde(default)]
    pub archived_at: Option<i64>,
}

/// A workspace: the personal one has an empty id, a team has its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scope {
    scope: String,
    name: String,
    can_create: bool,
    can_archive: bool,
    active_project_id: Option<String>,
    projects: Vec<Project>,
}

impl Scope {
    fn add(&mut self, project: Project) {
        self.projects.retain(|p| p.id != project.id);
        self.projects.push(project);
        self.projects.sort_by_key(|p| p.name.to_lowercase());
    }

    fn has(&self, id: &str) -> bool {
        self.projects.iter().any(|p| p.id == id)
    }
}

/// The reply to `GET /desktop/projects`, also how it is cached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    enabled: bool,
    active_scope: String,
    scopes: Vec<Scope>,
}

impl Snapshot {
    /// Before the first sync, or without an account.
    fn standalone() -> Self {
        Self {
            enabled: false,
            active_scope: String::new(),
            scopes: vec![Scope {
                scope: String::new(),
                name: "Personal".into(),
                can_create: true,
                can_archive: true,
                active_project_id: None,
                projects: Vec::new(),
            }],
        }
    }

    fn scope_mut(&mut self, scope: &str) -> Option<&mut Scope> {
        self.scopes.iter_mut().find(|s| s.scope == scope)
    }

    fn current(&self) -> Option<&Scope> {
        self.scopes.iter().find(|s| s.scope == self.active_scope)
    }
}

/// What a picker shows: the active workspace as this computer sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct View {
    pub enabled: bool,
    pub scope_name: String,
    /// There is another workspace to switch to.
    pub several_scopes: bool,
    pub can_create: bool,
    pub can_archive: bool,
    pub active: Option<Project>,
    pub projects: Vec<Project>,
    /// Hidden on this computer. Still found by typing the name.
    pub hidden: Vec<Project>,
}

impl View {
    /// Whether to show Projects at all.
    pub fn in_use(&self) -> bool {
        self.enabled || !self.projects.is_empty() || !self.hidden.is_empty()
    }
}

/// A switch that can still be moved back in time or undone.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Switched {
    scope: String,
    project: Option<String>,
    at_ms: i64,
    /// What was active over the hour before, oldest first.
    before: Vec<(i64, Option<String>)>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Switched {
    pub fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }

    /// What was active until the switch.
    pub fn previous(&self) -> Option<&str> {
        self.before.last()?.1.as_deref()
    }

    pub fn at(&self) -> DateTime<Local> {
        DateTime::from_timestamp_millis(self.at_ms)
            .unwrap_or_default()
            .with_timezone(&Local)
    }
}

/// A finished or hidden project that can still be brought back.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Removed {
    pub project: Project,
    /// Only hidden on this computer, rather than finished for everyone.
    pub hidden: bool,
    scope: String,
    cleared: Option<Switched>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Switched(Switched),
    AlreadyActive,
    /// No such project, and this account may not add one here.
    NotAllowed,
    InvalidName,
}

// ---------------------------------------------------------------------------
// Local state
// ---------------------------------------------------------------------------

/// The app, its sync thread and the command line share the database, so every
/// read-then-write takes the write lock up front.
fn write<R>(
    conn: &Connection,
    change: impl FnOnce(&Connection) -> rusqlite::Result<R>,
) -> rusqlite::Result<R> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let result = change(&tx)?;
    tx.commit()?;
    Ok(result)
}

fn load(conn: &Connection) -> rusqlite::Result<Snapshot> {
    let cached = crate::db::meta_get(conn, SNAPSHOT_KEY)?;
    Ok(cached
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(Snapshot::standalone))
}

fn save(conn: &Connection, snapshot: &Snapshot) -> rusqlite::Result<()> {
    let raw = serde_json::to_string(snapshot).expect("snapshot is plain data");
    crate::db::meta_set(conn, SNAPSHOT_KEY, &raw)
}

const TABLES: [(&str, &str); 4] = [
    ("project_changes", "id, scope, project_id, at_ms, synced"),
    ("project_edits", "kind, scope, project_id, name, color"),
    ("project_alias", "local_id, id"),
    ("project_hidden", "project_id"),
];
const KEYS: [&str; 3] = [SNAPSHOT_KEY, ENABLED_KEY, PEEK_KEY];

/// Everything here about one account's projects, sent or not.
#[derive(Serialize, Deserialize)]
pub struct Parked {
    /// The rows of each table as JSON, oldest first.
    tables: HashMap<String, String>,
    meta: HashMap<String, String>,
}

/// Take the current account's projects out, leaving a clean start.
pub fn park(tx: &Connection) -> rusqlite::Result<Parked> {
    let mut parked = Parked {
        tables: HashMap::new(),
        meta: HashMap::new(),
    };
    for (table, columns) in TABLES {
        let rows = tx.query_row(
            &format!(
                "SELECT json_group_array(json(row)) FROM
                   (SELECT json_array({columns}) AS row FROM {table} ORDER BY rowid)"
            ),
            [],
            |r| r.get(0),
        )?;
        parked.tables.insert(table.into(), rows);
        tx.execute(&format!("DELETE FROM {table}"), [])?;
    }
    for key in KEYS {
        if let Some(value) = crate::db::meta_get(tx, key)? {
            parked.meta.insert(key.into(), value);
            tx.execute("DELETE FROM meta WHERE key = ?1", [key])?;
        }
    }
    Ok(parked)
}

/// Bring back what [`park`] took out.
pub fn unpark(tx: &Connection, parked: &Parked) -> rusqlite::Result<()> {
    for (table, columns) in TABLES {
        let Some(rows) = parked.tables.get(table) else {
            continue;
        };
        let values: Vec<String> = (0..columns.split(',').count())
            .map(|i| format!("json_extract(value, '$[{i}]')"))
            .collect();
        tx.execute(
            &format!(
                "INSERT INTO {table} ({columns}) SELECT {} FROM json_each(?1) ORDER BY key",
                values.join(", ")
            ),
            [rows],
        )?;
    }
    for (key, value) in &parked.meta {
        crate::db::meta_set(tx, key, value)?;
    }
    Ok(())
}

/// How many switches and edits the account has not heard of yet.
#[cfg(test)]
pub fn unsent(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT (SELECT count(*) FROM project_changes WHERE synced = 0)
              + (SELECT count(*) FROM project_edits)",
        [],
        |r| r.get(0),
    )
}

/// Whether [`push`] has anything to send.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn has_unsent(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM project_changes WHERE synced = 0)
             OR EXISTS (SELECT 1 FROM project_edits)
             OR EXISTS (SELECT 1 FROM meta WHERE key = ?1)",
        [ENABLED_KEY],
        |r| r.get(0),
    )
}

/// The id a project has now: one made here gets the account's id once uploaded.
fn resolve(conn: &Connection, id: &str) -> rusqlite::Result<String> {
    let known = conn
        .query_row(
            "SELECT id FROM project_alias WHERE local_id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(known.unwrap_or_else(|| id.to_string()))
}

/// The latest switch in `scope`, as (moment, project).
fn latest(conn: &Connection, scope: &str) -> rusqlite::Result<Option<(i64, Option<String>)>> {
    conn.query_row(
        "SELECT at_ms, project_id FROM project_changes WHERE scope = ?1
          ORDER BY at_ms DESC, rowid DESC LIMIT 1",
        [scope],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

fn has_pending(conn: &Connection, scope: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM project_changes WHERE scope = ?1 AND synced = 0)",
        [scope],
        |r| r.get(0),
    )
}

/// Record a switch. An older one for the same moment stays: the Worker may already
/// have it, and `AFTER_ID` says which came last.
fn put(conn: &Connection, scope: &str, project: Option<&str>, at_ms: i64) -> rusqlite::Result<()> {
    insert(conn, scope, project, at_ms, false)
}

fn insert(
    conn: &Connection,
    scope: &str,
    project: Option<&str>,
    at_ms: i64,
    synced: bool,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO project_changes (id, scope, project_id, at_ms, synced)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            uuid::Uuid::new_v4().to_string(),
            scope,
            project,
            at_ms,
            synced
        ],
    )?;
    Ok(())
}

fn add_edit(conn: &Connection, kind: &str, scope: &str, p: &Project) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO project_edits (kind, scope, project_id, name, color)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![kind, scope, p.id, p.name, p.color],
    )?;
    Ok(())
}

/// Something done to a project here that the account has not heard of yet.
struct Edit {
    seq: i64,
    kind: String,
    scope: String,
    project: Project,
}

fn edits(conn: &Connection) -> rusqlite::Result<Vec<Edit>> {
    conn.prepare(
        "SELECT seq, kind, scope, project_id, name, color FROM project_edits ORDER BY seq",
    )?
    .query_map([], |r| {
        Ok(Edit {
            seq: r.get(0)?,
            kind: r.get(1)?,
            scope: r.get(2)?,
            project: Project {
                id: r.get(3)?,
                name: r.get(4)?,
                color: r.get(5)?,
                archived_at: None,
            },
        })
    })?
    .collect()
}

/// Who hours can go to, as (id, name), and the active id. Empty until the account
/// belongs to a team: with only the personal one there is nothing to choose.
#[cfg(any(windows, target_os = "macos", test))]
pub fn teams(conn: &Connection) -> rusqlite::Result<(String, Vec<(String, String)>)> {
    let state = load(conn)?;
    let mut teams: Vec<_> = state
        .scopes
        .into_iter()
        .map(|s| (s.scope, s.name))
        .collect();
    if teams.len() < 2 {
        teams.clear();
    }
    Ok((state.active_scope, teams))
}

/// Send hours to `team` from now on, then fetch its projects on the next sync.
#[cfg(any(windows, target_os = "macos"))]
pub fn switch_team(cfg: &Config, team: &str) -> Result<(), AnyError> {
    let request = Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .build()?
        .post(format!(
            "{}/desktop/work",
            cfg.effective_worker_url().trim_end_matches('/')
        ))
        .json(&serde_json::json!({"action": "switch", "to": team}));
    crate::live::send(cfg, request)?.error_for_status()?;
    request_refresh();
    // Working hours and inactivity follow the team.
    crate::sync::request_policy();
    Ok(())
}

pub fn view(conn: &Connection) -> rusqlite::Result<View> {
    let snapshot = load(conn)?;
    let Some(scope) = snapshot.current() else {
        return Ok(View::default());
    };
    let hidden_ids: Vec<String> = conn
        .prepare("SELECT project_id FROM project_hidden")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let is_active = |p: &Project| Some(&p.id) == scope.active_project_id.as_ref();
    let (projects, hidden) = scope
        .projects
        .iter()
        .filter(|p| p.archived_at.is_none())
        .cloned()
        .partition::<Vec<_>, _>(|p| is_active(p) || !hidden_ids.contains(&p.id));
    Ok(View {
        enabled: snapshot.enabled,
        scope_name: scope.name.clone(),
        several_scopes: snapshot.scopes.len() > 1,
        can_create: scope.can_create,
        can_archive: scope.can_archive,
        active: projects.iter().find(|p| is_active(p)).cloned(),
        projects,
        hidden,
    })
}

/// Whole minutes worked today, on every device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Today {
    pub total: i64,
    pub by_project: HashMap<String, i64>,
}

/// Split today's sessions by what the active workspace's switches say. Time
/// worked for another workspace counts towards the project left active here.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn today(conn: &Connection, now: DateTime<Utc>) -> rusqlite::Result<Today> {
    let scope = load(conn)?.active_scope;
    let day_start = crate::db::local_day_start(now).timestamp_millis();
    let switches: Vec<(i64, Option<String>)> = conn
        .prepare(
            "SELECT at_ms, project_id FROM project_changes
              WHERE scope = ?1 AND at_ms >= COALESCE(
                  (SELECT MAX(at_ms) FROM project_changes WHERE scope = ?1 AND at_ms <= ?2), ?2)
              ORDER BY at_ms, rowid",
        )?
        .query_map(params![scope, day_start], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut total = 0;
    let mut by_project: HashMap<String, i64> = HashMap::new();
    for (start, end) in crate::db::today_spans(conn, now)? {
        let (start, end) = (start.timestamp_millis(), end.timestamp_millis());
        total += end - start;
        for (i, (from, project)) in switches.iter().enumerate() {
            let until = switches.get(i + 1).map_or(i64::MAX, |(at, _)| *at);
            let worked = end.min(until) - start.max(*from);
            if let (Some(project), true) = (project, worked > 0) {
                *by_project.entry(project.clone()).or_default() += worked;
            }
        }
    }
    by_project.values_mut().for_each(|ms| *ms /= 60_000);
    Ok(Today {
        total: total / 60_000,
        by_project,
    })
}

/// Turn Projects on or off for the account.
pub fn set_enabled(conn: &Connection, enabled: bool) -> rusqlite::Result<()> {
    write(conn, |tx| {
        let mut snapshot = load(tx)?;
        snapshot.enabled = enabled;
        save(tx, &snapshot)?;
        crate::db::meta_set(tx, ENABLED_KEY, if enabled { "1" } else { "0" })
    })
}

/// Record every pick. Only a change of project offers a correction.
pub fn switch(
    conn: &Connection,
    project: Option<&str>,
    now: DateTime<Utc>,
) -> rusqlite::Result<Option<Switched>> {
    write(conn, |tx| {
        let id = project.map(|id| resolve(tx, id)).transpose()?;
        let mut snapshot = load(tx)?;
        let known = |id: &String| snapshot.current().is_some_and(|s| s.has(id));
        if id.as_ref().is_some_and(|id| !known(id)) {
            return Ok(None);
        }
        let switched = switch_in(tx, &mut snapshot, id, now)?;
        save(tx, &snapshot)?;
        Ok(switched)
    })
}

/// [`switch`] within a transaction. The caller saves `snapshot`.
fn switch_in(
    tx: &Connection,
    snapshot: &mut Snapshot,
    project: Option<String>,
    now: DateTime<Utc>,
) -> rusqlite::Result<Option<Switched>> {
    if let Some(id) = &project {
        tx.execute("DELETE FROM project_hidden WHERE project_id = ?1", [id])?;
    }
    let name = snapshot.active_scope.clone();
    let Some(scope) = snapshot.scope_mut(&name) else {
        return Ok(None);
    };
    // A clock that was set back must not file this behind an earlier switch.
    let after_latest = latest(tx, &name)?.map_or(i64::MIN, |(at, _)| at + 1);
    let at_ms = now.timestamp_millis().max(after_latest);
    // Another device may have switched since the last pull.
    if scope.active_project_id == project {
        put(tx, &name, project.as_deref(), at_ms)?;
        return Ok(None);
    }
    let before = recent_history(tx, &name, at_ms)?;
    put(tx, &name, project.as_deref(), at_ms)?;
    scope.active_project_id = project.clone();
    Ok(Some(Switched {
        scope: name,
        project,
        at_ms,
        before,
    }))
}

/// What was active over the hour before `at_ms`. What came before the first
/// known switch is unknown; most likely it was the same project.
fn recent_history(
    conn: &Connection,
    scope: &str,
    at_ms: i64,
) -> rusqlite::Result<Vec<(i64, Option<String>)>> {
    let start = at_ms - SINCE_WINDOW_MS;
    let earlier: Option<Option<String>> = conn
        .query_row(
            "SELECT project_id FROM project_changes WHERE scope = ?1 AND at_ms <= ?2
              ORDER BY at_ms DESC, rowid DESC LIMIT 1",
            params![scope, start],
            |r| r.get(0),
        )
        .optional()?;
    let within: Vec<(i64, Option<String>)> = conn
        .prepare(
            "SELECT at_ms, project_id FROM project_changes
              WHERE scope = ?1 AND at_ms > ?2 AND at_ms < ?3 ORDER BY at_ms, rowid",
        )?
        .query_map(params![scope, start, at_ms], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let first = earlier.or_else(|| within.first().map(|(_, project)| project.clone()));
    Ok(std::iter::once((i64::MIN, first.flatten()))
        .chain(within)
        .collect())
}

/// Move a switch `minutes` back from when it was made. `None` undoes it.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn set_since(
    conn: &Connection,
    switched: &Switched,
    minutes: Option<i64>,
) -> rusqlite::Result<()> {
    write(conn, |tx| {
        let mut snapshot = load(tx)?;
        place(tx, &mut snapshot, switched, minutes)?;
        save(tx, &snapshot)
    })
}

/// Make the hour up to a switch read as asked, by adding a newer switch wherever
/// the recorded one says something else.
#[cfg_attr(not(windows), allow(dead_code))]
fn place(
    tx: &Connection,
    snapshot: &mut Snapshot,
    switched: &Switched,
    minutes: Option<i64>,
) -> rusqlite::Result<()> {
    let Switched {
        scope,
        project,
        at_ms,
        before,
    } = switched;
    let current_id = |id: &Option<String>| id.as_deref().map(|id| resolve(tx, id)).transpose();
    let start = minutes.map(|m| at_ms - (m * 60_000).clamp(0, SINCE_WINDOW_MS));
    let mut moments: Vec<i64> = tx
        .prepare("SELECT at_ms FROM project_changes WHERE scope = ?1 AND at_ms BETWEEN ?2 AND ?3")?
        .query_map(params![scope, at_ms - SINCE_WINDOW_MS, at_ms], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    moments.extend(start);
    moments.sort_unstable();
    moments.dedup();
    for moment in moments {
        let wanted = if start.is_some_and(|start| moment >= start) {
            current_id(project)?
        } else {
            let known = before.iter().rev().find(|(at, _)| *at <= moment);
            known.map_or(Ok(None), |(_, id)| current_id(id))?
        };
        let recorded: Option<Option<String>> = tx
            .query_row(
                "SELECT project_id FROM project_changes WHERE scope = ?1 AND at_ms = ?2
                  ORDER BY rowid DESC LIMIT 1",
                params![scope, moment],
                |r| r.get(0),
            )
            .optional()?;
        if recorded.as_ref() != Some(&wanted) {
            put(tx, scope, wanted.as_deref(), moment)?;
        }
    }
    let active = latest(tx, scope)?.and_then(|(_, project)| project);
    if let Some(scope) = snapshot.scope_mut(scope) {
        scope.active_project_id = active.filter(|id| scope.has(id));
    }
    Ok(())
}

/// Switch to the project called `name`, adding it when there is none.
pub fn choose(conn: &Connection, name: &str, now: DateTime<Utc>) -> rusqlite::Result<Choice> {
    let name = name.trim();
    if name.is_empty()
        || name.encode_utf16().count() > MAX_NAME
        || name.chars().any(char::is_control)
    {
        return Ok(Choice::InvalidName);
    }
    let same = |p: &Project| p.name.to_lowercase() == name.to_lowercase();
    write(conn, |tx| {
        let mut snapshot = load(tx)?;
        let Some(scope) = snapshot.current() else {
            return Ok(Choice::NotAllowed);
        };
        let id = if let Some(existing) = scope.projects.iter().find(|p| same(p)) {
            existing.id.clone()
        } else if !scope.can_create {
            return Ok(Choice::NotAllowed);
        } else {
            let scope_id = scope.scope.clone();
            // Finished here a moment ago: bring that one back instead.
            let finished = edits(tx)?
                .into_iter()
                .rfind(|e| e.kind == "archive" && e.scope == scope_id && same(&e.project));
            let project = match finished {
                Some(edit) => {
                    reopen(tx, &scope_id, &edit.project)?;
                    edit.project
                }
                None => {
                    let project = Project {
                        id: uuid::Uuid::new_v4().to_string(),
                        name: name.to_string(),
                        color: next_color(&scope.projects).to_string(),
                        archived_at: None,
                    };
                    add_edit(tx, "create", &scope_id, &project)?;
                    project
                }
            };
            // The Worker does the same for a personal project.
            snapshot.enabled |= scope_id.is_empty();
            let id = project.id.clone();
            if let Some(scope) = snapshot.scope_mut(&scope_id) {
                scope.add(project);
            }
            id
        };
        let switched = switch_in(tx, &mut snapshot, Some(id), now)?;
        save(tx, &snapshot)?;
        Ok(switched.map_or(Choice::AlreadyActive, Choice::Switched))
    })
}

/// The first colour not in use, then round again.
fn next_color(projects: &[Project]) -> &'static str {
    COLORS
        .into_iter()
        .find(|c| !projects.iter().any(|p| p.color.eq_ignore_ascii_case(c)))
        .unwrap_or(COLORS[projects.len() % COLORS.len()])
}

/// Undo an archive, whether or not the account has heard of it.
fn reopen(tx: &Connection, scope: &str, project: &Project) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM project_edits WHERE project_id = ?1 AND kind = 'archive'",
        [&project.id],
    )?;
    add_edit(tx, "restore", scope, project)
}

/// Take a project off the list: finish it when allowed to, otherwise hide it on
/// this computer. If it was active, nothing is from now on.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn remove(
    conn: &Connection,
    id: &str,
    now: DateTime<Utc>,
) -> rusqlite::Result<Option<Removed>> {
    write(conn, |tx| {
        let id = resolve(tx, id)?;
        let mut snapshot = load(tx)?;
        let Some(scope) = snapshot.current() else {
            return Ok(None);
        };
        let Some(project) = scope.projects.iter().find(|p| p.id == id).cloned() else {
            return Ok(None);
        };
        let (scope_id, hidden) = (scope.scope.clone(), !scope.can_archive);
        let cleared = if scope.active_project_id.as_ref() == Some(&id) {
            switch_in(tx, &mut snapshot, None, now)?
        } else {
            None
        };
        if hidden {
            tx.execute(
                "INSERT OR IGNORE INTO project_hidden (project_id) VALUES (?1)",
                [&id],
            )?;
        } else {
            tx.execute(
                "DELETE FROM project_edits WHERE project_id = ?1 AND kind = 'restore'",
                [&id],
            )?;
            add_edit(tx, "archive", &scope_id, &project)?;
            if let Some(scope) = snapshot.scope_mut(&scope_id) {
                scope.projects.retain(|p| p.id != id);
            }
        }
        save(tx, &snapshot)?;
        Ok(Some(Removed {
            project,
            hidden,
            scope: scope_id,
            cleared,
        }))
    })
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn undo_remove(conn: &Connection, removed: &Removed) -> rusqlite::Result<()> {
    write(conn, |tx| {
        let project = Project {
            id: resolve(tx, &removed.project.id)?,
            ..removed.project.clone()
        };
        let mut snapshot = load(tx)?;
        if removed.hidden {
            tx.execute(
                "DELETE FROM project_hidden WHERE project_id = ?1",
                [&project.id],
            )?;
        } else {
            reopen(tx, &removed.scope, &project)?;
            if let Some(scope) = snapshot.scope_mut(&removed.scope) {
                scope.add(project);
            }
        }
        if let Some(cleared) = &removed.cleared {
            place(tx, &mut snapshot, cleared, None)?;
        }
        save(tx, &snapshot)
    })
}

/// The project to ask "still on this?" about: tracking started for the first
/// time today, and the project was picked on an earlier day. Answers once a day.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn morning_peek(conn: &Connection, now: DateTime<Local>) -> rusqlite::Result<Option<Project>> {
    let today = now.date_naive().to_string();
    if crate::db::meta_get(conn, PEEK_KEY)?.as_ref() == Some(&today) {
        return Ok(None);
    }
    let day_start = crate::db::local_day_start(now.with_timezone(&Utc));
    let began_today =
        crate::db::open_session_start(conn)?.is_some_and(|started| started >= day_start);
    if !began_today {
        return Ok(None);
    }
    crate::db::meta_set(conn, PEEK_KEY, &today)?;
    let snapshot = load(conn)?;
    let picked = latest(conn, &snapshot.active_scope)?;
    if picked.is_none_or(|(at, _)| at >= day_start.timestamp_millis()) {
        return Ok(None);
    }
    Ok(view(conn)?.active)
}

// ---------------------------------------------------------------------------
// Sync
// ---------------------------------------------------------------------------

static REFRESH: AtomicBool = AtomicBool::new(false);

/// Fetch the list on the next sync, even if nothing is pending and none is due.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn request_refresh() {
    REFRESH.store(true, Ordering::SeqCst);
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn refresh_requested() -> bool {
    REFRESH.load(Ordering::SeqCst)
}

pub fn take_refresh() -> bool {
    REFRESH.swap(false, Ordering::SeqCst)
}

struct Api<'a> {
    client: &'a Client,
    cfg: &'a Config,
    base: String,
}

enum Reply<T> {
    Done(T),
    /// The Worker understood and said no. Asking again will not help.
    Refused {
        status: u16,
        message: String,
    },
}

impl<'a> Api<'a> {
    fn new(client: &'a Client, cfg: &'a Config) -> Self {
        let endpoint = cfg.effective_worker_url().trim_end_matches('/');
        Self {
            client,
            cfg,
            base: format!("{endpoint}/desktop/projects"),
        }
    }

    fn send<T: serde::de::DeserializeOwned>(
        &self,
        request: RequestBuilder,
    ) -> Result<Reply<T>, AnyError> {
        #[derive(Deserialize)]
        struct Refusal {
            error: String,
        }
        let response = crate::live::send(self.cfg, request)?;
        let status = response.status().as_u16();
        // A 403 here is about one project, not about the sign-in.
        if status == 401 {
            return Err(crate::sync::Denied(status, crate::sync::Route::Projects).into());
        }
        if matches!(status, 400 | 403 | 404 | 409) {
            let message = match response.json::<Refusal>() {
                Ok(refusal) => refusal.error,
                // A Worker from before Projects.
                Err(_) if status == 404 => String::new(),
                Err(_) => return Err(format!("HTTP {status} on /desktop/projects").into()),
            };
            return Ok(Reply::Refused { status, message });
        }
        Ok(Reply::Done(response.error_for_status()?.json()?))
    }

    fn post<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<Reply<T>, AnyError> {
        let url = format!("{}{path}", self.base);
        self.send(self.client.post(url).json(body))
    }

    /// `None` when this Worker has no Projects.
    fn list(&self) -> Result<Option<Snapshot>, AnyError> {
        match self.send(self.client.get(&self.base))? {
            Reply::Done(snapshot) => Ok(Some(snapshot)),
            Reply::Refused { status: 404, .. } => Ok(None),
            Reply::Refused { status, message } => Err(format!("HTTP {status}: {message}").into()),
        }
    }
}

/// Fetch the list after sending changes or when a refresh is due.
pub fn sync(
    client: &Client,
    conn: &Connection,
    cfg: &Config,
    refresh: bool,
) -> Result<usize, AnyError> {
    if !cfg.is_configured() {
        return Ok(0);
    }
    let api = Api::new(client, cfg);
    let sent = push(&api, conn);
    if refresh || !matches!(sent, Ok(0)) {
        let pulled = api.list().and_then(|snapshot| match snapshot {
            Some(snapshot) => Ok(write(conn, |tx| merge(tx, snapshot, Utc::now()))?),
            None => Ok(()),
        });
        if let Err(e) = pulled {
            request_refresh();
            return Err(sent.err().unwrap_or(e));
        }
    }
    sent
}

/// Send changes without fetching the list, when there is no time to show it.
pub fn push_pending(client: &Client, conn: &Connection, cfg: &Config) -> Result<usize, AnyError> {
    if !cfg.is_configured() {
        return Ok(0);
    }
    push(&Api::new(client, cfg), conn)
}

/// Replace the cached list, keeping what the account has not heard of yet.
fn merge(tx: &Connection, mut server: Snapshot, now: DateTime<Utc>) -> rusqlite::Result<()> {
    for edit in edits(tx)? {
        let Some(scope) = server.scope_mut(&edit.scope) else {
            continue;
        };
        if edit.kind == "archive" {
            scope.projects.retain(|p| p.id != edit.project.id);
        } else {
            scope.add(edit.project);
            server.enabled |= edit.kind == "create" && edit.scope.is_empty();
        }
    }
    if let Some(enabled) = crate::db::meta_get(tx, ENABLED_KEY)? {
        server.enabled = enabled == "1";
    }
    for scope in &mut server.scopes {
        let known = latest(tx, &scope.scope)?;
        if has_pending(tx, &scope.scope)? {
            let picked = known.and_then(|(_, project)| project);
            scope.active_project_id = picked.filter(|id| scope.has(id));
        } else if known.as_ref().map(|(_, p)| p) != Some(&scope.active_project_id)
            && (known.is_some() || scope.active_project_id.is_some())
        {
            // Switched on another device. Remember it, so that correcting a
            // later switch does not write over it.
            let after_latest = known.map_or(i64::MIN, |(at, _)| at + 1);
            let at_ms = now.timestamp_millis().max(after_latest);
            let active = scope.active_project_id.as_deref();
            insert(tx, &scope.scope, active, at_ms, true)?;
        }
    }
    save(tx, &server)
}

/// The order matters: a project must exist and be open when a switch to it
/// arrives, and be finished only after that.
fn push(api: &Api, conn: &Connection) -> Result<usize, AnyError> {
    let mut sent = 0;
    for edit in edits(conn)?.iter().filter(|e| e.kind == "create") {
        if !push_create(api, conn, edit)? {
            return Ok(sent);
        }
        sent += 1;
    }
    if let Some(enabled) = crate::db::meta_get(conn, ENABLED_KEY)? {
        let body = serde_json::json!({ "enabled": enabled == "1" });
        if let Reply::Refused { .. } = api.post::<serde_json::Value>("/enabled", &body)? {
            return Ok(sent);
        }
        conn.execute(
            "DELETE FROM meta WHERE key = ?1 AND value = ?2",
            [ENABLED_KEY, &enabled],
        )?;
        sent += 1;
    }
    sent += push_archived(api, conn, "restore", false)?;
    sent += push_switches(api, conn)?;
    sent += push_archived(api, conn, "archive", true)?;
    Ok(sent)
}

/// The switch recorded just before `c` in its scope.
const AFTER_ID: &str = "(SELECT p.id FROM project_changes p
      WHERE p.scope = c.scope AND (p.at_ms, p.rowid) < (c.at_ms, c.rowid)
      ORDER BY p.at_ms DESC, p.rowid DESC LIMIT 1)";

/// This computer's clock may be wrong. The Worker compares this with a switch's
/// own time to learn its age, so read it for every attempt.
fn sent_at_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// Returns false when this Worker has no Projects.
fn push_create(api: &Api, conn: &Connection, edit: &Edit) -> Result<bool, AnyError> {
    #[derive(Deserialize)]
    struct Created {
        project: Project,
    }
    // The first switch to the new project travels with it.
    let first: Option<(String, i64, Option<String>)> = conn
        .query_row(
            &format!(
                "SELECT id, at_ms, {AFTER_ID} FROM project_changes c
                  WHERE project_id = ?1 AND synced = 0 ORDER BY at_ms, rowid LIMIT 1"
            ),
            [&edit.project.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let mut body = serde_json::json!({
        "scope": edit.scope,
        "name": edit.project.name,
        "color": edit.project.color,
        "activate": first.is_some(),
    });
    if let Some((id, at_ms, after_id)) = &first {
        body["changeId"] = id.as_str().into();
        body["atMs"] = (*at_ms).into();
        body["afterId"] = after_id.as_deref().into();
        body["sentAtMs"] = sent_at_ms().into();
    }
    match api.post::<Created>("", &body)? {
        Reply::Done(Created { project }) => {
            write(conn, |tx| {
                if let Some((id, ..)) = &first {
                    tx.execute("UPDATE project_changes SET synced = 1 WHERE id = ?1", [id])?;
                }
                adopt(tx, edit, project)
            })?;
        }
        // The name exists: made elsewhere, or by an earlier try whose reply got lost.
        Reply::Refused { status: 409, .. } => {
            let mut list = api.list()?.ok_or("projects went away")?;
            let name = edit.project.name.to_lowercase();
            let existing = list
                .scope_mut(&edit.scope)
                .and_then(|s| s.projects.iter().find(|p| p.name.to_lowercase() == name))
                .ok_or("project name is taken but not listed")?
                .clone();
            write(conn, |tx| adopt(tx, edit, existing))?;
        }
        Reply::Refused { status: 404, .. } => return Ok(false),
        Reply::Refused { message, .. } => {
            crate::logln!("project not added: {message}");
            write(conn, |tx| {
                let id = &edit.project.id;
                tx.execute("DELETE FROM project_edits WHERE project_id = ?1", [id])?;
                tx.execute("DELETE FROM project_changes WHERE project_id = ?1", [id])?;
                Ok(())
            })?;
        }
    }
    Ok(true)
}

/// Continue under the account's id for a project that was made here.
fn adopt(tx: &Connection, edit: &Edit, project: Project) -> rusqlite::Result<()> {
    let (local, id) = (&edit.project.id, &project.id);
    tx.execute("DELETE FROM project_edits WHERE seq = ?1", [edit.seq])?;
    for table in ["project_changes", "project_edits"] {
        tx.execute(
            &format!("UPDATE {table} SET project_id = ?2 WHERE project_id = ?1"),
            [local, id],
        )?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO project_alias (local_id, id) VALUES (?1, ?2)",
        [local, id],
    )?;
    let mut snapshot = load(tx)?;
    if let Some(scope) = snapshot.scope_mut(&edit.scope) {
        if scope.active_project_id.as_ref() == Some(local) {
            scope.active_project_id = Some(id.clone());
        }
        // It may have been finished here in the meantime.
        if scope.has(local) {
            scope.projects.retain(|p| p.id != *local);
            scope.add(project);
        }
    }
    save(tx, &snapshot)
}

fn push_archived(
    api: &Api,
    conn: &Connection,
    kind: &str,
    archived: bool,
) -> Result<usize, AnyError> {
    let mut sent = 0;
    for edit in edits(conn)?.iter().filter(|e| e.kind == kind) {
        let url = format!("{}/{}", api.base, edit.project.id);
        let body = serde_json::json!({ "archived": archived });
        let request = api.client.patch(url).json(&body);
        if let Reply::Refused { message, .. } = api.send::<serde_json::Value>(request)? {
            crate::logln!("project {kind} refused: {message}");
        }
        conn.execute("DELETE FROM project_edits WHERE seq = ?1", [edit.seq])?;
        sent += 1;
    }
    Ok(sent)
}

fn push_switches(api: &Api, conn: &Connection) -> Result<usize, AnyError> {
    #[derive(Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Change {
        id: String,
        scope: String,
        project_id: Option<String>,
        at_ms: i64,
        after_id: Option<String>,
    }
    #[derive(Deserialize)]
    struct Accepted {
        accepted: Vec<String>,
    }
    let pending: Vec<Change> = conn
        .prepare(&format!(
            "SELECT id, scope, project_id, at_ms, {AFTER_ID} FROM project_changes c
              WHERE synced = 0 ORDER BY at_ms, rowid"
        ))?
        .query_map([], |r| {
            Ok(Change {
                id: r.get(0)?,
                scope: r.get(1)?,
                project_id: r.get(2)?,
                at_ms: r.get(3)?,
                after_id: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut sent = 0;
    let mut batches: Vec<&[Change]> = pending.chunks(SWITCHES_PER_REQUEST).rev().collect();
    while let Some(batch) = batches.pop() {
        let body = serde_json::json!({ "changes": batch, "sentAtMs": sent_at_ms() });
        match api.post::<Accepted>("/switch", &body)? {
            Reply::Done(Accepted { accepted }) => {
                if batch.iter().any(|change| !accepted.contains(&change.id)) {
                    return Err("worker did not accept every project switch".into());
                }
                for change in batch {
                    conn.execute(
                        "UPDATE project_changes SET synced = 1 WHERE id = ?1",
                        [&change.id],
                    )?;
                }
                sent += batch.len();
            }
            Reply::Refused { status: 404, .. } => break,
            // One bad switch refuses the batch, for example to a project that was
            // finished elsewhere. Drop that one and send the rest.
            Reply::Refused { message, .. } => match batch {
                [change] => {
                    crate::logln!("project switch refused: {message}");
                    conn.execute("DELETE FROM project_changes WHERE id = ?1", [&change.id])?;
                    sent += 1;
                }
                _ => {
                    let (first, second) = batch.split_at(batch.len() / 2);
                    batches.extend([second, first]);
                }
            },
        }
    }
    Ok(sent)
}

// ---------------------------------------------------------------------------
// Command line
// ---------------------------------------------------------------------------

/// `clocked project <name>` and `clocked project --clear`, for key bindings and
/// scripts. A running app shows the switch within seconds.
pub fn command(args: &[String]) -> Result<String, String> {
    const USAGE: &str = "usage: clocked project <name>\n       clocked project --clear";
    let clear = args == ["--clear"];
    if args.is_empty() || (!clear && args[0].starts_with("--")) {
        return Err(USAGE.into());
    }
    let conn = crate::db::open().map_err(|e| e.to_string())?;
    let mut done = run_command(&conn, (!clear).then(|| args.join(" ")).as_deref())?;
    let config = Config::load();
    if config.is_configured() {
        let timeout = std::time::Duration::from_secs(10);
        if let Err(e) = crate::sync::projects_blocking(&config, timeout) {
            crate::logln!("project sync pending: {e}");
            done.push_str(" (will sync later)");
        }
    }
    Ok(done)
}

fn run_command(conn: &Connection, name: Option<&str>) -> Result<String, String> {
    let now = Utc::now();
    let Some(name) = name else {
        switch(conn, None, now).map_err(|e| e.to_string())?;
        return Ok("No project".into());
    };
    let choice = choose(conn, name, now).map_err(|e| e.to_string())?;
    let active = view(conn).map_err(|e| e.to_string())?.active;
    match choice {
        Choice::Switched(_) | Choice::AlreadyActive => Ok(format!(
            "Working on {}",
            active.map_or_else(|| name.to_string(), |p| p.name)
        )),
        Choice::NotAllowed => Err(format!(
            "No project called \"{name}\", and only managers can add one here"
        )),
        Choice::InvalidName => Err(format!("A project name has 1 to {MAX_NAME} characters")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};
    use serde_json::{json, Value};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        conn
    }

    /// Minutes after a fixed moment.
    fn at(minutes: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 2, 9, 0, 0).unwrap() + Duration::minutes(minutes)
    }

    fn ms(minutes: i64) -> i64 {
        at(minutes).timestamp_millis()
    }

    fn choose_new(conn: &Connection, name: &str, minutes: i64) -> Switched {
        match choose(conn, name, at(minutes)).unwrap() {
            Choice::Switched(switched) => switched,
            other => panic!("{other:?}"),
        }
    }

    fn names(projects: &[Project]) -> Vec<&str> {
        projects.iter().map(|p| p.name.as_str()).collect()
    }

    fn active(conn: &Connection) -> Option<String> {
        view(conn).unwrap().active.map(|p| p.name)
    }

    fn id_of(conn: &Connection, name: &str) -> String {
        let view = view(conn).unwrap();
        let mut all = view.projects.iter().chain(&view.hidden);
        all.find(|p| p.name == name).unwrap().id.clone()
    }

    /// The name active at each of `minutes`, read the way the Worker does.
    fn timeline(conn: &Connection, minutes: &[i64]) -> Vec<Option<String>> {
        let name = |id: String| {
            let view = view(conn).unwrap();
            let mut all = view.projects.into_iter().chain(view.hidden);
            all.find(|p| p.id == id).map_or(id, |p| p.name)
        };
        minutes
            .iter()
            .map(|m| {
                conn.query_row(
                    "SELECT project_id FROM project_changes WHERE at_ms <= ?1
                      ORDER BY at_ms DESC, rowid DESC LIMIT 1",
                    [ms(*m)],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()
                .unwrap()
                .flatten()
                .map(name)
            })
            .collect()
    }

    fn some(name: &str) -> Option<String> {
        Some(name.to_string())
    }

    fn pending(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM project_changes WHERE synced = 0",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    fn project(id: &str, name: &str) -> Value {
        json!({ "id": id, "name": name, "color": "#123456", "archivedAt": null })
    }

    /// The exact shape `handleProjects` in worker/src/projects.ts returns.
    fn listing(personal: Value, active: Option<&str>) -> Value {
        json!({
            "enabled": true, "activeScope": "", "activeProjectId": active,
            "scopes": [
                { "scope": "", "name": "Personal", "canArchive": true, "canCreate": true,
                  "activeProjectId": active, "projects": personal },
                { "scope": "org1", "name": "Acme", "canArchive": false, "canCreate": false,
                  "activeProjectId": "t1", "projects": [project("t1", "Shared")] },
            ],
        })
    }

    fn cache(conn: &Connection, listing: Value) {
        let snapshot = serde_json::from_value(listing).unwrap();
        write(conn, |tx| merge(tx, snapshot, at(0))).unwrap();
    }

    #[test]
    fn teams_are_only_offered_when_there_is_a_choice() {
        let conn = mem();
        assert!(teams(&conn).unwrap().1.is_empty());
        cache_team(&conn, false);
        let expected = [("", "Personal"), ("org1", "Acme")];
        assert_eq!(
            teams(&conn).unwrap(),
            (
                "org1".to_string(),
                expected.map(|(id, name)| (id.into(), name.into())).to_vec()
            )
        );
    }

    fn cache_team(conn: &Connection, can_create: bool) {
        let mut listing = listing(json!([]), None);
        listing["activeScope"] = "org1".into();
        listing["scopes"][1]["canCreate"] = can_create.into();
        listing["scopes"][1]["projects"] = json!([project("t1", "Shared"), project("t2", "Two")]);
        cache(conn, listing);
    }

    #[test]
    fn parses_the_worker_contract() {
        let raw = r##"{"enabled":true,"activeScope":"org1","activeProjectId":"t1","scopes":[
            {"scope":"","name":"Personal","canArchive":true,"canCreate":true,
             "activeProjectId":null,"projects":[]},
            {"scope":"org1","name":"Acme","canArchive":false,"canCreate":true,
             "activeProjectId":"t1","projects":[
                {"id":"t1","name":"Shared","color":"#F2a950","archivedAt":null},
                {"id":"t0","name":"Old","color":"#000000","archivedAt":1700000000000}]}]}"##;
        let conn = mem();
        write(&conn, |tx| {
            merge(tx, serde_json::from_str(raw).unwrap(), at(0))
        })
        .unwrap();
        let view = view(&conn).unwrap();
        assert!(view.enabled && view.several_scopes && view.can_create && !view.can_archive);
        assert_eq!(view.scope_name, "Acme");
        assert_eq!(view.active.unwrap().id, "t1");
        assert_eq!(names(&view.projects), ["Shared"]);
    }

    #[test]
    fn works_without_an_account() {
        let conn = mem();
        let empty = view(&conn).unwrap();
        assert!(!empty.in_use() && empty.can_create && empty.can_archive);

        choose_new(&conn, " website ", 0);
        choose_new(&conn, "Admin", 10);
        let now = view(&conn).unwrap();
        assert!(now.enabled && now.in_use());
        assert_eq!(names(&now.projects), ["Admin", "website"]);
        assert_ne!(now.projects[0].color, now.projects[1].color);
        assert_eq!(active(&conn), some("Admin"));

        // The same name in another case is the same project.
        assert!(matches!(
            choose(&conn, "WEBSITE", at(20)).unwrap(),
            Choice::Switched(_)
        ));
        assert_eq!(
            choose(&conn, "website", at(21)).unwrap(),
            Choice::AlreadyActive
        );
        switch(&conn, None, at(30)).unwrap().unwrap();
        assert_eq!(active(&conn), None);
        assert!(switch(&conn, Some("missing"), at(31)).unwrap().is_none());
        assert_eq!(
            timeline(&conn, &[-1, 5, 15, 25, 35]),
            [None, some("website"), some("Admin"), some("website"), None]
        );
        // No network without a token.
        let client = Client::new();
        assert_eq!(sync(&client, &conn, &Config::default(), true).unwrap(), 0);
        assert_eq!(pending(&conn), 5);
    }

    #[test]
    fn anything_not_sent_yet_is_noticed() {
        let conn = mem();
        assert!(!has_unsent(&conn).unwrap());
        set_enabled(&conn, true).unwrap();
        assert!(has_unsent(&conn).unwrap());
        conn.execute("DELETE FROM meta WHERE key = ?1", [ENABLED_KEY])
            .unwrap();
        put(&conn, "", None, ms(0)).unwrap();
        assert!(has_unsent(&conn).unwrap());
        conn.execute("UPDATE project_changes SET synced = 1", [])
            .unwrap();
        assert!(!has_unsent(&conn).unwrap());
        let project = serde_json::from_value(project("a", "A")).unwrap();
        add_edit(&conn, "archive", "", &project).unwrap();
        assert!(has_unsent(&conn).unwrap());
    }

    #[test]
    fn names_are_checked_like_the_worker_does() {
        let conn = mem();
        for name in ["", "  ", "a\nb", &"x".repeat(129)] {
            assert_eq!(choose(&conn, name, at(0)).unwrap(), Choice::InvalidName);
        }
        choose_new(&conn, &"x".repeat(128), 0);
    }

    #[test]
    fn todays_time_is_split_at_the_switches() {
        let conn = mem();
        // Noon, so that the hours before it are the same local day.
        let noon = crate::db::local_day_start(Utc::now()) + Duration::hours(12);
        let when = |minutes: i64| noon + Duration::minutes(minutes);
        assert_eq!(today(&conn, noon).unwrap(), Today::default());

        crate::db::insert_closed(&conn, "test", when(-180), when(-120)).unwrap();
        crate::db::insert_closed(&conn, "test", when(-60), when(0)).unwrap();
        choose(&conn, "Site", when(-150)).unwrap();
        choose(&conn, "Admin", when(-90)).unwrap();
        switch(&conn, None, when(-15)).unwrap();

        let split = today(&conn, noon).unwrap();
        let on = |name| split.by_project.get(&id_of(&conn, name)).copied();
        assert_eq!(split.total, 120);
        assert_eq!((on("Site"), on("Admin")), (Some(30), Some(45)));

        put(&conn, "", Some("old"), when(-48 * 60).timestamp_millis()).unwrap();
        put(&conn, "", None, when(-24 * 60).timestamp_millis()).unwrap();
        assert_eq!(today(&conn, noon).unwrap(), split);

        let midnight = crate::db::local_day_start(noon);
        let start = midnight.timestamp_millis();
        let end = midnight + Duration::hours(1);
        for carry_over in [false, true] {
            let conn = mem();
            crate::db::insert_closed(&conn, "test", midnight - Duration::hours(1), end).unwrap();
            if carry_over {
                for i in 1..=100 {
                    put(&conn, "", Some("old"), start - i * 60_000).unwrap();
                }
                put(&conn, "", Some("first"), start - 1).unwrap();
                put(&conn, "", Some("last"), start - 1).unwrap();
                put(&conn, "other", Some("other"), start).unwrap();
            } else {
                put(&conn, "", Some("last"), start + 15 * 60_000).unwrap();
            }

            // Check each whole minute against the full history in switch order.
            let history = conn
                .prepare(
                    "SELECT at_ms, project_id FROM project_changes
                      WHERE scope = ?1 ORDER BY at_ms, rowid",
                )
                .unwrap()
                .query_map([""], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            let mut expected = Today {
                total: 60,
                ..Today::default()
            };
            for minute in 0..60 {
                let at = start + minute * 60_000;
                if let Some((_, id)) = history.iter().rev().find(|(time, _)| *time <= at) {
                    *expected.by_project.entry(id.clone()).or_default() += 1;
                }
            }
            let split = today(&conn, end).unwrap();
            assert_eq!(split, expected);
            assert_eq!(split.by_project["last"], if carry_over { 60 } else { 45 });
        }
    }

    #[test]
    fn a_project_chosen_yesterday_carries_across_midnight() {
        let conn = mem();
        let midnight = crate::db::local_day_start(Utc::now());
        let at = |hours| midnight + Duration::hours(hours);
        choose(&conn, "Site", at(-2)).unwrap();
        crate::db::insert_closed(&conn, "test", at(-1), at(1)).unwrap();
        let split = today(&conn, at(12)).unwrap();
        assert_eq!(split.total, 60);
        assert_eq!(split.by_project[&id_of(&conn, "Site")], 60);
    }

    #[test]
    fn a_switch_can_move_back_over_others_and_be_undone() {
        let conn = mem();
        choose_new(&conn, "A", 0);
        choose_new(&conn, "C", 100);
        let to_b = choose_new(&conn, "B", 115);
        let probe = [50, 90, 105, 116];
        let original = [some("A"), some("A"), some("C"), some("B")];
        assert_eq!(timeline(&conn, &probe), original);

        // 30 minutes back covers the short stretch on C as well.
        set_since(&conn, &to_b, Some(30)).unwrap();
        assert_eq!(
            timeline(&conn, &probe),
            [some("A"), some("B"), some("B"), some("B")]
        );
        // A shorter correction gives the rest back.
        set_since(&conn, &to_b, Some(15)).unwrap();
        assert_eq!(
            timeline(&conn, &[84, 86, 99, 101]),
            [some("A"), some("A"), some("A"), some("B")]
        );
        set_since(&conn, &to_b, Some(0)).unwrap();
        assert_eq!(timeline(&conn, &probe), original);
        assert_eq!(active(&conn), some("B"));

        set_since(&conn, &to_b, Some(60)).unwrap();
        set_since(&conn, &to_b, None).unwrap();
        assert_eq!(
            timeline(&conn, &probe),
            [some("A"), some("A"), some("C"), some("C")]
        );
        assert_eq!(active(&conn), some("C"));
    }

    #[test]
    fn corrections_never_change_what_was_already_sent() {
        let conn = mem();
        choose_new(&conn, "A", 0);
        let to_b = choose_new(&conn, "B", 100);
        conn.execute("UPDATE project_changes SET synced = 1", [])
            .unwrap();
        let rows = |filter: &str| -> Vec<(String, i64, Option<String>)> {
            conn.prepare(&format!(
                "SELECT id, at_ms, project_id FROM project_changes WHERE {filter} ORDER BY id"
            ))
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        let sent = rows("synced = 1");
        set_since(&conn, &to_b, Some(30)).unwrap();
        set_since(&conn, &to_b, None).unwrap();
        assert_eq!(rows("synced = 1"), sent);
        assert_eq!(timeline(&conn, &[80, 101]), [some("A"), some("A")]);
    }

    #[test]
    fn undoing_a_first_switch_keeps_what_the_account_had() {
        let conn = mem();
        cache(
            &conn,
            listing(json!([project("a", "A"), project("b", "B")]), Some("a")),
        );
        let to_b = switch(&conn, Some("b"), at(5)).unwrap().unwrap();
        set_since(&conn, &to_b, Some(30)).unwrap();
        assert_eq!(timeline(&conn, &[-20, 1]), [some("B"), some("B")]);
        set_since(&conn, &to_b, None).unwrap();
        assert_eq!(
            timeline(&conn, &[-20, 1, 6]),
            [some("A"), some("A"), some("A")]
        );
    }

    #[test]
    fn a_clock_set_back_cannot_bury_a_switch() {
        let conn = mem();
        choose_new(&conn, "A", 60);
        choose_new(&conn, "B", 0);
        assert_eq!(active(&conn), some("B"));
        assert_eq!(latest(&conn, "").unwrap().unwrap().0, ms(60) + 1);
    }

    #[test]
    fn finishing_clears_the_active_project_and_can_be_undone() {
        let conn = mem();
        choose_new(&conn, "A", 0);
        choose_new(&conn, "B", 10);
        let removed = remove(&conn, &id_of(&conn, "B"), at(20)).unwrap().unwrap();
        assert!(!removed.hidden);
        assert_eq!(active(&conn), None);
        assert_eq!(names(&view(&conn).unwrap().projects), ["A"]);
        undo_remove(&conn, &removed).unwrap();
        assert_eq!(active(&conn), some("B"));
        assert_eq!(names(&view(&conn).unwrap().projects), ["A", "B"]);
        assert_eq!(timeline(&conn, &[21]), [some("B")]);

        // Typing the name of a finished project reopens it.
        let id = id_of(&conn, "A");
        remove(&conn, &id, at(30)).unwrap().unwrap();
        assert_eq!(active(&conn), some("B"));
        choose_new(&conn, "a", 40);
        assert_eq!(id_of(&conn, "A"), id);
    }

    #[test]
    fn a_member_hides_a_team_project_on_this_computer_only() {
        let conn = mem();
        cache_team(&conn, false);
        assert_eq!(active(&conn), some("Shared"));
        let removed = remove(&conn, "t1", at(5)).unwrap().unwrap();
        assert!(removed.hidden);
        assert_eq!(edits(&conn).unwrap().len(), 0);
        let now = view(&conn).unwrap();
        assert_eq!(
            (names(&now.projects), names(&now.hidden)),
            (vec!["Two"], vec!["Shared"])
        );
        assert_eq!(now.active, None);
        undo_remove(&conn, &removed).unwrap();
        assert_eq!(active(&conn), some("Shared"));

        remove(&conn, "t1", at(6)).unwrap().unwrap();
        assert_eq!(choose(&conn, "Nope", at(7)).unwrap(), Choice::NotAllowed);
        // Picking a hidden project by name shows it again.
        choose_new(&conn, "shared", 8);
        assert_eq!(names(&view(&conn).unwrap().hidden), [""; 0]);
    }

    #[test]
    fn a_new_list_keeps_what_is_still_pending() {
        let conn = mem();
        let list = listing(json!([project("a", "A"), project("b", "B")]), Some("a"));
        cache(&conn, list.clone());
        choose_new(&conn, "Mine", 5);
        remove(&conn, "b", at(6)).unwrap().unwrap();
        cache(&conn, list.clone());
        assert_eq!(names(&view(&conn).unwrap().projects), ["A", "Mine"]);
        assert_eq!(active(&conn), some("Mine"));

        set_enabled(&conn, false).unwrap();
        cache(&conn, list.clone());
        assert!(!view(&conn).unwrap().enabled);

        // Once all is sent, the account's word is final, and a switch made on
        // another device counts as history here.
        conn.execute_batch(
            "UPDATE project_changes SET synced = 1; DELETE FROM project_edits;
             DELETE FROM meta WHERE key = 'projects_enabled_pending';",
        )
        .unwrap();
        cache(&conn, list);
        assert!(view(&conn).unwrap().enabled);
        assert_eq!(names(&view(&conn).unwrap().projects), ["A", "B"]);
        assert_eq!(active(&conn), some("A"));
        assert_eq!(latest(&conn, "").unwrap().unwrap().1.as_deref(), Some("a"));
        assert_eq!(pending(&conn), 0);
    }

    #[test]
    fn peeks_once_on_the_first_clock_in_of_a_later_day() {
        let conn = mem();
        let local = |day, hour| Local.with_ymd_and_hms(2026, 3, day, hour, 0, 0).unwrap();
        let utc = |at: DateTime<Local>| at.with_timezone(&Utc);
        let peek = |at| morning_peek(&conn, at).unwrap().map(|p| p.name);
        let clock = |from, to| {
            crate::db::clock_in(&conn, "t", utc(from)).unwrap();
            crate::db::clock_out(&conn, "t", utc(to)).unwrap();
        };
        crate::db::clock_in(&conn, "t", utc(local(2, 9))).unwrap();
        assert_eq!(peek(local(2, 9)), None, "nothing active");
        choose(&conn, "A", utc(local(2, 10))).unwrap();
        assert_eq!(peek(local(2, 11)), None, "picked today");
        assert_eq!(peek(local(3, 0)), None, "still yesterday's session");
        crate::db::clock_out(&conn, "t", utc(local(3, 1))).unwrap();
        assert_eq!(peek(local(3, 8)), None, "not clocked in");
        crate::db::clock_in(&conn, "t", utc(local(3, 9))).unwrap();
        assert_eq!(peek(local(3, 9)), some("A"));
        assert_eq!(peek(local(3, 10)), None, "once a day");
        crate::db::clock_out(&conn, "t", utc(local(3, 11))).unwrap();

        switch(&conn, None, utc(local(3, 12))).unwrap();
        clock(local(4, 9), local(4, 10));
        crate::db::clock_in(&conn, "t", utc(local(4, 11))).unwrap();
        assert_eq!(peek(local(4, 11)), None, "no project to ask about");
    }

    #[test]
    fn the_command_line_switches_and_clears() {
        let conn = mem();
        assert_eq!(run_command(&conn, Some("Site")).unwrap(), "Working on Site");
        assert_eq!(run_command(&conn, Some("site")).unwrap(), "Working on Site");
        assert_eq!(pending(&conn), 2);
        assert_eq!(run_command(&conn, None).unwrap(), "No project");
        assert_eq!(run_command(&conn, None).unwrap(), "No project");
        assert_eq!(pending(&conn), 4);
        assert_eq!(active(&conn), None);
        assert!(run_command(&conn, Some(" ")).is_err());
        for args in [
            &[][..],
            &["--help".to_string()],
            &["--clear".into(), "x".into()],
        ] {
            assert!(command(args).unwrap_err().starts_with("usage"));
        }
    }

    // ---- Sync ----

    type Handler = Box<dyn FnMut(&str, Value) -> (u16, Value) + Send>;

    /// Answer `count` requests on a local port, then return what was asked.
    fn worker(
        count: usize,
        mut handler: Handler,
    ) -> (Config, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let config = Config {
            worker_url: format!("http://{}", listener.local_addr().unwrap()),
            bearer_token: "clk_test".into(),
            ..Config::default()
        };
        let thread = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for _ in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let (mut head, mut byte) = (Vec::new(), [0u8; 1]);
                while !head.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    head.push(byte[0]);
                }
                let head = String::from_utf8(head).unwrap().to_lowercase();
                assert!(head.contains("authorization: bearer clk_test"));
                let length = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .map_or(0, |n| n.parse().unwrap());
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                let body = if body.is_empty() {
                    Value::Null
                } else {
                    assert!(head.contains("content-type: application/json"));
                    serde_json::from_slice(&body).unwrap()
                };
                let line = head.lines().next().unwrap().trim_end_matches(" http/1.1");
                let (status, reply) = handler(line, body);
                asked.push(line.to_string());
                let reply = reply.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
            asked
        });
        (config, thread)
    }

    #[test]
    fn a_stale_repeat_beats_an_older_switch_delivered_late() {
        let conn = mem();
        let list = listing(json!([project("a", "A"), project("b", "B")]), Some("a"));
        cache(&conn, list.clone());
        assert!(switch(&conn, Some("a"), at(5)).unwrap().is_none());
        assert_eq!(choose(&conn, "A", at(15)).unwrap(), Choice::AlreadyActive);
        let (cfg, server) = worker(
            2,
            Box::new(move |line, body| {
                if line == "get /desktop/projects" {
                    return (200, list.clone());
                }
                assert_eq!(line, "post /desktop/projects/switch");
                let changes = body["changes"].as_array().unwrap();
                assert_eq!(changes.len(), 2);
                assert_ne!(changes[0]["id"], changes[1]["id"]);
                assert_eq!(changes[0]["atMs"], ms(5));
                assert_eq!(changes[1]["atMs"], ms(15));
                let late = json!({"atMs":ms(10), "projectId":"b"});
                let latest = changes
                    .iter()
                    .chain([&late])
                    .max_by_key(|row| row["atMs"].as_i64())
                    .unwrap();
                assert_eq!(latest["projectId"], "a");
                (200, json!({"accepted":[changes[0]["id"],changes[1]["id"]]}))
            }),
        );
        assert_eq!(sync(&Client::new(), &conn, &cfg, false).unwrap(), 2);
        server.join().unwrap();
        assert_eq!(active(&conn), some("A"));
        assert_eq!(pending(&conn), 0);
    }

    #[test]
    fn every_upload_says_when_it_was_sent_and_what_each_switch_followed() {
        let conn = mem();
        let list = listing(json!([project("a", "A"), project("b", "B")]), None);
        cache(&conn, list.clone());
        switch(&conn, Some("a"), at(0)).unwrap();
        let first: String = conn
            .query_row("SELECT id FROM project_changes WHERE synced = 0", [], |r| {
                r.get(0)
            })
            .unwrap();
        let b = switch(&conn, Some("b"), at(20)).unwrap().unwrap();
        // Filed between the two, although it was recorded last.
        set_since(&conn, &b, Some(10)).unwrap();
        let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = bodies.clone();
        let started = Utc::now().timestamp_millis();
        let (cfg, server) = worker(
            2,
            Box::new(move |_, body| {
                let mut seen = seen.lock().unwrap();
                seen.push(body);
                // The first try fails after it was read.
                (if seen.len() == 1 { 500 } else { 404 }, json!({}))
            }),
        );
        for _ in 0..2 {
            let api = Api {
                client: &Client::new(),
                cfg: &cfg,
                base: format!("{}/desktop/projects", cfg.worker_url),
            };
            let _ = push_switches(&api, &conn);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        server.join().unwrap();
        let bodies = bodies.lock().unwrap();
        let sent = |i: usize| bodies[i]["sentAtMs"].as_i64().unwrap();
        assert!(started <= sent(0) && sent(0) < sent(1));
        assert_eq!(bodies[0]["changes"], bodies[1]["changes"]);
        let changes = bodies[0]["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0]["id"], first.as_str());
        assert_eq!(changes[0]["afterId"], Value::Null);
        for pair in changes.windows(2) {
            assert!(pair[0]["atMs"].as_i64() < pair[1]["atMs"].as_i64());
            assert_eq!(pair[1]["afterId"], pair[0]["id"]);
        }
    }

    #[test]
    fn an_undo_keeps_the_unconfirmed_switch_and_follows_it() {
        let conn = mem();
        choose_new(&conn, "A", 0);
        let b = choose_new(&conn, "B", 30);
        let queued = || -> Vec<(String, Option<String>, i64)> {
            conn.prepare(&format!(
                "SELECT id, {AFTER_ID}, at_ms FROM project_changes c
                  WHERE synced = 0 ORDER BY at_ms, rowid"
            ))
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        let before = queued();
        set_since(&conn, &b, None).unwrap();
        let after = queued();
        assert_eq!(after[..2], before[..]);
        assert_eq!(after.len(), 3);
        assert_eq!(after[2].1.as_deref(), Some(before[1].0.as_str()));
        assert_eq!(after[2].2, before[1].2);
        assert_eq!(timeline(&conn, &[25, 35]), [some("A"), some("A")]);
    }

    #[test]
    fn corrections_on_either_side_of_a_repeat_restore_their_own_history() {
        let conn = mem();
        choose_new(&conn, "A", 0);
        let b = choose_new(&conn, "B", 30);
        assert_eq!(choose(&conn, "B", at(40)).unwrap(), Choice::AlreadyActive);
        set_since(&conn, &b, Some(10)).unwrap();
        assert_eq!(
            timeline(&conn, &[25, 35, 45]),
            [some("B"), some("B"), some("B")]
        );
        set_since(&conn, &b, None).unwrap();
        assert_eq!(
            timeline(&conn, &[25, 35, 45]),
            [some("A"), some("A"), some("B")]
        );
        let c = choose_new(&conn, "C", 50);
        set_since(&conn, &c, Some(20)).unwrap();
        assert_eq!(
            timeline(&conn, &[35, 45, 55]),
            [some("C"), some("C"), some("C")]
        );
        set_since(&conn, &c, None).unwrap();
        assert_eq!(
            timeline(&conn, &[35, 45, 55]),
            [some("A"), some("B"), some("B")]
        );
    }

    #[test]
    fn a_hint_or_pick_during_a_slow_fetch_queues_one_more_fetch() {
        use std::sync::mpsc;
        use std::time::Duration as Wait;
        for local in [false, true] {
            let path = std::env::temp_dir().join(format!("clocked-{}.db", uuid::Uuid::new_v4()));
            let conn = Connection::open(&path).unwrap();
            crate::db::init_schema(&conn).unwrap();
            let list = |id| listing(json!([project("a", "A"), project("b", "B")]), Some(id));
            cache(&conn, list("a"));
            let (begun, started) = mpsc::channel();
            let (resume, paused) = mpsc::channel();
            let mut first = true;
            let (cfg, server) = worker(
                if local { 3 } else { 2 },
                Box::new(move |line, body| {
                    if std::mem::take(&mut first) {
                        begun.send(()).unwrap();
                        paused.recv_timeout(Wait::from_secs(5)).unwrap();
                        return (200, list("a"));
                    }
                    if line == "post /desktop/projects/switch" {
                        assert_eq!(body["changes"][0]["projectId"], "b");
                        return (200, json!({"accepted":[body["changes"][0]["id"]]}));
                    }
                    (200, list("b"))
                }),
            );
            let mut queue = crate::sync::Queue::default();
            assert!(queue.begin());
            let config = cfg.clone();
            let other = Connection::open(&path).unwrap();
            let slow =
                std::thread::spawn(move || sync(&Client::new(), &other, &config, true).unwrap());
            started.recv_timeout(Wait::from_secs(5)).unwrap();
            if local {
                switch(&conn, Some("b"), at(10)).unwrap();
            } else {
                request_refresh();
            }
            assert!(!queue.begin());
            assert!(!queue.begin());
            resume.send(()).unwrap();
            slow.join().unwrap();
            assert!(queue.finish());
            assert!(queue.begin());
            sync(&Client::new(), &conn, &cfg, take_refresh()).unwrap();
            assert!(!queue.finish());
            assert_eq!(active(&conn), some("B"));
            assert_eq!(pending(&conn), 0);
            drop(conn);
            std::fs::remove_file(path).unwrap();
            let calls = server.join().unwrap();
            assert_eq!(
                calls
                    .iter()
                    .filter(|line| *line == "get /desktop/projects")
                    .count(),
                2
            );
        }
    }

    #[test]
    fn work_done_offline_is_sent_in_an_order_the_worker_accepts() {
        let conn = mem();
        choose_new(&conn, "Site", 0);
        choose_new(&conn, "Old", 10);
        remove(&conn, &id_of(&conn, "Old"), at(20)).unwrap();
        let stale_id = id_of(&conn, "Site");
        switch(&conn, Some(&stale_id), at(30)).unwrap().unwrap();

        let (cfg, server) = worker(
            6,
            Box::new(|line, body| match line {
                "post /desktop/projects" => {
                    let name = body["name"].as_str().unwrap();
                    assert_eq!(body["scope"], "");
                    assert_eq!(body["activate"], true);
                    assert!(body["changeId"].is_string() && body["color"].is_string());
                    assert_eq!(body["atMs"], ms(if name == "Site" { 0 } else { 10 }));
                    assert!(body["sentAtMs"].as_i64() > Some(ms(30)));
                    assert_eq!(body["afterId"].is_null(), name == "Site");
                    let id = format!("srv-{}", name.to_lowercase());
                    (
                        200,
                        json!({ "project": project(&id, name), "reopened": false, "activeProjectId": id }),
                    )
                }
                "post /desktop/projects/switch" => {
                    let changes = body["changes"].as_array().unwrap();
                    let sent: Vec<_> = changes
                        .iter()
                        .map(|c| {
                            (
                                c["scope"].clone(),
                                c.get("projectId").cloned(),
                                c["atMs"].clone(),
                            )
                        })
                        .collect();
                    assert_eq!(
                        sent,
                        [
                            (json!(""), Some(Value::Null), json!(ms(20))),
                            (json!(""), Some(json!("srv-site")), json!(ms(30))),
                        ]
                    );
                    let ids: Vec<_> = changes.iter().map(|c| c["id"].clone()).collect();
                    (
                        200,
                        json!({ "ok": true, "accepted": ids, "activeProjectId": "srv-site" }),
                    )
                }
                "patch /desktop/projects/srv-old" => {
                    assert_eq!(body, json!({ "archived": true }));
                    (
                        200,
                        json!({ "project": project("srv-old", "Old"), "reopened": false, "activeProjectId": "srv-site" }),
                    )
                }
                "get /desktop/projects" => (
                    200,
                    listing(json!([project("srv-site", "Site")]), Some("srv-site")),
                ),
                "post /desktop/projects/enabled" => {
                    assert_eq!(body, json!({ "enabled": false }));
                    (200, json!({ "ok": true, "enabled": false }))
                }
                other => panic!("{other}"),
            }),
        );
        set_enabled(&conn, false).unwrap();
        let client = Client::new();
        assert_eq!(sync(&client, &conn, &cfg, false).unwrap(), 6);
        assert_eq!(
            server.join().unwrap(),
            [
                "post /desktop/projects",
                "post /desktop/projects",
                "post /desktop/projects/enabled",
                "post /desktop/projects/switch",
                "patch /desktop/projects/srv-old",
                "get /desktop/projects",
            ]
        );
        assert_eq!(pending(&conn), 0);
        assert_eq!(edits(&conn).unwrap().len(), 0);
        assert_eq!(active(&conn), some("Site"));
        // A button drawn before the sync still means the same project.
        switch(&conn, None, at(40)).unwrap().unwrap();
        assert!(switch(&conn, Some(&stale_id), at(41)).unwrap().is_some());
        assert_eq!(id_of(&conn, "Site"), "srv-site");
    }

    #[test]
    fn a_create_whose_reply_was_lost_adopts_the_existing_project() {
        let conn = mem();
        choose_new(&conn, "Site", 0);
        let (cfg, server) = worker(
            4,
            Box::new(|line, body| match line {
                "post /desktop/projects" => {
                    (409, json!({ "error": "Project name already exists" }))
                }
                "post /desktop/projects/switch" => {
                    let change = &body["changes"][0];
                    assert_eq!(change["projectId"], "srv");
                    (
                        200,
                        json!({ "ok": true, "accepted": [change["id"]], "activeProjectId": "srv" }),
                    )
                }
                _ => (200, listing(json!([project("srv", "site")]), Some("srv"))),
            }),
        );
        sync(&Client::new(), &conn, &cfg, false).unwrap();
        server.join().unwrap();
        assert_eq!(pending(&conn), 0);
        assert_eq!(id_of(&conn, "site"), "srv");
        assert_eq!(names(&view(&conn).unwrap().projects), ["site"]);
    }

    #[test]
    fn one_refused_switch_does_not_hold_up_the_rest() {
        let conn = mem();
        cache(
            &conn,
            listing(json!([project("a", "A"), project("gone", "Gone")]), None),
        );
        switch(&conn, Some("a"), at(1)).unwrap();
        switch(&conn, Some("gone"), at(2)).unwrap();
        switch(&conn, None, at(3)).unwrap();
        // The batch of three, then 1, then 2 split into 1 and 1, then the list.
        let (cfg, server) = worker(
            6,
            Box::new(|line, body| {
                if line == "get /desktop/projects" {
                    return (200, listing(json!([project("a", "A")]), None));
                }
                let changes = body["changes"].as_array().unwrap();
                if changes.iter().any(|c| c["projectId"] == "gone") {
                    return (400, json!({ "error": "Invalid switch" }));
                }
                let ids: Vec<_> = changes.iter().map(|c| c["id"].clone()).collect();
                (
                    200,
                    json!({ "ok": true, "accepted": ids, "activeProjectId": null }),
                )
            }),
        );
        sync(&Client::new(), &conn, &cfg, false).unwrap();
        server.join().unwrap();
        assert_eq!(pending(&conn), 0);
        assert_eq!(timeline(&conn, &[1, 2, 3]), [some("A"), some("A"), None]);
        assert_eq!(names(&view(&conn).unwrap().projects), ["A"]);
    }

    #[test]
    fn failures_and_older_workers_leave_everything_pending() {
        for (status, reply, fails) in [
            (500, json!({ "error": "down" }), true),
            (401, json!({ "error": "unauthorized" }), true),
            (404, json!("not found"), false),
        ] {
            let conn = mem();
            choose_new(&conn, "Site", 0);
            let (cfg, server) = worker(2, Box::new(move |_, _| (status, reply.clone())));
            assert_eq!(sync(&Client::new(), &conn, &cfg, true).is_err(), fails);
            server.join().unwrap();
            assert_eq!(pending(&conn), 1, "{status}");
            assert_eq!(edits(&conn).unwrap().len(), 1, "{status}");
            assert_eq!(active(&conn), some("Site"));
        }
    }
}
