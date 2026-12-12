//! Tests for the embedding API: live progress reports, stopping a client, server events and
//! server shutdown, client options (TCP multi-connection, UDP packet size).

use std::sync::atomic::Ordering;
use std::time::Duration;

use btest_rs::bandwidth::BandwidthState;
use btest_rs::client::{self, ClientOptions};
use btest_rs::progress::{self, IntervalReport};
use btest_rs::protocol::{CMD_DIR_BOTH, CMD_DIR_TX};
use btest_rs::server::{self, ServerEvent, ServerHooks};
use tokio::sync::{mpsc, watch};

const BASE_PORT: u16 = 15500;

struct TestServer {
    events: mpsc::UnboundedReceiver<ServerEvent>,
    shutdown: watch::Sender<bool>,
    handle: tokio::task::JoinHandle<btest_rs::protocol::Result<()>>,
}

async fn start_server(port: u16, auth: Option<(&str, &str)>) -> TestServer {
    let (ev_tx, events) = mpsc::unbounded_channel();
    let (shutdown, shutdown_rx) = watch::channel(false);
    let (user, pass) = match auth {
        Some((u, p)) => (Some(u.to_string()), Some(p.to_string())),
        None => (None, None),
    };
    let handle = tokio::spawn(server::run_server_with_hooks(
        port,
        user,
        pass,
        false,
        Some("127.0.0.1".into()),
        None,
        ServerHooks {
            events: Some(ev_tx),
            shutdown: Some(shutdown_rx),
        },
    ));
    let mut srv = TestServer {
        events,
        shutdown,
        handle,
    };
    match tokio::time::timeout(Duration::from_secs(2), srv.events.recv()).await {
        Ok(Some(ServerEvent::Listening { addr })) => assert_eq!(addr.port(), port),
        other => panic!("expected Listening event, got {:?}", other),
    }
    srv
}

fn drain(rx: &mut mpsc::UnboundedReceiver<IntervalReport>) -> Vec<IntervalReport> {
    let mut v = Vec::new();
    while let Ok(r) = rx.try_recv() {
        v.push(r);
    }
    v
}

#[tokio::test]
async fn client_until_stops_after_duration_and_reports_progress() {
    let port = BASE_PORT;
    let mut srv = start_server(port, Some(("btest", "secret"))).await;

    let mut opts = ClientOptions::new("127.0.0.1", port, CMD_DIR_BOTH, false);
    opts.auth_user = Some("btest".into());
    opts.auth_pass = Some("secret".into());
    assert!(
        !format!("{:?}", opts).contains("secret"),
        "password must not be in Debug output"
    );

    let state = BandwidthState::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let reporter = progress::spawn_reporter(state.clone(), Duration::from_millis(250), tx);
    let started = std::time::Instant::now();
    client::run_client_until(
        &opts,
        state.clone(),
        tokio::time::sleep(Duration::from_secs(2)),
    )
    .await
    .expect("client run");
    let took = started.elapsed();
    assert!(
        took >= Duration::from_secs(2) && took < Duration::from_secs(4),
        "took {:?}",
        took
    );
    assert!(!state.running.load(Ordering::SeqCst));

    tokio::time::timeout(Duration::from_secs(2), reporter)
        .await
        .unwrap()
        .unwrap();
    let reports = drain(&mut rx);
    assert!(
        reports.len() >= 6,
        "expected ~8 reports at 250 ms, got {}",
        reports.len()
    );
    assert!(reports.last().unwrap().last, "final report must be flagged");
    let rx_total: u64 = reports.iter().map(|r| r.rx_bytes).sum();
    let tx_total: u64 = reports.iter().map(|r| r.tx_bytes).sum();
    assert!(
        rx_total > 0 && tx_total > 0,
        "rx {} tx {}",
        rx_total,
        tx_total
    );
    // Reports add up to (at least) what the status loops recorded.
    let (sum_tx, sum_rx, _, _) = state.summary();
    assert!(rx_total >= sum_rx && tx_total >= sum_tx);

    // Server side: one TestStarted with the session state, then TestFinished with the totals.
    let mut saw_start = false;
    let mut finished = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while finished.is_none() {
        match tokio::time::timeout_at(deadline, srv.events.recv()).await {
            Ok(Some(ServerEvent::TestStarted { udp, direction, .. })) => {
                assert!(!udp);
                assert_eq!(direction, CMD_DIR_BOTH);
                saw_start = true;
            }
            Ok(Some(ServerEvent::TestFinished {
                rx_bytes, tx_bytes, ..
            })) => finished = Some((tx_bytes, rx_bytes)),
            Ok(Some(_)) => {}
            other => panic!("server events ended early: {:?}", other),
        }
    }
    assert!(saw_start);
    let (srv_tx, srv_rx) = finished.unwrap();
    assert!(srv_tx > 0, "BOTH mode server TX total must be recorded");
    assert!(srv_rx > 0);

    srv.shutdown.send(true).unwrap();
    let r = tokio::time::timeout(Duration::from_secs(3), srv.handle).await;
    assert!(
        matches!(r, Ok(Ok(Ok(())))),
        "server must return Ok after shutdown"
    );
}

