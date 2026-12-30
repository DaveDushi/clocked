//! Team policies live outside personal settings and share one snapshot per tick.
use rusqlite::Connection;
use serde::{de::DeserializeOwned, Serialize};

use crate::{
    account::Cache,
    config::Config,
    inactivity::{self, InactivityPolicy},
    working_hours::{self, WorkingHours},
};

pub(crate) struct Policy<T> {
    pub cache: Cache,
    pub route: &'static str,
    pub valid: fn(&T) -> bool,
}

impl<T: DeserializeOwned + Serialize> Policy<T> {
    fn decode(&self, raw: &str, account: &str) -> Option<T> {
        self.cache.decode(raw, account).filter(self.valid)
    }

    pub fn cached(&self, conn: &Connection, cfg: &Config) -> Option<T> {
        self.cache.get(conn, cfg).filter(self.valid)
    }

    pub fn store(
        &self,
        conn: &Connection,
        cfg: &Config,
        value: Option<T>,
    ) -> Result<usize, Box<dyn std::error::Error>> {
        self.cache.put(conn, cfg, &value)
    }

    pub fn clear(&self, conn: &Connection) -> rusqlite::Result<()> {
        conn.execute("DELETE FROM meta WHERE key = ?", [self.cache.key])?;
        Ok(())
    }

    pub fn pull(
        &self,
        client: &reqwest::blocking::Client,
        conn: &Connection,
        cfg: &Config,
    ) -> Result<usize, Box<dyn std::error::Error>> {
        if !cfg.is_configured() {
            return Ok(0);
        }
        let endpoint = cfg.effective_worker_url().trim_end_matches('/');
        let request = client.get(format!("{endpoint}/desktop/{}", self.route));
        let response = crate::live::send(cfg, request)?;
        match response.status().as_u16() {
            404 => return Ok(0), // Older Workers do not have these endpoints.
            status @ (401 | 403) => {
                self.clear(conn)?;
                return Err(crate::sync::Denied(status, crate::sync::Route::Other).into());
            }
            _ => {}
        }
        let mut body: serde_json::Value = response.error_for_status()?.json()?;
        let field = body
            .get_mut(self.cache.field)
            .ok_or_else(|| format!("{} response missing {}", self.route, self.cache.field))?;
        let value: Option<T> = serde_json::from_value(field.take())?;
        if value.as_ref().is_some_and(|v| !(self.valid)(v)) {
            return Err(format!("invalid {} {}", self.route, self.cache.field).into());
        }
        self.store(conn, cfg, value)
    }
}

#[derive(Default)]
pub struct Policies {
    pub hours: Option<WorkingHours>,
    pub inactivity: Option<InactivityPolicy>,
}

pub fn read(conn: &Connection, cfg: &Config) -> Policies {
    if !cfg.is_configured() {
        return Policies::default();
    }
    let hours = working_hours::CACHE;
    let idle = inactivity::CACHE;
    let account = cfg.account_key();
    let query = conn.prepare_cached(
        "SELECT (SELECT value FROM meta WHERE key = ?1),
                (SELECT value FROM meta WHERE key = ?2)",
    );
    query
        .and_then(|mut stmt| {
            stmt.query_row([hours.cache.key, idle.cache.key], |row| {
                Ok(Policies {
                    hours: row
                        .get::<_, String>(0)
                        .ok()
                        .and_then(|s| hours.decode(&s, &account)),
                    inactivity: row
                        .get::<_, String>(1)
                        .ok()
                        .and_then(|s| idle.decode(&s, &account)),
                })
            })
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    #[test]
    fn snapshot_reads_existing_cache_formats_and_checks_each_assignment_independently() {
        let conn = Connection::open_in_memory().unwrap();
        db::init_schema(&conn).unwrap();
        let cfg = Config {
            bearer_token: "clk_test".into(),
            ..Config::default()
        };
        let account = cfg.account_key();
        let hours = format!(r#"{{"account":"{account}","schedule":{{"mode":"disabled"}}}}"#);
        let idle = format!(
            r#"{{"account":"{account}","policy":{{"timeout_secs":600,"warning_secs":60}}}}"#
        );
        db::meta_set(&conn, "managed_working_hours", &hours).unwrap();
        db::meta_set(&conn, "managed_inactivity", &idle).unwrap();
        let policies = read(&conn, &cfg);
        assert_eq!(policies.hours, Some(WorkingHours::Disabled));
        let expected = InactivityPolicy {
            timeout_secs: 600,
            warning_secs: 60,
        };
        assert_eq!(policies.inactivity, Some(expected));
        assert_eq!(
            inactivity::CACHE
                .store(&conn, &cfg, Some(expected))
                .unwrap(),
            0
        );

        db::meta_set(&conn, "managed_working_hours", "broken").unwrap();
        let policies = read(&conn, &cfg);
        assert_eq!(policies.hours, None);
        assert_eq!(policies.inactivity, Some(expected));
        db::meta_set(&conn, "managed_working_hours", &hours).unwrap();
        for invalid in [idle.replace(&account, "other"), idle.replace("600,", "30,")] {
            db::meta_set(&conn, "managed_inactivity", &invalid).unwrap();
            let policies = read(&conn, &cfg);
            assert_eq!(policies.hours, Some(WorkingHours::Disabled));
            assert_eq!(policies.inactivity, None);
        }
    }
}
