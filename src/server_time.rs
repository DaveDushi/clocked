//! Keep local history on the computer's clock. Only project uploads use server time.
use crate::{config::Config, db, working_hours::account_key};
use reqwest::header::{HeaderMap, DATE};
use rusqlite::Connection;
use std::{collections::BTreeMap, sync::Mutex};

// The socket thread cannot write to SQLite. The sync thread saves its sample.
static SAMPLES: Mutex<BTreeMap<String, i64>> = Mutex::new(BTreeMap::new());

pub fn measure(headers: &HeaderMap) -> Option<i64> {
    let date = headers.get(DATE)?.to_str().ok()?;
    let server = chrono::DateTime::parse_from_rfc2822(date).ok()?;
    Some(server.timestamp_millis() - chrono::Utc::now().timestamp_millis())
}

pub fn observe(cfg: &Config, sample: Option<i64>) {
    if let Some(ms) = sample {
        SAMPLES.lock().unwrap().insert(account_key(cfg), ms);
    }
}

pub fn offset(conn: &Connection, cfg: &Config) -> i64 {
    let key = account_key(cfg);
    let meta = format!("server_offset_ms:{key}");
    let previous = db::meta_get(conn, &meta)
        .ok()
        .flatten()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let Some(ms) = SAMPLES.lock().unwrap().remove(&key) else {
        return previous;
    };
    // Date is rounded to seconds. Ignore jitter so corrections reuse the same moment.
    let ms = if ms.unsigned_abs() < 2000 { 0 } else { ms };
    if ms.abs_diff(previous) <= 2000 {
        return previous;
    }
    let _ = db::meta_set(conn, &meta, &ms.to_string());
    ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_survives_jitter_and_bad_dates_and_is_scoped_to_the_sign_in() {
        let conn = Connection::open_in_memory().unwrap();
        db::init_schema(&conn).unwrap();
        let mut cfg = Config {
            worker_url: "http://offset.test".into(),
            bearer_token: "one".into(),
            ..Default::default()
        };
        let mut headers = HeaderMap::new();
        assert!(measure(&headers).is_none());
        headers.insert(DATE, "bad".parse().unwrap());
        assert!(measure(&headers).is_none());
        headers.insert(
            DATE,
            (chrono::Utc::now() + chrono::Duration::seconds(30))
                .format("%a, %d %b %Y %H:%M:%S GMT")
                .to_string()
                .parse()
                .unwrap(),
        );
        let sample = measure(&headers).unwrap();
        assert!((28000..=30000).contains(&sample));
        observe(&cfg, Some(sample));
        assert_eq!(offset(&conn, &cfg), sample);
        observe(&cfg, Some(sample + 2000));
        assert_eq!(offset(&conn, &cfg), sample);
        observe(&cfg, None);
        assert_eq!(offset(&conn, &cfg), sample);
        observe(&cfg, Some(-1900));
        assert_eq!(offset(&conn, &cfg), 0);
        observe(&cfg, Some(-30000));
        assert_eq!(offset(&conn, &cfg), -30000);
        cfg.bearer_token = "two".into();
        assert_eq!(offset(&conn, &cfg), 0);
        cfg.bearer_token = "one".into();
        cfg.worker_url = "http://other.test".into();
        assert_eq!(offset(&conn, &cfg), 0);
    }
}
