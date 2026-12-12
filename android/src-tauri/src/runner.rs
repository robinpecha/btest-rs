//! Running tests with the btest-rs library: the client test (phone → router) and server mode
//! (router → phone). Progress goes to the UI as `btest://sample` events, state changes as
//! `btest://client` and `btest://server` events; finished tests are saved to the history.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use btest_rs::bandwidth::BandwidthState;
use btest_rs::client::{self, ClientOptions};
use btest_rs::progress::{self, IntervalReport};
use btest_rs::protocol::{CMD_DIR_BOTH, CMD_DIR_RX, CMD_DIR_TX};
use btest_rs::server::{self, ServerEvent, ServerHooks};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, watch, Notify};

use crate::model::{
    summarize, Direction, Mode, Proto, Record, RecordHead, Sample, ServerAuth, TestSettings,
};
use crate::{native, AppState};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Default)]
pub struct Runs {
    seq: AtomicU64,
    client: Mutex<Option<ClientRun>>,
    server: Mutex<Option<ServerRun>>,
}

struct ClientRun {
    id: u64,
    stop: Arc<Notify>,
}

struct ServerRun {
    shutdown: watch::Sender<bool>,
    info: ServerInfo,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SampleEvent<'a> {
    run: u64,
    mode: Mode,
    sample: &'a Sample,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ClientEvent {
    run: u64,
    /// "running", "done" or "error"
    phase: &'static str,
    error: Option<String>,
    record: Option<RecordHead>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub running: bool,
    pub port: u16,
    pub auth: ServerAuth,
    pub user: String,
    pub addresses: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ServerUiEvent {
    /// "listening", "stopped", "session", "finished", "error"
    kind: &'static str,
    run: Option<u64>,
    peer: Option<String>,
    proto: Option<Proto>,
    direction: Option<Direction>,
    error: Option<String>,
    record: Option<RecordHead>,
}

impl ServerUiEvent {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            run: None,
            peer: None,
            proto: None,
            direction: None,
            error: None,
            record: None,
        }
    }
}

fn to_sample(r: &IntervalReport) -> Sample {
    Sample {
        t: r.elapsed.as_secs_f64(),
        dt: r.period.as_secs_f64(),
        rx: r.rx_bps() / 1e6,
        tx: r.tx_bps() / 1e6,
        rx_bytes: r.rx_bytes,
        tx_bytes: r.tx_bytes,
        rx_packets: r.rx_packets,
        lost: r.lost_packets,
        local_cpu: r.local_cpu,
        remote_cpu: r.remote_cpu,
    }
}

/// Forwards reports to the UI and collects them; ends when the reporter ends.
fn collect(
    app: AppHandle,
    run: u64,
    mode: Mode,
    mut rx: mpsc::UnboundedReceiver<IntervalReport>,
) -> tauri::async_runtime::JoinHandle<Vec<Sample>> {
    tauri::async_runtime::spawn(async move {
        let mut samples = Vec::new();
        while let Some(r) = rx.recv().await {
            let s = to_sample(&r);
            // The final report of a test that ended exactly on a period boundary can be empty.
            if r.last && s.dt < 0.05 && s.rx_bytes == 0 && s.tx_bytes == 0 {
                continue;
            }
            let _ = app.emit(
                "btest://sample",
                SampleEvent {
                    run,
                    mode,
                    sample: &s,
                },
            );
            samples.push(s);
        }
        samples
    })
}

fn friendly_error(e: &btest_rs::protocol::BtestError) -> String {
    let s = e.to_string();
    if s.contains("Connection refused") {
        "Connection refused — is the btest server enabled on the router (/tool bandwidth-server)?"
            .into()
    } else if s.contains("timed out") || s.contains("No route") || s.contains("unreachable") {
        format!("Router not reachable: {s}")
    } else if matches!(e, btest_rs::protocol::BtestError::AuthFailed) {
        "Authentication failed — check user and password".into()
    } else {
        s
    }
}

