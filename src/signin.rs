//! Browser sign-in: the desktop version of the iPhone app's flow.
//!
//! The app listens on a random 127.0.0.1 port and opens the dashboard with a
//! `state` and a PKCE challenge. Once the user confirms the account there, the
//! page sends the browser back to the listener with a one-time code, which only
//! this process can swap for a device token because it holds the verifier.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// Long enough to create an account and confirm its email on the way.
const WAIT: Duration = Duration::from_secs(15 * 60);
const POLL: Duration = Duration::from_millis(100);
/// Browsers open spare connections that never send anything, so keep this short.
const READ_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_REQUEST: usize = 16 * 1024;

/// The newest attempt. Clicking Sign in again replaces the one still waiting.
static ATTEMPT: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, PartialEq)]
pub struct SignedIn {
    pub worker_url: String,
    pub token: String,
    pub server_offset: Option<i64>,
    pub name: String,
    pub email: String,
}

/// Run one sign-in on a background thread. `done` gets the outcome on that
/// thread, and is not called if a newer attempt replaced this one.
pub fn start(
    worker_url: String,
    open_browser: fn(&str),
    done: impl FnOnce(Result<SignedIn, String>) + Send + 'static,
) {
    let attempt = ATTEMPT.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let current = || ATTEMPT.load(Ordering::SeqCst) == attempt;
        if let Some(result) = run(&worker_url, open_browser, current, WAIT) {
            if let Err(e) = &result {
                crate::logln!("sign-in failed: {e}");
            }
            done(result);
        }
    });
}

fn run(
    worker_url: &str,
    open_browser: impl FnOnce(&str),
    current: impl Fn() -> bool,
    wait: Duration,
) -> Option<Result<SignedIn, String>> {
    let endpoint = worker_url.trim().trim_end_matches('/');
    let state = nonce();
    let verifier = nonce();
    let challenge = base64url(&Sha256::digest(verifier.as_bytes()));

    let bound = TcpListener::bind(("127.0.0.1", 0)).and_then(|listener| {
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        Ok((listener, port))
    });
    let (listener, port) = match bound {
        Ok(bound) => bound,
        Err(e) => return Some(Err(format!("Could not start sign-in: {e}"))),
    };
    open_browser(&format!(
        "{endpoint}/?desktop=1&port={port}&state={state}&challenge={challenge}"
    ));

    let deadline = Instant::now() + wait;
    while current() {
        if Instant::now() >= deadline {
            return Some(Err("Sign-in timed out. Choose Sign in to try again.".into()));
        }
        let Ok((mut stream, _)) = listener.accept() else {
            std::thread::sleep(POLL);
            continue;
        };
        let Some(target) = read_target(&mut stream) else {
            continue;
        };
        let Some(code) = callback_code(&target, &state) else {
            respond(&mut stream, "404 Not Found", "Nothing here", "");
            continue;
        };
        let result = exchange(endpoint, &code, &verifier);
        match &result {
            Ok(_) => respond(
                &mut stream,
                "200 OK",
                "This computer is connected",
                "You can close this tab. Clocked keeps running in the background.",
            ),
            Err(e) => respond(&mut stream, "400 Bad Request", "Could not sign in", e),
        }
        return Some(result);
    }
    None
}

/// Read one request and return its target if it is a GET.
fn read_target(stream: &mut TcpStream) -> Option<String> {
    // Windows and macOS sockets inherit the listener's non-blocking mode.
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(READ_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(READ_TIMEOUT)).ok()?;
    let mut request = Vec::new();
    let mut chunk = [0u8; 2048];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 || request.len() + n > MAX_REQUEST {
            return None;
        }
        request.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8_lossy(&request);
    let mut first = text.lines().next()?.split(' ');
    (first.next() == Some("GET")).then(|| first.next().map(str::to_string))?
}

