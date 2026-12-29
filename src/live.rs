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
    hourly: Duration,
    first: Duration,
}

const TIMING: Timing = Timing {
    io: Duration::from_secs(1),
    burst: Duration::from_millis(300),
    ping: Duration::from_secs(60),
    grace: Duration::from_secs(15),
    hourly: Duration::from_secs(3600),
    first: Duration::from_secs(1),
};

enum Event {
    Wake,
    Success,
    Stop,
}

#[derive(Default)]
struct State {
    socket: Mutex<Option<TcpStream>>,
    stopped: AtomicBool,
    connected: AtomicBool,
    http_ok: AtomicBool,
}

struct Listener {
    key: String,
    state: Arc<State>,
    events: mpsc::Sender<Event>,
}

impl Listener {
    fn configure(&mut self, config: &Config, timing: Timing, notify: Notify) {
        if self.key != crate::working_hours::account_key(config) {
            self.signal(Event::Stop);
            *self = listen(config, timing, notify);
        }
    }

    fn allows(&self, key: &str) -> bool {
        self.key == key && !self.state.stopped.load(Ordering::Acquire)
    }

    fn signal(&self, event: Event) {
        if matches!(event, Event::Stop) {
            self.state.stopped.store(true, Ordering::Release);
        }
        let interrupt = !matches!(event, Event::Success);
        let _ = self.events.send(event);
        if interrupt {
            if let Some(socket) = self.state.socket.lock().unwrap().as_ref() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }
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

pub fn resume() {
    if let Some((_, listener)) = DESKTOP.lock().unwrap().as_ref() {
        listener.signal(Event::Wake);
    }
}

pub fn connected() -> bool {
    DESKTOP
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|(_, listener)| listener.state.connected.load(Ordering::Acquire))
}

pub fn send(cfg: &Config, request: RequestBuilder) -> Result<Response, Box<dyn std::error::Error>> {
    let key = crate::working_hours::account_key(cfg);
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
    let response = request.bearer_auth(&cfg.bearer_token).send()?;
    if let Some((_, listener)) = DESKTOP.lock().unwrap().as_ref() {
        if listener.key == key {
            if response.status() == 401 {
                listener.signal(Event::Stop);
            } else if response.status().is_success() {
                if listener.state.connected.load(Ordering::Acquire) {
                    listener.state.http_ok.store(true, Ordering::Release);
                } else {
                    listener.signal(Event::Success);
                }
            }
        }
    }
    Ok(response)
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Hint {
    projects: bool,
    policy: bool,
}

impl Hint {
    const ALL: Self = Self {
        projects: true,
        policy: true,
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
                "sessions" => (),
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
        key: crate::working_hours::account_key(cfg),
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
        state.socket.lock().unwrap().take();
        if status == Some(401) {
            state.stopped.store(true, Ordering::Release);
            return;
        }
        if state.http_ok.swap(false, Ordering::AcqRel)
            || opened.is_some_and(|at: Instant| at.elapsed() >= Duration::from_secs(60))
        {
            backoff = None;
        }
        let hourly = matches!(status, Some(403 | 404 | 426));
        let delay = if hourly {
            timing.hourly
        } else {
            let jitter = || timing.first * (1 + (uuid::Uuid::new_v4().as_u128() % 10) as u32);
            let delay = backoff.unwrap_or_else(jitter);
            backoff = Some((delay * 2).min(Duration::from_secs(60)));
            delay
        };
        let until = Instant::now() + delay;
        loop {
            match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(_) | Ok(Event::Stop) => return,
                Ok(Event::Wake) if !hourly => break,
                Ok(Event::Success) => {
                    backoff = None;
                    if status == Some(403) {
                        break;
                    }
                }
                Ok(Event::Wake) => (),
            }
        }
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
            TcpStream::connect_timeout(&addr, timing.io).ok()
        })
        .ok_or("server unreachable")?;
    tcp.set_write_timeout(Some(timing.io))?;
    tcp.set_read_timeout(Some(timing.io))?;
    *state.socket.lock().unwrap() = Some(tcp.try_clone()?);
    if state.stopped.load(Ordering::Acquire) {
        return Ok(None);
    }
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(65536))
        .max_frame_size(Some(65536));
    // On Windows a cloned handle does not share changes to the read timeout.
    let (mut socket, _) =
        match tungstenite::client_tls_with_config(request, &tcp, Some(config), None) {
            Ok(pair) => pair,
            Err(HandshakeError::Failure(Error::Http(response))) => {
                return Ok(Some(response.status().as_u16()))
            }
            Err(_) => return Ok(None),
        };
    *opened = Some(Instant::now());
    state.connected.store(true, Ordering::Release);
    let mut pending = Hint::ALL;
    let mut due = Instant::now() + timing.burst;
    let mut ping = Instant::now() + timing.ping;
    let mut waiting = false;
    while !state.stopped.load(Ordering::Acquire) {
        let now = Instant::now();
        if pending != Hint::default() && now >= due {
            notify(std::mem::take(&mut pending));
        }
        if now >= ping {
            if waiting {
                break;
            }
            socket.send(Message::text("ping"))?;
            waiting = true;
            ping = now + timing.grace;
        }
        let deadline = if pending == Hint::default() {
            ping
        } else {
            ping.min(due)
        };
        let timeout = deadline
            .saturating_duration_since(now)
            .clamp(Duration::from_millis(1), timing.io);
        tcp.set_read_timeout(Some(timeout))?;
        let hint = match socket.read() {
            Ok(Message::Text(text)) if text == "pong" => {
                if waiting {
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
    }
    if pending != Hint::default() && !state.stopped.load(Ordering::Acquire) {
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
            let mut stream = self.accept(WAIT).unwrap();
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
    fn bursts_merge_and_session_only_and_pong_are_silent() {
        let server = Server::new(FAST);
        let mut peer = server.open();
        for msg in ["pong", r#"{"type":"changed","what":["sessions"]}"#] {
            peer.send(Message::text(msg)).unwrap();
        }
        assert!(server.hints.recv_timeout(FAST.burst * 3).is_err());
        for part in ["projects", "policy", "projects"] {
            peer.send(Message::text(
                serde_json::json!({"type":"changed","what":[part]}).to_string(),
            ))
            .unwrap();
        }
        assert_eq!(server.hints.recv_timeout(WAIT).unwrap(), Hint::ALL);
        assert!(server.hints.recv_timeout(FAST.burst * 3).is_err());
        for (part, expected) in [
            (
                "projects",
                Hint {
                    projects: true,
                    policy: false,
                },
            ),
            (
                "policy",
                Hint {
                    projects: false,
                    policy: true,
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
        assert!(server
            .listener
            .allows(&crate::working_hours::account_key(&cfg)));
        server.refuse_with(401, "replacement");
        assert!(server.accept(FAST.burst * 3).is_none());
        server.listener.configure(&cfg, FAST, notify.clone());
        assert!(!server
            .listener
            .allows(&crate::working_hours::account_key(&cfg)));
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
    fn revoked_token_never_reconnects() {
        let server = Server::new(FAST);
        server.refuse(401);
        server.listener.signal(Event::Success);
        assert!(server.accept(FAST.hourly + FAST.burst).is_none());
        assert!(server.listener.state.stopped.load(Ordering::Acquire));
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