#[tokio::test]
async fn server_shutdown_ends_running_test() {
    let port = BASE_PORT + 1;
    let mut srv = start_server(port, None).await;

    let opts = ClientOptions::new("127.0.0.1", port, CMD_DIR_TX, false);
    let state = BandwidthState::new();
    let client = tokio::spawn({
        let state = state.clone();
        // No stop condition: the client only ends because the server goes away.
        async move { client::run_client_until(&opts, state, std::future::pending()).await }
    });

    // Wait for the session, follow its live state with a reporter.
    let session = loop {
        match tokio::time::timeout(Duration::from_secs(3), srv.events.recv()).await {
            Ok(Some(ServerEvent::TestStarted { state, .. })) => break state,
            Ok(Some(_)) => {}
            other => panic!("no TestStarted: {:?}", other),
        }
    };
    let (tx, mut rx) = mpsc::unbounded_channel();
    progress::spawn_reporter(session.clone(), Duration::from_millis(200), tx);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let srv_tx: u64 = drain(&mut rx).iter().map(|r| r.tx_bytes).sum();
    assert!(srv_tx > 0, "server session reports must show TX");

    srv.shutdown.send(true).unwrap();
    let r = tokio::time::timeout(Duration::from_secs(4), srv.handle).await;
    assert!(matches!(r, Ok(Ok(Ok(())))), "server must stop");
    assert!(
        !session.running.load(Ordering::SeqCst),
        "session must be stopped"
    );
    // The client sees the connection end and finishes on its own.
    let r = tokio::time::timeout(Duration::from_secs(8), client).await;
    assert!(r.is_ok(), "client must finish after server shutdown");
    // Port is free again.
    let again = start_server(port, None).await;
    again.shutdown.send(true).unwrap();
}

#[tokio::test]
async fn server_reports_auth_failure_as_client_error() {
    let port = BASE_PORT + 2;
    let mut srv = start_server(port, Some(("btest", "right"))).await;
    let mut opts = ClientOptions::new("127.0.0.1", port, CMD_DIR_TX, false);
    opts.auth_user = Some("btest".into());
    opts.auth_pass = Some("wrong".into());
    let r = client::run_client_with_options(&opts, BandwidthState::new()).await;
    assert!(r.is_err(), "wrong password must fail");
    loop {
        match tokio::time::timeout(Duration::from_secs(3), srv.events.recv()).await {
            Ok(Some(ServerEvent::ClientError { error, .. })) => {
                assert!(error.to_lowercase().contains("auth"), "{}", error);
                break;
            }
            Ok(Some(ServerEvent::TestStarted { .. })) => panic!("test must not start"),
            Ok(Some(_)) => {}
            other => panic!("no ClientError: {:?}", other),
        }
    }
    srv.shutdown.send(true).unwrap();
}

#[tokio::test]
async fn tcp_multi_connection_client() {
    let port = BASE_PORT + 3;
    let mut srv = start_server(port, Some(("btest", "secret"))).await;
    let mut opts = ClientOptions::new("127.0.0.1", port, CMD_DIR_TX, false);
    opts.auth_user = Some("btest".into());
    opts.auth_pass = Some("secret".into());
    opts.tcp_connections = 4;
    let state = BandwidthState::new();
    client::run_client_until(
        &opts,
        state.clone(),
        tokio::time::sleep(Duration::from_millis(2500)),
    )
    .await
    .expect("multi-connection client");
    let (_, rx, _, _) = state.summary();
    assert!(rx > 0, "expected data over 4 connections");
    loop {
        match tokio::time::timeout(Duration::from_secs(3), srv.events.recv()).await {
            Ok(Some(ServerEvent::TestStarted { tcp_conn_count, .. })) => {
                assert_eq!(tcp_conn_count, 4);
                break;
            }
            Ok(Some(_)) => {}
            other => panic!("no TestStarted: {:?}", other),
        }
    }
    srv.shutdown.send(true).unwrap();
}

#[tokio::test]
async fn udp_custom_packet_size() {
    let port = BASE_PORT + 4;
    let mut srv = start_server(port, None).await;
    let mut opts = ClientOptions::new("127.0.0.1", port, CMD_DIR_TX, true);
    opts.tx_size = Some(1000);
    opts.rx_speed = 8_000_000; // 8 Mbit/s = 1000 packets/s of 1000 bytes
    let state = BandwidthState::new();
    client::run_client_until(
        &opts,
        state.clone(),
        tokio::time::sleep(Duration::from_millis(2500)),
    )
    .await
    .expect("udp client");
    let live = progress::LiveTotals::read(&state);
    assert!(live.rx_packets > 100, "packets {}", live.rx_packets);
    let avg = live.rx_bytes / live.rx_packets;
    assert!((990..=1010).contains(&avg), "average packet {} bytes", avg);
    srv.shutdown.send(true).unwrap();
    let _ = srv.events.recv().await;
}
