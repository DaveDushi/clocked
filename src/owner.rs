//! Which account the local data belongs to.
//!
//! Work recorded while signed in to one account must never reach another. When
//! a different account signs in, everything from the previous one is set aside
//! in the database. It comes back, unsent parts included, once that account
//! signs in here again. Work from before the first sign-in goes to whichever
//! account signs in first.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::{account, config::Config, db, projects, working_hours::account_key};

const KEY: &str = "data_owner";
const ENDPOINT_KEY: &str = "synced_endpoint";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Owner {
    /// The sign-in last seen for this account.
    sign_in: String,
    /// Unknown for a pasted token until the Worker has named its account.
    email: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Parked {
    endpoint: Option<String>,
    projects: projects::Parked,
}

fn load(conn: &Connection) -> rusqlite::Result<Option<Owner>> {
    Ok(db::meta_get(conn, KEY)?.and_then(|raw| serde_json::from_str(&raw).ok()))
}

fn save(conn: &Connection, key: &str, value: &impl Serialize) -> rusqlite::Result<()> {
    let raw = serde_json::to_string(value).expect("plain data");
    db::meta_set(conn, key, &raw)
}

/// Whether the local data is known to belong to the account in `cfg`.
pub fn is_settled(conn: &Connection, cfg: &Config) -> rusqlite::Result<bool> {
    Ok(load(conn)?.is_some_and(|o| o.sign_in == account_key(cfg)))
}

/// Whether the account's email is still to be found out.
pub fn is_unnamed(conn: &Connection) -> rusqlite::Result<bool> {
    Ok(load(conn)?.is_none_or(|o| o.email.is_none()))
}

/// Make the local data that of the account in `cfg`, setting aside another
/// account's. Uses the email last cached for `cfg`. Returns false when it cannot
/// tell whether this is a different account; nothing may be sent then.
pub fn settle(conn: &Connection, cfg: &Config, now: DateTime<Utc>) -> rusqlite::Result<bool> {
    if !cfg.is_configured() {
        return Ok(false);
    }
    let email = account::cached(conn, cfg)
        .map(|info| info.email.trim().to_lowercase())
        .filter(|email| !email.is_empty());
    let sign_in = account_key(cfg);
    let known = load(conn)?;
    if known
        .as_ref()
        .is_some_and(|o| o.sign_in == sign_in && (email.is_none() || o.email == email))
    {
        return Ok(true);
    }

    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if let Some(Owner {
        sign_in: old_sign_in,
        email: Some(old),
    }) = known
    {
        if old_sign_in != sign_in {
            let Some(new) = &email else {
                return Ok(false);
            };
            if old != *new {
                switch(&tx, &old, new, now)?;
                crate::logln!("another account signed in; set the previous one's data aside");
            }
        }
    }
    save(&tx, KEY, &Owner { sign_in, email })?;
    tx.commit()?;
    Ok(true)
}

fn parked_key(email: &str) -> String {
    format!("parked:{email}")
}

fn switch(tx: &Connection, old: &str, new: &str, now: DateTime<Utc>) -> rusqlite::Result<()> {
    db::switch_account(tx, old, new, now)?;
    db::clear_today_everywhere(tx)?;
    let parked = Parked {
        endpoint: db::meta_get(tx, ENDPOINT_KEY)?,
        projects: projects::park(tx)?,
    };
    save(tx, &parked_key(old), &parked)?;
    tx.execute("DELETE FROM meta WHERE key = ?1", [ENDPOINT_KEY])?;

    let key = parked_key(new);
    if let Some(raw) = db::meta_get(tx, &key)? {
        let parked: Parked = serde_json::from_str(&raw)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
        if let Some(endpoint) = parked.endpoint {
            db::meta_set(tx, ENDPOINT_KEY, &endpoint)?;
        }
        projects::unpark(tx, &parked.projects)?;
        tx.execute("DELETE FROM meta WHERE key = ?1", [&key])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn database() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        db::init_schema(&conn).unwrap();
        conn
    }

    fn config(token: &str) -> Config {
        Config {
            worker_url: "https://clocked.test".into(),
            bearer_token: token.into(),
            ..Config::default()
        }
    }

    fn at(minutes: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_790_000_000, 0).unwrap() + Duration::minutes(minutes)
    }

    fn sign_in(conn: &Connection, token: &str, email: &str, minutes: i64) -> bool {
        let cfg = config(token);
        let info = account::AccountInfo {
            name: String::new(),
            email: email.into(),
        };
        account::save(conn, &cfg, &info);
        settle(conn, &cfg, at(minutes)).unwrap()
    }

    fn work(conn: &Connection, from: i64, to: i64) {
        assert!(db::insert_closed(conn, "manual", at(from), at(to)).unwrap());
    }

    fn unsent(conn: &Connection) -> Vec<String> {
        let sessions = db::unsynced(conn).unwrap();
        sessions.into_iter().map(|s| s.start_utc).collect()
    }

    fn starts(minutes: &[i64]) -> Vec<String> {
        minutes.iter().map(|m| at(*m).to_rfc3339()).collect()
    }

    fn project_names(conn: &Connection) -> Vec<String> {
        let view = projects::view(conn).unwrap();
        view.projects.into_iter().map(|p| p.name).collect()
    }

    #[test]
    fn work_from_before_any_sign_in_goes_to_the_first_account() {
        let conn = database();
        work(&conn, 0, 5);
        projects::choose(&conn, "Early", at(0)).unwrap();
        assert!(sign_in(&conn, "a1", "a@test", 10));
        assert_eq!(unsent(&conn), starts(&[0]));
        assert_eq!(project_names(&conn), ["Early"]);
    }

    #[test]
    fn unsent_work_waits_for_its_own_account() {
        let conn = database();
        sign_in(&conn, "a1", "a@test", 0);
        work(&conn, 1, 5);
        projects::choose(&conn, "Secret", at(1)).unwrap();
        projects::choose(&conn, "Other", at(2)).unwrap();
        let before = projects::view(&conn).unwrap();

        assert!(sign_in(&conn, "b1", "b@test", 10));
        assert!(unsent(&conn).is_empty());
        assert_eq!(db::reset_synced(&conn).unwrap(), 0);
        assert_eq!(projects::view(&conn).unwrap().projects, []);
        assert_eq!(projects::unsent(&conn).unwrap(), 0);
        work(&conn, 11, 12);
        projects::choose(&conn, "Mine", at(11)).unwrap();

        // A new sign-in, with the email written differently.
        assert!(sign_in(&conn, "a2", " A@Test ", 20));
        assert_eq!(unsent(&conn), starts(&[1]));
        assert_eq!(projects::view(&conn).unwrap(), before);
        assert_eq!(projects::unsent(&conn).unwrap(), 4);

        assert!(sign_in(&conn, "b1", "b@test", 30));
        assert_eq!(unsent(&conn), starts(&[11]));
        assert_eq!(project_names(&conn), ["Mine"]);
    }

    #[test]
    fn a_running_session_is_split_at_the_sign_in() {
        let conn = database();
        sign_in(&conn, "a1", "a@test", 0);
        db::clock_in(&conn, "unlock", at(0)).unwrap();
        sign_in(&conn, "b1", "b@test", 30);
        assert_eq!(db::open_session_start(&conn).unwrap(), Some(at(30)));
        db::clock_out(&conn, "lock", at(40)).unwrap();
        assert_eq!(unsent(&conn), starts(&[30]));

        sign_in(&conn, "a1", "a@test", 50);
        let mine = db::unsynced(&conn).unwrap();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].start_utc, at(0).to_rfc3339());
        assert_eq!(mine[0].end_utc, at(30).to_rfc3339());
    }

    #[test]
    fn a_late_answer_about_earlier_time_goes_to_the_earlier_account() {
        let conn = database();
        sign_in(&conn, "a1", "a@test", 0);
        sign_in(&conn, "b1", "b@test", 30);
        work(&conn, 10, 20);
        assert!(unsent(&conn).is_empty());
        sign_in(&conn, "a1", "a@test", 40);
        assert_eq!(unsent(&conn), starts(&[10]));
    }

    #[test]
    fn signing_in_again_keeps_everything() {
        let conn = database();
        sign_in(&conn, "a1", "a@test", 0);
        work(&conn, 1, 5);
        projects::choose(&conn, "Mine", at(1)).unwrap();
        assert!(sign_in(&conn, "a2", "a@test", 10));
        assert_eq!(unsent(&conn), starts(&[1]));
        assert_eq!(project_names(&conn), ["Mine"]);
    }

    #[test]
    fn an_unnamed_token_may_not_take_over_a_named_account() {
        let conn = database();
        assert!(is_unnamed(&conn).unwrap());
        assert!(settle(&conn, &config("a1"), at(0)).unwrap());
        assert!(is_unnamed(&conn).unwrap());
        sign_in(&conn, "a1", "a@test", 1);
        assert!(!is_unnamed(&conn).unwrap());
        work(&conn, 1, 5);

        assert!(!settle(&conn, &config("pasted"), at(10)).unwrap());
        assert!(!is_settled(&conn, &config("pasted")).unwrap());
        assert!(is_settled(&conn, &config("a1")).unwrap());
        assert_eq!(unsent(&conn), starts(&[1]));
    }
}
