//! A socket only tells the desktop when to run its usual HTTP sync.
use crate::config::Config;
use reqwest::blocking::{RequestBuilder, Response};
use std::{
    io::ErrorKind,
    net::{Shutdown, TcpStream, ToSocketAddrs},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tungstenite::{client::IntoClientRequest, Error, HandshakeError, Message};

#[derive(Clone, Copy)]
struct Timing {
    io: Duration,
    burst: Duration,
    ping: Duration,
    grace: Duration,
    probe: Duration,
    hourly: Duration,
    first: Duration,
}

const TIMING: Timing = Timing {
    io: Duration::from_secs(1),
    burst: Duration::from_millis(300),
    ping: Duration::from_secs(60),
    grace: Duration::from_secs(15),
    probe: Duration::from_secs(5),
    hourly: Duration::from_secs(3600),
    first: Duration::from_secs(1),
};

enum Event {
    Wake,
    Success,
    Recovered,
    Unauthorized,
    Stop,
}

#[derive(Default)]
struct State {
    socket: Mutex<Option<Arc<TcpStream>>>,
    stopped: AtomicBool,
    connected: AtomicBool,
    probe: AtomicBool,
    retry: AtomicBool,
    unauthorized: AtomicBool,
}

struct Listener {
    key: String,
    state: Arc<State>,
    events: mpsc::Sender<Event>,
}

impl Listener {
    fn configure(&mut self, config: &Config, timing: Timing, notify: Notify) {
        if self.key != config.account_key() {
            self.signal(Event::Stop);
            *self = listen(config, timing, notify);
        }
    }

    fn allows(&self, key: &str) -> bool {
        self.key == key
    }

    fn wake(&self, reason: &str) {
        if reason == "unlock" && self.state.connected.load(Ordering::Acquire) {
            // A missed resume can leave a half-open socket marked connected.
            self.state.probe.store(true, Ordering::Release);
        } else {
            self.signal(Event::Wake);
        }
    }

    fn http_result(&self, status: reqwest::StatusCode, was_down: bool, from_open: bool) {
        if status == reqwest::StatusCode::UNAUTHORIZED {
            self.signal(Event::Unauthorized);
        } else if status.is_success()
            && was_down
            && !from_open
            && !self.state.connected.load(Ordering::Acquire)
        {
            self.signal(Event::Success);
        }
    }

    fn signal(&self, event: Event) {
        if matches!(event, Event::Stop) {
            self.state.stopped.store(true, Ordering::Release);
        }
        if matches!(event, Event::Unauthorized) {
            self.state.unauthorized.store(true, Ordering::Release);
        }
        // Record recovery in response order. An older success may still be queued
        // behind a slow upgrade when a later HTTP request rejects the token.
        let event = match event {
            Event::Success if self.state.unauthorized.swap(false, Ordering::AcqRel) => {
                Event::Recovered
            }
            other => other,
        };
        let interrupt = !matches!(event, Event::Success | Event::Recovered);
        let _ = self.events.send(event);
        if interrupt {
            if let Some(socket) = self.state.socket.lock().unwrap().as_ref() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }
}

static OPEN_REFRESH: AtomicBool = AtomicBool::new(false);
thread_local! {
    static FROM_OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn take_open_refresh() -> bool {
    OPEN_REFRESH.swap(false, Ordering::AcqRel)
}

pub fn mark_open_refresh(from_open: bool) {
    FROM_OPEN.set(from_open);
}

static DESKTOP: Mutex<Option<(Notify, Listener)>> = Mutex::new(None);

pub fn start(config: &Config, wake: impl Fn() + Send + Sync + 'static) {
    let notify: Notify = Arc::new(move |hint| {
        if hint.projects {
            crate::projects::request_refresh();
        }
        if hint.policy {
            crate::sync::request_policy();
        }
        if hint.sessions {
            crate::sync::request_today();
        }
        wake();
    });
    let mut desktop = DESKTOP.lock().unwrap();
    let listener = listen(config, TIMING, notify.clone());
    *desktop = Some((notify, listener));
}

pub fn configure(config: &Config) {
    let mut desktop = DESKTOP.lock().unwrap();
    let Some((notify, old)) = desktop.as_mut() else {
        return;
    };
    old.configure(config, TIMING, notify.clone());
}

pub fn wake(reason: &str) {
    if let Some((_, listener)) = DESKTOP.lock().unwrap().as_ref() {
        listener.wake(reason);
    }
}

/// False once the server refused this sign-in. Offline accounts stay signed in.
#[cfg(any(windows, target_os = "macos"))]
pub fn signed_in(cfg: &Config) -> bool {
    let desktop = DESKTOP.lock().unwrap();
    account_status(cfg, desktop.as_ref().map(|(_, listener)| listener))
}

#[cfg(any(windows, target_os = "macos", test))]
fn account_status(cfg: &Config, listener: Option<&Listener>) -> bool {
    cfg.is_configured()
        && !listener.is_some_and(|l| {
            l.state.unauthorized.load(Ordering::Acquire) && l.key == cfg.account_key()
        })
}

pub fn connected() -> bool {
    DESKTOP
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|(_, listener)| listener.state.connected.load(Ordering::Acquire))
}

pub fn send(cfg: &Config, request: RequestBuilder) -> Result<Response, Box<dyn std::error::Error>> {
    let key = cfg.account_key();
    {
        let desktop = DESKTOP.lock().unwrap();
        if let Some((_, listener)) = desktop.as_ref() {
            if !listener.allows(&key) {
                return Err("sign-in changed or expired".into());
            }
        }
    }
    let request = match crate::sync::remaining_time() {
        Some(Duration::ZERO) => return Err("sync deadline reached".into()),
        Some(remaining) => request.timeout(remaining),
        None => request,
    };
    let was_down = !connected();
    let response = request.bearer_auth(&cfg.bearer_token).send()?;
    if let Some((_, listener)) = DESKTOP.lock().unwrap().as_ref() {
        if listener.key == key {
            listener.http_result(response.status(), was_down, FROM_OPEN.get());
        }
    }
    Ok(response)
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Hint {
    projects: bool,
    policy: bool,
    sessions: bool,
}

impl Hint {
    const ALL: Self = Self {
        projects: true,
        policy: true,
        sessions: true,
    };
    fn parse(text: &str) -> Self {
        #[derive(serde::Deserialize)]
        struct Change {
            r#type: String,
            what: Vec<String>,
        }
        let Ok(change) = serde_json::from_str::<Change>(text) else {
            return Self::ALL;
        };
        if change.r#type != "changed" || change.what.is_empty() {
            return Self::ALL;
        }
        let mut hint = Self::default();
        for part in change.what {
            match part.as_str() {
                "sessions" => hint.sessions = true,
                "projects" => hint.projects = true,
                "policy" => hint.policy = true,
                _ => return Self::ALL,
            }
        }
        hint
    }
}

type Notify = Arc<dyn Fn(Hint) + Send + Sync>;

fn listen(cfg: &Config, timing: Timing, notify: Notify) -> Listener {
    let (events, rx) = mpsc::channel();
    let state = Arc::new(State::default());
    let listener = Listener {
        key: cfg.account_key(),
        state: state.clone(),
        events,
    };
    if cfg.is_configured() {
        let config = cfg.clone();
        std::thread::spawn(move || run(&config, &state, rx, timing, notify));
    }
    listener
}

fn run(cfg: &Config, state: &State, rx: mpsc::Receiver<Event>, timing: Timing, notify: Notify) {
    let mut backoff = None;
    while !state.stopped.load(Ordering::Acquire) {
        let mut opened = None;
        let status = connect(cfg, state, timing, &mut opened, &notify)
            .ok()
            .flatten();
        state.connected.store(false, Ordering::Release);
        let retry = state.retry.swap(false, Ordering::AcqRel);
        // A read can fail before the queued unlock probe gets to send its ping.
        let pending_probe = state.probe.swap(false, Ordering::AcqRel);
        state.socket.lock().unwrap().take();
        if status == Some(401) {
            state.unauthorized.store(true, Ordering::Release);
        }
        if opened.is_some_and(|at: Instant| at.elapsed() >= Duration::from_secs(60)) {
            backoff = None;
        }
        let hourly = matches!(status, Some(403 | 404 | 426));
        let delay = if hourly {
            timing.hourly
        } else if retry || pending_probe {
            Duration::ZERO
        } else {
            let jitter = || timing.first * (1 + (uuid::Uuid::new_v4().as_u128() % 10) as u32);
            let delay = backoff.unwrap_or_else(jitter);
            backoff = Some((delay * 2).min(Duration::from_secs(60)));
            delay
        };
        let until = Instant::now() + delay;
        loop {
            let paused = state.unauthorized.load(Ordering::Acquire);
            let event = if paused {
                rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            } else {
                rx.recv_timeout(until.saturating_duration_since(Instant::now()))
            };
            match event {
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(_) | Ok(Event::Stop) => return,
                Ok(Event::Wake) if !paused && !hourly => break,
                Ok(result @ (Event::Success | Event::Recovered)) => {
                    if state.unauthorized.load(Ordering::Acquire) {
                        continue;
                    }
                    backoff = None;
                    if matches!(result, Event::Recovered) || status == Some(403) {
                        break;
                    }
                }
                Ok(Event::Wake | Event::Unauthorized) => (),
            }
        }
    }
}

// Windows reports TimedOut where Unix reports WouldBlock. Keep the TLS
// handshake alive across both kinds of short read timeout.
struct Upgrade<'a> {
    tcp: &'a TcpStream,
    deadline: Instant,
    state: &'a State,
}

impl std::io::Read for Upgrade<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if !self.state.connected.load(Ordering::Acquire)
                && (Instant::now() >= self.deadline || self.state.stopped.load(Ordering::Acquire))
            {
                return Err(ErrorKind::TimedOut.into());
            }
            match self.tcp.read(buf) {
                Err(e)
                    if !self.state.connected.load(Ordering::Acquire)
                        && matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) =>
                {
                    continue
                }
                result => return result,
            }
        }
    }
}