fn mbit(v: f64) -> String {
    if v >= 100.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// One-line result for the widget, e.g. "↓ 94.1  ↑ 12.0 Mbit/s".
pub fn result_line(head: &RecordHead) -> String {
    let mut parts = Vec::new();
    if let Some(rx) = &head.summary.rx {
        parts.push(format!("↓ {}", mbit(rx.avg)));
    }
    if let Some(tx) = &head.summary.tx {
        parts.push(format!("↑ {}", mbit(tx.avg)));
    }
    let mut line = format!("{} Mbit/s", parts.join("  "));
    if let Some(loss) = head.summary.loss_pct {
        line.push_str(&format!("  loss {loss:.1}%"));
    }
    line
}

pub async fn start_client(
    app: AppHandle,
    profile_id: String,
    settings: TestSettings,
) -> Result<u64, String> {
    let state = app.state::<AppState>();
    let settings = settings.sanitized();
    let profile = state
        .store
        .profiles()
        .into_iter()
        .find(|p| p.id == profile_id)
        .ok_or("Profile not found")?;
    let password = match &profile.secret {
        Some(blob) => Some(native::decrypt(blob)?),
        None => None,
    };

    let run = state.runs.seq.fetch_add(1, Ordering::Relaxed) + 1;
    let stop = Arc::new(Notify::new());
    {
        let mut guard = state.runs.client.lock().unwrap();
        if guard.is_some() {
            return Err("A test is already running".into());
        }
        *guard = Some(ClientRun {
            id: run,
            stop: stop.clone(),
        });
    }

    // Remember the choice for the next start and for the quick-test tile.
    let mut s = state.store.settings();
    s.last_profile = Some(profile.id.clone());
    s.test = settings.clone();
    let _ = state.store.save_settings(&s);

    let direction = match settings.direction {
        Direction::Down => CMD_DIR_TX,
        Direction::Up => CMD_DIR_RX,
        Direction::Both => CMD_DIR_BOTH,
    };
    let udp = settings.proto == Proto::Udp;
    let mut opts = ClientOptions::new(profile.host.trim(), profile.port, direction, udp);
    let rate = (settings.rate_mbps * 1e6).round().min(u32::MAX as f64) as u32;
    if settings.direction.has_tx() {
        opts.tx_speed = rate;
    }
    if settings.direction.has_rx() {
        opts.rx_speed = rate;
    }
    if !profile.user.is_empty() {
        opts.auth_user = Some(profile.user.clone());
        opts.auth_pass = Some(password.unwrap_or_default());
    }
    if udp && settings.packet_size > 0 {
        opts.tx_size = Some(settings.packet_size);
    }
    if !udp {
        opts.tcp_connections = settings.connections;
    }

    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let started_ms = now_ms();
        native::keep_screen_on(true);
        let _ = app2.emit(
            "btest://client",
            ClientEvent {
                run,
                phase: "running",
                error: None,
                record: None,
            },
        );
        let bstate = BandwidthState::new();
        let (tx, rx) = mpsc::unbounded_channel();
        let reporter = progress::spawn_reporter(
            bstate.clone(),
            Duration::from_millis(settings.interval_ms as u64),
            tx,
        );
        let collector = collect(app2.clone(), run, Mode::Client, rx);

        let reason: Arc<Mutex<&'static str>> = Arc::new(Mutex::new("peer"));
        let reason2 = reason.clone();
        let duration = settings.duration_s;
        let stop_fut = async move {
            let why = if duration > 0 {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(duration as u64)) => "duration",
                    _ = stop.notified() => "user",
                }
            } else {
                stop.notified().await;
                "user"
            };
            *reason2.lock().unwrap() = why;
        };
        let result = client::run_client_until(&opts, bstate.clone(), stop_fut).await;
        bstate.running.store(false, Ordering::SeqCst);
        let _ = reporter.await;
        let samples = collector.await.unwrap_or_default();
        native::keep_screen_on(false);

        let state = app2.state::<AppState>();
        state.runs.client.lock().unwrap().take();

        let moved: u64 = samples.iter().map(|s| s.rx_bytes + s.tx_bytes).sum();
        let (ended_by, error) = match &result {
            Ok(()) => (*reason.lock().unwrap(), None),
            Err(e) => ("error", Some(friendly_error(e))),
        };
        if error.is_some() && moved == 0 {
            // Nothing measured (connect or auth failed): report, but keep the history clean.
            let _ = app2.emit(
                "btest://client",
                ClientEvent {
                    run,
                    phase: "error",
                    error,
                    record: None,
                },
            );
            return;
        }
        let summary = summarize(
            &samples,
            &settings,
            settings.direction.has_rx(),
            settings.direction.has_tx(),
        );
        let record = Record {
            id: format!("{started_ms}-c{run}"),
            started_ms,
            mode: Mode::Client,
            name: profile.name.clone(),
            host: profile.host.clone(),
            port: profile.port,
            settings: settings.clone(),
            samples,
            summary,
            ended_by: ended_by.to_string(),
            error: error.clone(),
        };
        let head = RecordHead::from(&record);
        let save_err = state.store.save_record(&record).err();
        native::update_widget(
            &profile.name,
            &result_line(&head),
            &format!(
                "{} {} · {:.0} s",
                crate::csv::proto_str(settings.proto).to_uppercase(),
                crate::csv::dir_str(settings.direction),
                head.summary.duration_s
            ),
        );
        let _ = app2.emit(
            "btest://client",
            ClientEvent {
                run,
                phase: if error.is_some() { "error" } else { "done" },
                error: error.or(save_err),
                record: Some(head),
            },
        );
    });
    Ok(run)
}