/// The code, if this is our callback carrying the state we generated.
fn callback_code(target: &str, state: &str) -> Option<String> {
    let query = target.strip_prefix("/signin?")?;
    let value = |name: &str| {
        let mut found = query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .filter(|(key, _)| *key == name);
        let (_, value) = found.next()?;
        found.next().is_none().then_some(value)
    };
    if value("state") != Some(state) {
        return None;
    }
    value("code")
        .filter(|code| !code.is_empty())
        .map(str::to_string)
}

/// `title` and `detail` are our own fixed messages, never request data.
fn respond(stream: &mut TcpStream, status: &str, title: &str, detail: &str) {
    let body = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title>\
         <style>:root{{color-scheme:light dark}}body{{font:16px/1.5 system-ui,sans-serif;\
         max-width:26rem;margin:20vh auto;padding:0 1.5rem;text-align:center}}\
         h1{{font-size:1.4rem}}</style><h1>{title}</h1><p>{detail}</p></html>"
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn exchange(endpoint: &str, code: &str, verifier: &str) -> Result<SignedIn, String> {
    #[derive(serde::Deserialize)]
    struct Reply {
        token: String,
        #[serde(default)]
        name: String,
        email: String,
    }
    let offline = |_| "Could not reach Clocked. Check your connection and try again.".to_string();
    let response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(offline)?
        .post(format!("{endpoint}/desktop/exchange"))
        .json(&serde_json::json!({ "code": code, "verifier": verifier, "name": computer_name() }))
        .send()
        .map_err(offline)?;
    match response.status().as_u16() {
        200 => {}
        403 => return Err("Your account is still waiting for approval.".into()),
        409 => {
            return Err("Your account has reached its device limit. Revoke a device in Settings on the Clocked website, then try again.".into())
        }
        429 => return Err("Too many attempts. Wait a few minutes and try again.".into()),
        _ => return Err("That sign-in link has expired. Choose Sign in to try again.".into()),
    }
    // Save where the server really is: a redirect to another host drops the
    // Authorization header, so syncing through an old address would fail.
    let worker_url = response
        .url()
        .as_str()
        .strip_suffix("/desktop/exchange")
        .unwrap_or(endpoint)
        .to_string();
    let server_offset = crate::server_time::measure(response.headers());
    let reply: Reply = response.json().map_err(offline)?;
    if reply.token.trim().is_empty() {
        return Err("Clocked did not return a sign-in. Please try again.".into());
    }
    Ok(SignedIn {
        worker_url,
        token: reply.token,
        server_offset,
        name: reply.name,
        email: reply.email,
    })
}

/// Name shown in the account's device list, within the server's 64-character limit.
fn computer_name() -> String {
    let name = std::env::var("COMPUTERNAME").ok().or_else(|| {
        let output = std::process::Command::new("uname")
            .arg("-n")
            .output()
            .ok()?;
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    });
    let name = name.unwrap_or_default();
    let name = name.trim();
    name.strip_suffix(".local")
        .unwrap_or(name)
        .chars()
        .take(64)
        .collect()
}

/// 32 bytes hashed from 366 random bits (three v4 UUIDs), as 43 characters.
fn nonce() -> String {
    let mut hash = Sha256::new();
    for _ in 0..3 {
        hash.update(uuid::Uuid::new_v4().as_bytes());
    }
    base64url(&hash.finalize())
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let group = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(group >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A one-request Worker that replies with `status` and `body` and reports what it got.
    fn worker(status: &'static str, body: &'static str) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            let mut chunk = [0u8; 4096];
            while !request.ends_with('}') {
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0);
                request.push_str(&String::from_utf8_lossy(&chunk[..n]));
            }
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            tx.send(request).unwrap();
        });
        (url, rx)
    }

    fn param(url: &str, name: &str) -> String {
        let url = reqwest::Url::parse(url).unwrap();
        let found = url.query_pairs().find(|(k, _)| k == name).unwrap();
        found.1.into_owned()
    }

    fn get(port: &str, target: &str) -> String {
        let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    /// Drive a whole sign-in with a stand-in browser.
    fn sign_in(status: &'static str, body: &'static str) -> (Result<SignedIn, String>, String) {
        let (url, requests) = worker(status, body);
        let (page_tx, page_rx) = mpsc::channel();
        let browser = move |link: &str| {
            let link = link.to_string();
            std::thread::spawn(move || {
                let (port, state) = (param(&link, "port"), param(&link, "state"));
                // An idle spare connection, a favicon and a forged state must not end the wait.
                let _spare = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
                assert!(get(&port, "/favicon.ico").starts_with("HTTP/1.1 404"));
                assert!(get(&port, "/signin?code=evil&state=wrong").starts_with("HTTP/1.1 404"));
                let page = get(&port, &format!("/signin?code=good&state={state}"));
                page_tx.send((link, page)).unwrap();
            });
        };
        let result = run(&url, browser, || true, Duration::from_secs(20)).unwrap();
        let (link, page) = page_rx.recv().unwrap();
        let request = requests.recv().unwrap();
        assert!(request.starts_with("POST /desktop/exchange "));
        let sent: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(sent["code"], "good");
        let verifier = sent["verifier"].as_str().unwrap();
        assert_eq!(
            base64url(&Sha256::digest(verifier.as_bytes())),
            param(&link, "challenge")
        );
        assert!(!link.contains(verifier));
        assert_eq!(param(&link, "desktop"), "1");
        (result, page)
    }

    #[test]
    fn browser_callback_is_exchanged_for_a_device_token() {
        let (result, page) = sign_in(
            "200 OK",
            r#"{"token":"clk_new","name":"Alice","email":"a@example.test"}"#,
        );
        let signed_in = result.unwrap();
        assert_eq!(signed_in.token, "clk_new");
        assert_eq!(signed_in.name, "Alice");
        assert_eq!(signed_in.email, "a@example.test");
        assert!(page.starts_with("HTTP/1.1 200"));
        assert!(!page.contains("clk_new"));
    }

    #[test]
    fn a_moved_server_is_saved_at_its_new_address() {
        let (new, _requests) = worker("200 OK", r#"{"token":"clk_new","email":"a@example.test"}"#);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let old = format!("http://{}", listener.local_addr().unwrap());
        let location = format!("{new}/desktop/exchange");
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 4096];
            while !request.ends_with(b"}") {
                let n = stream.read(&mut chunk).unwrap();
                request.extend_from_slice(&chunk[..n]);
            }
            write!(stream, "HTTP/1.1 308 Permanent Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let signed_in = exchange(&old, "code", "verifier").unwrap();
        assert_eq!(signed_in.worker_url, new);
        assert_eq!(signed_in.name, ""); // Older Workers return only the email.
        assert_eq!(signed_in.email, "a@example.test");
    }

    #[test]
    fn a_refused_exchange_is_explained_in_the_browser_and_the_app() {
        let (result, page) = sign_in("409 Conflict", r#"{"error":"limit"}"#);
        let error = result.unwrap_err();
        assert!(error.contains("device limit"));
        assert!(page.starts_with("HTTP/1.1 400") && page.contains(&error));
    }

    #[test]
    fn a_newer_attempt_ends_quietly_and_an_abandoned_one_times_out() {
        assert_eq!(run("http://x", |_| {}, || false, WAIT), None);
        let timed_out = run("http://x", |_| {}, || true, Duration::ZERO);
        assert!(timed_out.unwrap().unwrap_err().contains("timed out"));
    }

    #[test]
    fn callbacks_need_the_exact_state_and_one_code() {
        assert_eq!(
            callback_code("/signin?code=a&state=s", "s"),
            Some("a".into())
        );
        for bad in [
            "/signin?code=a",
            "/signin?code=&state=s",
            "/signin?code=a&code=b&state=s",
            "/signin?code=a&state=x&state=s",
            "/other?code=a&state=s",
        ] {
            assert_eq!(callback_code(bad, "s"), None, "{bad}");
        }
    }

    #[test]
    fn keys_match_the_format_the_worker_accepts() {
        assert_eq!(base64url(b"\xfb\xff\xfe\x00"), "-__-AA");
        let key = nonce();
        assert_eq!(key.len(), 43);
        assert!(key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        assert_ne!(key, nonce());
    }
}