impl std::io::Write for Upgrade<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.tcp.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.tcp.flush()
    }
}

fn connect(
    cfg: &Config,
    state: &State,
    timing: Timing,
    opened: &mut Option<Instant>,
    notify: &Notify,
) -> Result<Option<u16>, Box<dyn std::error::Error>> {
    let mut url = reqwest::Url::parse(cfg.effective_worker_url())?;
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        _ => return Err("invalid server scheme".into()),
    };
    url.set_scheme(scheme)
        .map_err(|_| "invalid socket scheme")?;
    url.set_path(&format!(
        "{}/desktop/live",
        url.path().trim_end_matches('/')
    ));
    url.set_query(None);
    url.set_fragment(None);
    let mut request = url.as_str().into_client_request()?;
    let auth = format!("Bearer {}", cfg.bearer_token).parse()?;
    request.headers_mut().insert("Authorization", auth);
    let host = url
        .host_str()
        .ok_or("missing host")?
        .trim_matches(['[', ']']);
    let port = url.port_or_known_default().ok_or("missing port")?;
    let mut addresses = (host, port).to_socket_addrs()?;
    let tcp = addresses
        .find_map(|addr| {
            if state.stopped.load(Ordering::Acquire) {
                return None;
            }
            TcpStream::connect_timeout(&addr, Duration::from_secs(5)).ok()
        })
        .ok_or("server unreachable")?;
    tcp.set_write_timeout(Some(timing.io))?;
    tcp.set_read_timeout(Some(timing.io))?;
    // Not `try_clone`: on Windows a clone can report that it is not connected, and
    // then neither sign-out nor waking could close the socket.
    let tcp = Arc::new(tcp);
    *state.socket.lock().unwrap() = Some(tcp.clone());
    if state.stopped.load(Ordering::Acquire) {
        return Ok(None);
    }
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(65536))
        .max_frame_size(Some(65536));
    let deadline = Instant::now() + Duration::from_secs(15);
    let stream = Upgrade {
        tcp: &tcp,
        deadline,
        state,
    };
    let mut handshake = tungstenite::client_tls_with_config(request, stream, Some(config), None);
    let (mut socket, _) = loop {
        match handshake {
            Ok(pair) => break pair,
            Err(HandshakeError::Interrupted(mid))
                if Instant::now() < deadline && !state.stopped.load(Ordering::Acquire) =>
            {
                handshake = mid.handshake();
            }
            Err(HandshakeError::Failure(Error::Http(response))) => {
                return Ok(Some(response.status().as_u16()))
            }
            Err(_) => return Ok(None),
        }
    };
    *opened = Some(Instant::now());
    state.probe.store(false, Ordering::Release);
    state.retry.store(false, Ordering::Release);
    state.connected.store(true, Ordering::Release);
    let mut pending = Hint::ALL;
    let mut initial = true;
    let mut due = Instant::now() + timing.burst;
    let mut ping = Instant::now() + timing.ping;
    let mut waiting = false;
    while !state.stopped.load(Ordering::Acquire) {
        let now = Instant::now();
        if pending != Hint::default() && now >= due {
            if initial {
                OPEN_REFRESH.store(true, Ordering::Release);
                initial = false;
            }
            notify(std::mem::take(&mut pending));
        }
        // Finish any outstanding ping first so repeated unlocks cannot
        // postpone the deadline or mistake an older pong for a new one.
        if waiting && state.probe.load(Ordering::Acquire) {
            ping = ping.min(now + timing.probe);
        }
        let probe = !waiting && state.probe.swap(false, Ordering::AcqRel);
        if now >= ping || probe {
            if waiting {
                break;
            }
            state.retry.store(probe, Ordering::Release);
            socket.send(Message::text("ping"))?;
            waiting = true;
            ping = now + if probe { timing.probe } else { timing.grace };
        }
        let deadline = if pending == Hint::default() {
            ping
        } else {
            ping.min(due)
        };
        // On Windows, shutting the socket down does not end a blocked read while the
        // other side is silent, so `signal` depends on this limit to be noticed.
        let timeout = deadline
            .saturating_duration_since(now)
            .clamp(Duration::from_millis(1), timing.io);
        tcp.set_read_timeout(Some(timeout))?;
        let hint = match socket.read() {
            Ok(Message::Text(text)) if text == "pong" => {
                if waiting {
                    state.retry.store(false, Ordering::Release);
                    waiting = false;
                    ping = Instant::now() + timing.ping;
                }
                continue;
            }
            Ok(Message::Text(text)) => Hint::parse(&text),
            Ok(Message::Binary(_)) => Hint::ALL,
            Ok(Message::Close(_)) => break,
            Ok(_) => continue,
            Err(Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue
            }
            Err(_) => break,
        };
        if pending == Hint::default() {
            due = Instant::now() + timing.burst;
        }
        pending.projects |= hint.projects;
        pending.policy |= hint.policy;
        pending.sessions |= hint.sessions;
    }
    if pending != Hint::default() && !state.stopped.load(Ordering::Acquire) {
        if initial {
            OPEN_REFRESH.store(true, Ordering::Release);
        }
        notify(pending);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    const WAIT: Duration = Duration::from_secs(3);
    const FAST: Timing = Timing {
        io: Duration::from_millis(400),
        burst: Duration::from_millis(40),
        ping: Duration::from_secs(10),
        grace: Duration::from_millis(100),
        probe: Duration::from_millis(100),
        hourly: Duration::from_millis(400),
        first: Duration::from_millis(3),
    };

    struct Server {
        port: TcpListener,
        listener: Listener,
        hints: mpsc::Receiver<Hint>,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.listener.signal(Event::Stop);
        }
    }

    impl Server {
        fn new(timing: Timing) -> Self {
            let port = TcpListener::bind("127.0.0.1:0").unwrap();
            port.set_nonblocking(true).unwrap();
            let cfg = Config {
                worker_url: format!("http://{}/", port.local_addr().unwrap()),
                bearer_token: "clk_live_test".into(),
                ..Config::default()
            };
            let (tx, hints) = mpsc::channel();
            let listener = listen(
                &cfg,
                timing,
                Arc::new(move |hint| {
                    let _ = tx.send(hint);
                }),
            );
            Self {
                port,
                listener,
                hints,
            }
        }

        fn accept(&self, timeout: Duration) -> Option<TcpStream> {
            let start = Instant::now();
            while start.elapsed() < timeout {
                match self.port.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream.set_read_timeout(Some(WAIT)).unwrap();
                        return Some(stream);
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("{e}"),
                }
            }
            None
        }

        fn open(&self) -> tungstenite::WebSocket<TcpStream> {
            let socket = tungstenite::accept(self.accept(WAIT).unwrap()).unwrap();
            assert_eq!(self.hints.recv_timeout(WAIT).unwrap(), Hint::ALL);
            socket
        }

        fn refuse(&self, status: u16) {
            self.refuse_with(status, "clk_live_test");
        }

        fn refuse_with(&self, status: u16, token: &str) {
            Self::deny(self.accept(WAIT).unwrap(), status, token);
        }

        fn deny(mut stream: TcpStream, status: u16, token: &str) {
            let header = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>();
            assert_eq!(header[0], "GET /desktop/live HTTP/1.1");
            assert!(header
                .iter()
                .any(|line| line.eq_ignore_ascii_case(&format!("Authorization: Bearer {token}"))));
            write!(
                stream,
                "HTTP/1.1 {status} Denied\r\nContent-Length: 0\r\n\r\n"
            )
            .unwrap();
        }
    }

    #[test]
    fn bursts_merge_and_pong_is_silent() {
        let server = Server::new(FAST);
        let mut peer = server.open();
        peer.send(Message::text("pong")).unwrap();
        assert!(server.hints.recv_timeout(FAST.burst * 3).is_err());
        for part in ["projects", "policy", "projects"] {
            peer.send(Message::text(
                serde_json::json!({"type":"changed","what":[part]}).to_string(),
            ))
            .unwrap();
        }
        assert_eq!(
            server.hints.recv_timeout(WAIT).unwrap(),
            Hint {
                projects: true,
                policy: true,
                sessions: false,
            }
        );
        assert!(server.hints.recv_timeout(FAST.burst * 3).is_err());
        for (part, expected) in [
            (
                "projects",
                Hint {
                    projects: true,
                    ..Hint::default()
                },
            ),
            (
                "policy",
                Hint {
                    policy: true,
                    ..Hint::default()
                },
            ),
            (
                "sessions",
                Hint {
                    sessions: true,
                    ..Hint::default()
                },
            ),
            ("new", Hint::ALL),
        ] {
            peer.send(Message::text(
                serde_json::json!({"type":"changed","what":[part]}).to_string(),
            ))
            .unwrap();
            assert_eq!(server.hints.recv_timeout(WAIT).unwrap(), expected);
        }
    }

    #[test]
    fn unlock_probes_the_same_socket_and_resume_still_replaces_it() {
        let server = Server::new(FAST);
        let mut peer = server.open();
        server.listener.wake("unlock");
        assert_eq!(peer.read().unwrap(), Message::text("ping"));
        peer.send(Message::text("pong")).unwrap();
        assert!(server.accept(FAST.grace * 2).is_none());
        peer.send(Message::text(r#"{"type":"changed","what":["projects"]}"#))
            .unwrap();
        assert_eq!(
            server.hints.recv_timeout(WAIT).unwrap(),
            Hint {
                projects: true,
                ..Hint::default()
            }
        );
        server.listener.wake("resume");
        assert!(peer.read().is_err());
        let _new = server.open();
    }

    #[test]
    fn unlock_replaces_a_silent_socket_even_without_a_resume_event() {
        let server = Server::new(FAST);
        let mut peer = server.open();
        server.listener.wake("unlock");
        assert_eq!(peer.read().unwrap(), Message::text("ping"));
        server.listener.wake("unlock");
        let _new = server.open();
        assert!(peer.read().is_err());
    }

    #[test]
    fn unanswered_unlock_probe_reconnects_without_backoff() {
        let server = Server::new(Timing {
            first: Duration::from_secs(5),
            ..FAST
        });
        let mut peer = server.open();
        server.listener.wake("unlock");
        assert_eq!(peer.read().unwrap(), Message::text("ping"));
        let started = Instant::now();
        let _new = server.open();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(peer.read().is_err());
    }

    #[test]
    fn unlock_shortens_the_wait_for_a_ping_already_in_flight() {
        let server = Server::new(Timing {
            ping: Duration::from_millis(120),
            grace: Duration::from_secs(5),
            first: Duration::from_secs(5),
            ..FAST
        });
        let mut peer = server.open();
        assert_eq!(peer.read().unwrap(), Message::text("ping"));
        server.listener.wake("unlock");
        let started = Instant::now();
        let _new = server.open();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(peer.read().is_err());
    }

    #[test]
    fn reconnects_after_drop_and_wake_and_stops_on_sign_out() {
        let server = Server::new(FAST);
        drop(server.open());
        let mut peer = server.open();
        server.listener.signal(Event::Wake);
        assert!(peer.read().is_err());
        let mut peer = server.open();
        server.listener.signal(Event::Stop);
        assert!(peer.read().is_err());
        assert!(server.accept(FAST.burst * 3).is_none());
    }

    #[test]
    fn changing_token_or_server_interrupts_the_old_socket() {
        let mut server = Server::new(FAST);
        let mut peer = server.open();
        let old_key = server.listener.key.clone();
        let mut cfg = Config {
            worker_url: format!("http://{}", server.port.local_addr().unwrap()),
            bearer_token: "replacement".into(),
            ..Config::default()
        };
        let notify: Notify = Arc::new(|_| {});
        server.listener.configure(&cfg, FAST, notify.clone());
        assert!(peer.read().is_err());
        assert!(!server.listener.allows(&old_key));
        assert!(server.listener.allows(&cfg.account_key()));
        server.refuse_with(401, "replacement");
        assert!(server.accept(FAST.burst * 3).is_none());
        server.listener.configure(&cfg, FAST, notify.clone());
        assert!(server.listener.allows(&cfg.account_key()));
        let next = TcpListener::bind("127.0.0.1:0").unwrap();
        next.set_nonblocking(true).unwrap();
        server.port = next;
        cfg.worker_url = format!("http://{}", server.port.local_addr().unwrap());
        server.listener.configure(&cfg, FAST, notify.clone());
        let mut peer = tungstenite::accept(server.accept(WAIT).unwrap()).unwrap();
        cfg.bearer_token.clear();
        server.listener.configure(&cfg, FAST, notify);
        assert!(peer.read().is_err());
        assert!(server.accept(FAST.burst * 3).is_none());
    }

    #[test]
    fn unanswered_ping_replaces_a_half_open_connection() {
        let server = Server::new(Timing {
            ping: Duration::from_millis(120),
            ..FAST
        });
        let mut peer = server.open();
        assert_eq!(peer.read().unwrap(), Message::text("ping"));
        peer.send(Message::text("pong")).unwrap();
        assert_eq!(peer.read().unwrap(), Message::text("ping"));
        let _new = server.open();
        assert!(peer.read().is_err());
    }

    #[test]
    fn account_status_distinguishes_revocation_from_offline_or_new_credentials() {
        let server = Server::new(FAST);
        let mut cfg = Config {
            worker_url: format!("http://{}/", server.port.local_addr().unwrap()),
            bearer_token: "clk_live_test".into(),
            ..Config::default()
        };
        let listener = Some(&server.listener);
        assert!(account_status(&cfg, listener));
        server.refuse(401);
        assert!(server.accept(FAST.burst * 3).is_none());
        assert!(!account_status(&cfg, listener));
        server.listener.signal(Event::Success);
        let _peer = server.open();
        assert!(account_status(&cfg, listener));
        server
            .listener
            .http_result(reqwest::StatusCode::UNAUTHORIZED, false, false);
        assert!(!account_status(&cfg, listener));
        cfg.bearer_token = "replacement".into();
        assert!(account_status(&cfg, listener));
        assert!(!account_status(&Config::default(), listener));
    }

    #[test]
    fn http_refusal_supersedes_a_success_queued_during_upgrade() {
        let server = Server::new(FAST);
        let stream = server.accept(WAIT).unwrap();
        assert!(stream.peek(&mut [0; 1]).unwrap() > 0);
        server
            .listener
            .http_result(reqwest::StatusCode::OK, true, false);
        server
            .listener
            .http_result(reqwest::StatusCode::UNAUTHORIZED, true, false);
        assert!(
            server.accept(FAST.burst * 4).is_none(),
            "older success resumed a rejected socket"
        );
        assert!(server.listener.state.unauthorized.load(Ordering::Acquire));
        server
            .listener
            .http_result(reqwest::StatusCode::OK, true, false);
        let _peer = server.open();
    }

    #[test]
    fn requests_that_succeeded_before_a_401_do_not_retry_the_socket() {
        let server = Server::new(FAST);
        let stream = server.accept(WAIT).unwrap();
        server.listener.signal(Event::Success);
        server.listener.signal(Event::Success);
        Server::deny(stream, 401, "clk_live_test");
        assert!(server.accept(FAST.burst * 3).is_none());
        server.listener.signal(Event::Success);
        let _peer = server.open();
    }

    #[test]
    fn unauthorized_pauses_only_the_socket_until_http_recovers() {
        let server = Server::new(FAST);
        server.refuse(401);
        assert!(server.accept(FAST.hourly + FAST.burst).is_none());
        assert!(server.listener.allows(&server.listener.key));
        server.listener.signal(Event::Wake);
        assert!(server.accept(FAST.burst * 2).is_none());
        server.listener.signal(Event::Success);
        let mut peer = server.open();
        server
            .listener
            .http_result(reqwest::StatusCode::UNAUTHORIZED, false, false);
        assert!(peer.read().is_err());
        assert!(server.accept(FAST.burst * 3).is_none());
        server.listener.signal(Event::Success);
        let _peer = server.open();
    }

    #[test]
    fn only_an_independent_http_success_while_down_resets_backoff() {
        let (events, rx) = mpsc::channel();
        let listener = Listener {
            key: "test".into(),
            state: Arc::default(),
            events,
        };
        let ok = reqwest::StatusCode::OK;
        listener.state.connected.store(true, Ordering::Release);
        listener.http_result(ok, true, false);
        listener.state.connected.store(false, Ordering::Release);
        listener.http_result(ok, false, false);
        listener.http_result(ok, true, true);
        assert!(rx.try_recv().is_err());
        listener.http_result(ok, true, false);
        assert!(matches!(rx.try_recv(), Ok(Event::Success)));
    }

    #[test]
    fn slow_upgrade_survives_multiple_read_timeouts() {
        let server = Server::new(Timing {
            io: Duration::from_millis(40),
            ..FAST
        });
        let stream = server.accept(WAIT).unwrap();
        thread::sleep(Duration::from_millis(180));
        let _peer = tungstenite::accept(stream).unwrap();
        assert_eq!(server.hints.recv_timeout(WAIT).unwrap(), Hint::ALL);
        assert!(server.accept(FAST.burst * 2).is_none());
    }

    #[test]
    fn approval_retries_after_http_success() {
        let server = Server::new(Timing {
            hourly: Duration::from_secs(60),
            ..FAST
        });
        server.refuse(403);
        assert!(server.accept(FAST.burst * 3).is_none());
        server.listener.signal(Event::Success);
        let _peer = server.open();
    }

    #[test]
    fn unsupported_servers_wait_an_hour_even_after_http_success() {
        for status in [404, 426] {
            let server = Server::new(FAST);
            server.refuse(status);
            server.listener.signal(Event::Success);
            assert!(server.accept(FAST.hourly / 2).is_none());
            let _peer = server.open();
        }
    }
}