pub fn stop_client(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    let guard = state.runs.client.lock().unwrap();
    match guard.as_ref() {
        Some(r) => {
            r.stop.notify_one();
            true
        }
        None => false,
    }
}

pub fn client_running(app: &AppHandle) -> Option<u64> {
    let state = app.state::<AppState>();
    let guard = state.runs.client.lock().unwrap();
    guard.as_ref().map(|r| r.id)
}

pub fn local_addresses() -> Vec<String> {
    let mut v: Vec<String> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.ip() {
            std::net::IpAddr::V4(a) if !a.is_link_local() => Some(a.to_string()),
            _ => None,
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

pub fn server_info(app: &AppHandle) -> ServerInfo {
    let state = app.state::<AppState>();
    if let Some(r) = state.runs.server.lock().unwrap().as_ref() {
        let mut info = r.info.clone();
        info.addresses = local_addresses();
        return info;
    }
    let s = state.store.settings().server;
    ServerInfo {
        running: false,
        port: s.port,
        auth: s.auth,
        user: s.user,
        addresses: local_addresses(),
    }
}

struct Session {
    run: u64,
    started_ms: u64,
    settings: TestSettings,
    collector: tauri::async_runtime::JoinHandle<Vec<Sample>>,
}

pub async fn start_server(
    app: AppHandle,
    port: u16,
    auth: ServerAuth,
    user: String,
    password: Option<String>,
) -> Result<ServerInfo, String> {
    let state = app.state::<AppState>();
    if state.runs.server.lock().unwrap().is_some() {
        return Err("Server is already running".into());
    }
    let mut settings = state.store.settings();
    // A new password replaces the stored (encrypted) one; otherwise use the stored one.
    let password = match password.filter(|p| !p.is_empty()) {
        Some(p) => {
            if let Ok(blob) = native::encrypt(&p) {
                settings.server.secret = Some(blob);
            }
            Some(p)
        }
        None => match &settings.server.secret {
            Some(blob) => Some(native::decrypt(blob)?),
            None => None,
        },
    };
    let user = user.trim().to_string();
    let (auth_user, auth_pass) = match auth {
        ServerAuth::None => (None, None),
        _ => {
            if user.is_empty() || password.is_none() {
                return Err("Authentication needs a user and a password".into());
            }
            (Some(user.clone()), password)
        }
    };
    settings.server.port = port;
    settings.server.auth = auth;
    settings.server.user = user.clone();
    let _ = state.store.save_settings(&settings);
    let interval = Duration::from_millis(settings.test.sanitized().interval_ms as u64);

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let mut server_task = tauri::async_runtime::spawn(server::run_server_with_hooks(
        port,
        auth_user,
        auth_pass,
        auth == ServerAuth::Ecsrp5,
        Some("0.0.0.0".into()),
        None,
        ServerHooks {
            events: Some(ev_tx),
            shutdown: Some(shutdown_rx),
        },
    ));

    // Wait until the listener is bound (or binding failed).
    let first = tokio::select! {
        ev = ev_rx.recv() => ev,
        r = &mut server_task => {
            let msg = match r {
                Ok(Err(e)) => e.to_string(),
                Ok(Ok(())) => "server stopped".into(),
                Err(e) => e.to_string(),
            };
            return Err(format!("Cannot listen on port {port}: {msg}"));
        }
        _ = tokio::time::sleep(Duration::from_secs(3)) => None,
    };
    if !matches!(first, Some(ServerEvent::Listening { .. })) {
        let _ = shutdown_tx.send(true);
        return Err(format!("Cannot listen on port {port}"));
    }

    let info = ServerInfo {
        running: true,
        port,
        auth,
        user,
        addresses: local_addresses(),
    };
    *state.runs.server.lock().unwrap() = Some(ServerRun {
        shutdown: shutdown_tx,
        info: info.clone(),
    });
    native::keep_screen_on(true);
    let _ = app.emit("btest://server", ServerUiEvent::new("listening"));

    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut sessions: HashMap<SocketAddr, Session> = HashMap::new();
        while let Some(ev) = ev_rx.recv().await {
            match ev {
                ServerEvent::Listening { .. } => {}
                ServerEvent::TestStarted {
                    peer,
                    udp,
                    direction,
                    state: bstate,
                    ..
                } => {
                    let st = app2.state::<AppState>();
                    let run = st.runs.seq.fetch_add(1, Ordering::Relaxed) + 1;
                    let dir = match direction {
                        CMD_DIR_TX => Direction::Up, // phone sends
                        CMD_DIR_RX => Direction::Down,
                        _ => Direction::Both,
                    };
                    let settings = TestSettings {
                        proto: if udp { Proto::Udp } else { Proto::Tcp },
                        direction: dir,
                        duration_s: 0,
                        interval_ms: interval.as_millis() as u32,
                        ..TestSettings::default()
                    };
                    let (tx, rx) = mpsc::unbounded_channel();
                    progress::spawn_reporter(bstate, interval, tx);
                    let collector = collect(app2.clone(), run, Mode::Server, rx);
                    let mut ev = ServerUiEvent::new("session");
                    ev.run = Some(run);
                    ev.peer = Some(peer.to_string());
                    ev.proto = Some(settings.proto);
                    ev.direction = Some(dir);
                    let _ = app2.emit("btest://server", ev);
                    sessions.insert(
                        peer,
                        Session {
                            run,
                            started_ms: now_ms(),
                            settings,
                            collector,
                        },
                    );
                }
                ServerEvent::TestFinished { peer, error, .. } => {
                    let Some(sess) = sessions.remove(&peer) else {
                        continue;
                    };
                    let samples = sess.collector.await.unwrap_or_default();
                    let summary = summarize(
                        &samples,
                        &sess.settings,
                        sess.settings.direction.has_rx(),
                        sess.settings.direction.has_tx(),
                    );
                    let record = Record {
                        id: format!("{}-s{}", sess.started_ms, sess.run),
                        started_ms: sess.started_ms,
                        mode: Mode::Server,
                        name: "Server mode".into(),
                        host: peer.ip().to_string(),
                        port: peer.port(),
                        settings: sess.settings,
                        samples,
                        summary,
                        ended_by: if error.is_some() { "error" } else { "peer" }.into(),
                        error: error.clone(),
                    };
                    let st = app2.state::<AppState>();
                    let _ = st.store.save_record(&record);
                    let head = RecordHead::from(&record);
                    native::update_widget(
                        "Server mode",
                        &result_line(&head),
                        &format!("from {}", peer.ip()),
                    );
                    let mut ev = ServerUiEvent::new("finished");
                    ev.run = Some(sess.run);
                    ev.peer = Some(peer.to_string());
                    ev.error = error;
                    ev.record = Some(head);
                    let _ = app2.emit("btest://server", ev);
                }
                ServerEvent::ClientError { peer, error } => {
                    let mut ev = ServerUiEvent::new("error");
                    ev.peer = Some(peer.to_string());
                    ev.error = Some(error);
                    let _ = app2.emit("btest://server", ev);
                }
            }
        }
        // Event channel closed: the server has stopped.
        let _ = server_task.await;
        app2.state::<AppState>().runs.server.lock().unwrap().take();
        native::keep_screen_on(false);
        let _ = app2.emit("btest://server", ServerUiEvent::new("stopped"));
    });
    Ok(info)
}

pub fn stop_server(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    let guard = state.runs.server.lock().unwrap();
    match guard.as_ref() {
        Some(r) => {
            let _ = r.shutdown.send(true);
            true
        }
        None => false,
    }
}
