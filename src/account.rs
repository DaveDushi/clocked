//! Desktop identity, scoped to the same endpoint and token as managed settings.
use reqwest::blocking::Client;
use rusqlite::Connection;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

use crate::{config::Config, db};

const CACHE: Cache = Cache {
    key: "account_info",
    field: "info",
};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AccountInfo {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: String,
}

impl AccountInfo {
    pub fn is_empty(&self) -> bool {
        self.name.trim().is_empty() && self.email.trim().is_empty()
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn display_primary(&self) -> Option<&str> {
        [self.name.trim(), self.email.trim()]
            .into_iter()
            .find(|value| !value.is_empty())
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn display_secondary(&self) -> Option<&str> {
        let name = self.name.trim();
        let email = self.email.trim();
        (!name.is_empty() && !email.is_empty() && name.to_lowercase() != email.to_lowercase())
            .then_some(email)
    }
}

#[derive(Serialize, Deserialize)]
struct Entry<T> {
    account: String,
    // Keep the on-disk names of the identity, schedule and inactivity fields.
    #[serde(flatten)]
    fields: BTreeMap<String, T>,
}

pub(crate) struct Cache {
    pub key: &'static str,
    pub field: &'static str,
}

impl Cache {
    pub fn decode<T: DeserializeOwned>(&self, raw: &str, account: &str) -> Option<T> {
        let mut entry: Entry<T> = serde_json::from_str(raw).ok()?;
        if entry.account != account {
            return None;
        }
        entry.fields.remove(self.field)
    }

    pub fn get<T: DeserializeOwned>(&self, conn: &Connection, cfg: &Config) -> Option<T> {
        if !cfg.is_configured() {
            return None;
        }
        self.decode(&db::meta_get(conn, self.key).ok()??, &cfg.account_key())
    }

    pub fn put(
        &self,
        conn: &Connection,
        cfg: &Config,
        value: &impl Serialize,
    ) -> Result<usize, Box<dyn std::error::Error>> {
        let raw = serde_json::to_string(&Entry {
            account: cfg.account_key(),
            fields: BTreeMap::from([(self.field.to_owned(), value)]),
        })?;
        if db::meta_get(conn, self.key)?.as_deref() == Some(&raw) {
            return Ok(0);
        }
        db::meta_set(conn, self.key, &raw)?;
        Ok(1)
    }
}

pub fn cached(conn: &Connection, cfg: &Config) -> Option<AccountInfo> {
    CACHE
        .get::<AccountInfo>(conn, cfg)
        .filter(|info| !info.is_empty())
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn cached_for_config(cfg: &Config) -> Option<AccountInfo> {
    if !cfg.is_configured() {
        return None;
    }
    cached(&db::open().ok()?, cfg)
}

pub fn save(conn: &Connection, cfg: &Config, info: &AccountInfo) {
    if !cfg.is_configured() {
        return;
    }
    if !info.is_empty() {
        let _ = CACHE.put(conn, cfg, info);
        return;
    }
    // A denial for an old token must not clear a newer sign-in.
    let Ok(Some(raw)) = db::meta_get(conn, CACHE.key) else {
        return;
    };
    if CACHE
        .decode::<AccountInfo>(&raw, &cfg.account_key())
        .is_some()
    {
        let _ = conn.execute(
            "DELETE FROM meta WHERE key = ? AND value = ?",
            [CACHE.key, &raw],
        );
    }
}

/// Refresh on a background thread. Older Workers and transient failures leave
/// the last known identity available offline.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn fetch_and_cache(cfg: &Config) -> Option<AccountInfo> {
    if !cfg.is_configured() {
        return None;
    }
    let client = Client::builder().build().ok()?;
    fetch_with_conn(&client, &db::open().ok()?, cfg)
}

pub fn fetch_with_conn(client: &Client, conn: &Connection, cfg: &Config) -> Option<AccountInfo> {
    let endpoint = cfg.effective_worker_url().trim_end_matches('/');
    let request = client
        .get(format!("{endpoint}/desktop/me"))
        .timeout(Duration::from_secs(5));
    let response = crate::live::send(cfg, request).ok()?;
    match response.status().as_u16() {
        401 | 403 => {
            save(conn, cfg, &AccountInfo::default());
            None
        }
        200 => {
            let info: AccountInfo = response.json().ok()?;
            save(conn, cfg, &info);
            (!info.is_empty()).then_some(info)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn identity(name: &str, email: &str) -> AccountInfo {
        AccountInfo {
            name: name.into(),
            email: email.into(),
        }
    }

    fn database() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        db::init_schema(&conn).unwrap();
        conn
    }

    #[test]
    fn display_trims_blanks_and_avoids_duplicate_email() {
        for (name, email, primary, secondary) in [
            (" Alice ", " a@test ", Some("Alice"), Some("a@test")),
            (" A@Test ", "a@test", Some("A@Test"), None),
            ("Éva@test", "éva@test", Some("Éva@test"), None),
            ("a@test", "a@test", Some("a@test"), None),
            (" \t", " a@test ", Some("a@test"), None),
            (" Alice ", " ", Some("Alice"), None),
            ("", "", None, None),
            (" \n", "\t", None, None),
        ] {
            let info = identity(name, email);
            assert_eq!(info.display_primary(), primary);
            assert_eq!(info.display_secondary(), secondary);
            assert_eq!(info.is_empty(), primary.is_none());
        }
    }

    #[test]
    fn unconfigured_computers_skip_lookup_and_refresh() {
        let cfg = Config::default();
        assert_eq!(cached_for_config(&cfg), None);
        assert_eq!(fetch_and_cache(&cfg), None);
    }

    #[test]
    fn cache_requires_the_same_endpoint_and_token() {
        let conn = database();
        let mut cfg = Config {
            bearer_token: "clk_test_token_one".into(),
            worker_url: "https://first.test/".into(),
            ..Config::default()
        };
        let info = identity("Alice", "alice@example.test");
        assert_eq!(cached(&conn, &cfg), None);
        save(&conn, &cfg, &info);
        let raw = db::meta_get(&conn, CACHE.key).unwrap().unwrap();
        assert!(!raw.contains(&cfg.bearer_token));
        cfg.worker_url = "https://first.test".into();
        assert_eq!(cached(&conn, &cfg), Some(info.clone()));
        let other_server = Config {
            worker_url: "https://second.test".into(),
            ..cfg.clone()
        };
        let other_user = Config {
            bearer_token: "clk_test_token_two".into(),
            ..cfg.clone()
        };
        for other in [other_server, other_user, Config::default()] {
            assert_eq!(cached(&conn, &other), None);
            save(&conn, &other, &AccountInfo::default());
            assert_eq!(cached(&conn, &cfg), Some(info.clone()));
        }
        save(&conn, &cfg, &identity(" ", "\t"));
        assert_eq!(cached(&conn, &cfg), None);
        assert_eq!(db::meta_get(&conn, CACHE.key).unwrap(), None);
    }

    /// Drop the connection without a response to simulate a network failure.
    fn refresh(
        response: Option<(u16, &'static str)>,
    ) -> (Option<AccountInfo>, Option<AccountInfo>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let cfg = Config {
            bearer_token: "clk_test_token_one".into(),
            worker_url: format!("http://{}/", listener.local_addr().unwrap()),
            ..Config::default()
        };
        let conn = database();
        save(&conn, &cfg, &identity("", "old@example.test"));
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(&socket).lines().map(Result::unwrap);
            assert!(lines.next().unwrap().starts_with("GET /desktop/me "));
            assert!(lines
                .take_while(|line| !line.is_empty())
                .any(|line| line.eq_ignore_ascii_case("Authorization: Bearer clk_test_token_one")));
            if let Some((status, body)) = response {
                write!(socket, "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let client = Client::builder().no_proxy().build().unwrap();
        let result = fetch_with_conn(&client, &conn, &cfg);
        server.join().unwrap();
        (result, cached(&conn, &cfg))
    }

    #[test]
    fn refresh_returns_and_persists_the_current_identity() {
        let info = identity("Alice", "alice@example.test");
        assert_eq!(
            refresh(Some((
                200,
                r#"{"name":"Alice","email":"alice@example.test"}"#
            ))),
            (Some(info.clone()), Some(info))
        );
    }

    #[test]
    fn denied_access_clears_the_identity() {
        for status in [401, 403] {
            assert_eq!(refresh(Some((status, "denied"))), (None, None));
        }
    }

    #[test]
    fn failed_refresh_keeps_the_cached_identity() {
        for response in [
            None,
            Some((404, "missing")),
            Some((500, "error")),
            Some((200, "invalid")),
        ] {
            assert_eq!(
                refresh(response),
                (None, Some(identity("", "old@example.test")))
            );
        }
    }
}
