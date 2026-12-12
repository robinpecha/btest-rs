use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};

use crate::auth;
use crate::bandwidth::{self, BandwidthState};
use crate::protocol::*;

/// Everything needed to run a client test. [`run_client`] is a shorthand for the common case; this
/// struct also exposes the packet size and the number of TCP connections.
#[derive(Clone)]
pub struct ClientOptions {
    pub host: String,
    pub port: u16,
    /// Direction from the server's perspective: `CMD_DIR_TX` = download, `CMD_DIR_RX` = upload,
    /// `CMD_DIR_BOTH` = both.
    pub direction: u8,
    pub use_udp: bool,
    /// Local (upload) speed limit in bits/s, 0 = unlimited.
    pub tx_speed: u32,
    /// Remote (download) speed limit in bits/s, 0 = unlimited.
    pub rx_speed: u32,
    pub auth_user: Option<String>,
    pub auth_pass: Option<String>,
    pub nat_mode: bool,
    /// Bytes per packet/write; `None` = protocol default (TCP 32768, UDP 1500).
    pub tx_size: Option<u16>,
    /// Number of parallel TCP connections (MikroTik `connection-count`); 0 or 1 = single connection.
    /// Ignored for UDP.
    pub tcp_connections: u8,
}

impl ClientOptions {
    pub fn new(host: impl Into<String>, port: u16, direction: u8, use_udp: bool) -> Self {
        Self {
            host: host.into(),
            port,
            direction,
            use_udp,
            tx_speed: 0,
            rx_speed: 0,
            auth_user: None,
            auth_pass: None,
            nat_mode: false,
            tx_size: None,
            tcp_connections: 1,
        }
    }
}

// Manual impl so that the password never ends up in logs.
impl std::fmt::Debug for ClientOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientOptions")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("direction", &self.direction)
            .field("use_udp", &self.use_udp)
            .field("tx_speed", &self.tx_speed)
            .field("rx_speed", &self.rx_speed)
            .field("auth_user", &self.auth_user)
            .field("auth_pass", &self.auth_pass.as_ref().map(|_| "***"))
            .field("nat_mode", &self.nat_mode)
            .field("tx_size", &self.tx_size)
            .field("tcp_connections", &self.tcp_connections)
            .finish()
    }
}

pub async fn run_client(
    host: &str,
    port: u16,
    direction: u8,
    use_udp: bool,
    tx_speed: u32,
    rx_speed: u32,
    auth_user: Option<String>,
    auth_pass: Option<String>,
    nat_mode: bool,
    shared_state: Arc<BandwidthState>,
) -> Result<()> {
    let opts = ClientOptions {
        tx_speed,
        rx_speed,
        auth_user,
        auth_pass,
        nat_mode,
        ..ClientOptions::new(host, port, direction, use_udp)
    };
    run_client_with_options(&opts, shared_state).await
}

/// Runs a client test until `stop` resolves, the peer disconnects or an error occurs.
///
/// When `stop` fires, `state.running` is cleared so that the test winds down cleanly (the result is
/// then `Ok`); if it does not finish within 2 seconds (e.g. still connecting), it is abandoned.
/// Typical `stop` futures: `tokio::time::sleep(duration)`, a `Notify`, a oneshot receiver, or both
/// combined with `tokio::select!`.
#[allow(dead_code)] // library API, unused by the `btest` binary
pub async fn run_client_until<F>(
    opts: &ClientOptions,
    state: Arc<BandwidthState>,
    stop: F,
) -> Result<()>
where
    F: std::future::Future<Output = ()>,
{
    let run = run_client_with_options(opts, state.clone());
    tokio::pin!(run);
    tokio::select! {
        r = &mut run => r,
        _ = stop => {
            state.running.store(false, Ordering::SeqCst);
            match tokio::time::timeout(Duration::from_secs(2), &mut run).await {
                Ok(r) => r,
                Err(_) => Ok(()),
            }
        }
    }
}

async fn connect_tcp(addr: &str) -> Result<TcpStream> {
    let stream = TcpStream::connect(addr).await?;
    stream.set_nodelay(true)?;

    // Set TCP socket buffers to 4MB for high throughput
    let sock_ref = socket2::SockRef::from(&stream);
    let _ = sock_ref.set_send_buffer_size(4 * 1024 * 1024);
    let _ = sock_ref.set_recv_buffer_size(4 * 1024 * 1024);
    Ok(stream)
}

pub async fn run_client_with_options(
    opts: &ClientOptions,
    shared_state: Arc<BandwidthState>,
) -> Result<()> {
    let host = opts.host.as_str();
    let use_udp = opts.use_udp;
    let direction = opts.direction;
    let addr = format!("{}:{}", host, opts.port);
    tracing::info!("Connecting to {}...", addr);
    let mut stream = connect_tcp(&addr).await?;

    recv_hello(&mut stream).await?;
    tracing::info!("Connected to server");

    let proto = if use_udp { CMD_PROTO_UDP } else { CMD_PROTO_TCP };
    let mut cmd = Command::new(proto, direction);
    cmd.local_tx_speed = opts.tx_speed;
    cmd.remote_tx_speed = opts.rx_speed;
    if let Some(size) = opts.tx_size {
        cmd.tx_size = size;
    }
    if !use_udp && opts.tcp_connections > 1 {
        cmd.tcp_conn_count = opts.tcp_connections;
    }

    send_command(&mut stream, &cmd).await?;

    let resp = recv_response(&mut stream).await?;
    let ok_resp = if auth::is_auth_ok(&resp) {
        // No auth required
        resp
    } else if resp == AUTH_REQUIRED {
        // MD5 auth
        match (opts.auth_user.as_deref(), opts.auth_pass.as_deref()) {
            (Some(user), Some(pass)) => {
                auth::client_authenticate_ok(&mut stream, resp, user, pass).await?
            }
            _ => {
                return Err(BtestError::Protocol(
                    "Server requires authentication but no credentials provided (-a/-p)".into(),
                ));
            }
        }
    } else if resp == [0x03, 0x00, 0x00, 0x00] {
        // EC-SRP5 auth (RouterOS >= 6.43)
        match (opts.auth_user.as_deref(), opts.auth_pass.as_deref()) {
            (Some(user), Some(pass)) => {
                crate::ecsrp5::client_authenticate(&mut stream, user, pass).await?;
                // After EC-SRP5, server sends AUTH_OK
                let post_auth = recv_response(&mut stream).await?;
                if !auth::is_auth_ok(&post_auth) {
                    return Err(BtestError::Protocol(format!(
                        "Unexpected post-EC-SRP5 response: {:02x?}",
                        post_auth
                    )));
                }
                post_auth
            }
            _ => {
                return Err(BtestError::Protocol(
                    "Server requires EC-SRP5 authentication. Provide credentials with -a/-p".into(),
                ));
            }
        }
    } else {
        return Err(BtestError::Protocol(format!(
            "Unexpected server response: {:02x?}",
            resp
        )));
    };

    tracing::info!(
        "Starting {} {} test",
        if use_udp { "UDP" } else { "TCP" },
        match direction {
            CMD_DIR_RX => "upload (client TX)",
            CMD_DIR_TX => "download (client RX)",
            CMD_DIR_BOTH => "bidirectional",
            _ => "unknown",
        },
    );

    if use_udp {
        run_udp_test_client(&mut stream, host, &cmd, opts.nat_mode, shared_state).await
    } else {
        let mut streams = vec![stream];
        if cmd.tcp_conn_count > 1 {
            let token = [ok_resp[1], ok_resp[2]];
            if token == [0, 0] {
                tracing::warn!(
                    "Server did not return a session token, continuing with a single connection"
                );
            } else {
                for i in 1..cmd.tcp_conn_count {
                    streams.push(join_tcp_session(&addr, &cmd, token).await.map_err(|e| {
                        BtestError::Protocol(format!("TCP connection {} failed: {}", i + 1, e))
                    })?);
                }
                tracing::info!("Opened {} TCP connections", streams.len());
            }
        }
        run_tcp_test_client(streams, cmd, shared_state).await
    }
}

/// Opens one secondary connection of a TCP multi-connection test: after HELLO it sends the session
/// token in place of the command (`HI LO ...`) and expects `01 HI LO 00`, without authentication.
async fn join_tcp_session(addr: &str, cmd: &Command, token: [u8; 2]) -> Result<TcpStream> {
    let mut last_err = None;
    // The server registers the session right after the primary connection's auth reply, so a
    // secondary connection that arrives a moment too early is retried.
    for attempt in 0..3 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let r = async {
            let mut s = connect_tcp(addr).await?;
            recv_hello(&mut s).await?;
            let mut join = cmd.serialize();
            join[0] = token[0];
            join[1] = token[1];
            s.write_all(&join).await?;
            s.flush().await?;
            let resp = recv_response(&mut s).await?;
            if resp[0] != 0x01 {
                return Err(BtestError::Protocol(format!(
                    "secondary connection rejected: {:02x?}",
                    resp
                )));
            }
            Ok(s)
        }
        .await;
        match r {
            Ok(s) => return Ok(s),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or(BtestError::AuthFailed))
}

// --- TCP Test Client ---

async fn run_tcp_test_client(
    streams: Vec<TcpStream>,
    cmd: Command,
    state: Arc<BandwidthState>,
) -> Result<()> {
    let tx_size = cmd.tx_size as usize;
    let client_should_tx = cmd.client_tx();
    let client_should_rx = cmd.client_rx();
    let tx_speed = cmd.local_tx_speed;
    // With several connections every stream carries its own status messages, each covering only
    // part of the traffic, so they cannot drive the TX speed adaptation.
    let adapt_speed = streams.len() == 1;

    // IMPORTANT: Do NOT drop unused halves - dropping OwnedWriteHalf sends TCP FIN,
    // causing the peer to think we disconnected. Keep them alive until the test ends.
    let mut _writer_keepalive = Vec::new();
    let mut _reader_keepalive = Vec::new();
    let mut handles = Vec::new();

    for stream in streams {
        let (reader, writer) = stream.into_split();

        if client_should_tx {
            let state_tx = state.clone();
            handles.push(tokio::spawn(async move {
                tcp_client_tx_loop(writer, tx_size, tx_speed, state_tx).await
            }));
        } else {
            _writer_keepalive.push(writer);
        }

        let state_rx = state.clone();
        if client_should_rx {
            handles.push(tokio::spawn(async move {
                tcp_client_rx_loop(reader, state_rx).await
            }));
        } else if client_should_tx {
            // TX-only: still need to read the server's status messages to get remote CPU.
            // Don't count these bytes as RX data.
            handles.push(tokio::spawn(async move {
                tcp_client_status_reader(reader, state_rx, adapt_speed).await
            }));
        } else {
            _reader_keepalive.push(reader);
        }
    }

    client_status_loop(&cmd, &state).await;

    state.running.store(false, Ordering::SeqCst);
    for h in handles {
        let _ = h.await;
    }
    Ok(())
}
async fn tcp_client_tx_loop(
    mut writer: tokio::net::tcp::OwnedWriteHalf,
    tx_size: usize,
    tx_speed: u32,
    state: Arc<BandwidthState>,
) {
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut interval = bandwidth::calc_send_interval(tx_speed, tx_size as u16);
    // Use larger writes when running unlimited to reduce syscall overhead
    let effective_size = if interval.is_none() { tx_size.max(256 * 1024) } else { tx_size };
    let packet = vec![0u8; effective_size]; // TCP data is all zeros
    let mut next_send = Instant::now();

    while state.running.load(Ordering::Relaxed) {
        if writer.write_all(&packet).await.is_err() {
            // Peer went away: end the test instead of reporting zeros forever.
            state.running.store(false, Ordering::SeqCst);
            break;
        }
        state.tx_bytes.fetch_add(effective_size as u64, Ordering::Relaxed);

        if state.tx_speed_changed.load(Ordering::Relaxed) {
            state.tx_speed_changed.store(false, Ordering::Relaxed);
            let new_speed = state.tx_speed.load(Ordering::Relaxed);
            interval = bandwidth::calc_send_interval(new_speed, tx_size as u16);
            next_send = Instant::now();
        }

        match interval {
            Some(iv) => {
                let now = Instant::now();
                if let Some(delay) = bandwidth::advance_next_send(&mut next_send, iv, now) {
                    tokio::time::sleep(delay).await;
                }
            }
            None => {
                tokio::task::yield_now().await;
            }
        }
    }
}

async fn tcp_client_rx_loop(
    mut reader: tokio::net::tcp::OwnedReadHalf,
    state: Arc<BandwidthState>,
) {
    let mut buf = vec![0u8; 256 * 1024];
    while state.running.load(Ordering::Relaxed) {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => {
                // Server closed the connection: end the test.
                state.running.store(false, Ordering::SeqCst);
                break;
            }
            Ok(n) => {
                state.rx_bytes.fetch_add(n as u64, Ordering::Relaxed);
                // Scan for interleaved 12-byte status messages from the server.
                // In BOTH mode, the server's TX loop injects status messages into the
                // data stream. Status starts with 0x07 (STATUS_MSG_TYPE) and byte 1
                // has the high bit set (0x80 | cpu%). Data packets are all zeros.
                if n >= STATUS_MSG_SIZE {
                    for i in 0..=(n - STATUS_MSG_SIZE) {
                        if buf[i] == STATUS_MSG_TYPE && buf[i + 1] >= 0x80 {
                            let cpu = buf[i + 1] & 0x7F;
                            state.remote_cpu.store(cpu.min(100), Ordering::Relaxed);
                            break;
                        }
                    }
                }
            }
        }
    }
}

/// Read only status messages from the server (TX-only mode).
/// The server sends 12-byte status messages on the TCP connection even when
/// the client is only transmitting. We need to read them to get remote CPU
/// and to prevent the TCP receive buffer from filling up.
async fn tcp_client_status_reader(
    mut reader: tokio::net::tcp::OwnedReadHalf,
    state: Arc<BandwidthState>,
    adapt_speed: bool,
) {
    let mut buf = [0u8; STATUS_MSG_SIZE];
    while state.running.load(Ordering::Relaxed) {
        match reader.read_exact(&mut buf).await {
            Ok(_) => {
                if buf[0] == STATUS_MSG_TYPE && buf[1] >= 0x80 {
                    let status = StatusMessage::deserialize(&buf);
                    state.remote_cpu.store(status.cpu_load, Ordering::Relaxed);
                    // Use server's bytes_received for TX speed adaptation
                    if adapt_speed && status.bytes_received > 0 {
                        let new_speed =
                            ((status.bytes_received as u64 * 8 * 3) / 2) as u32;
                        state.tx_speed.store(new_speed, Ordering::Relaxed);
                        state.tx_speed_changed.store(true, Ordering::Relaxed);
                    }
                }
            }
            Err(_) => {
                state.running.store(false, Ordering::SeqCst);
                break;
            }
        }
    }
}

// --- UDP Test Client ---

async fn run_udp_test_client(
    stream: &mut TcpStream,
    host: &str,
    cmd: &Command,
    nat_mode: bool,
    state: Arc<BandwidthState>,
) -> Result<()> {
    let mut port_buf = [0u8; 2];
    stream.read_exact(&mut port_buf).await?;
    let server_udp_port = u16::from_be_bytes(port_buf);
    let client_udp_port = server_udp_port + BTEST_PORT_CLIENT_OFFSET;

    tracing::info!(
        "UDP ports: server={}, client={}",
        server_udp_port, client_udp_port,
    );

    // Detect IPv6 from the host address
    let is_ipv6 = host.contains(':');
    let bind_addr: SocketAddr = if is_ipv6 {
        format!("[::]:{}",  client_udp_port).parse().unwrap()
    } else {
        format!("0.0.0.0:{}", client_udp_port).parse().unwrap()
    };
    let udp = UdpSocket::bind(bind_addr).await?;
    let server_udp_addr = if is_ipv6 {
        SocketAddr::new(host.parse().unwrap(), server_udp_port)
    } else {
        format!("{}:{}", host, server_udp_port).parse().unwrap()
    };
    udp.connect(server_udp_addr).await?;

    if nat_mode {
        tracing::info!("NAT mode: sending probe packet");
        udp.send(&[]).await?;
    }

    let tx_size = cmd.tx_size as usize;
    let client_should_tx = cmd.client_tx();
    let client_should_rx = cmd.client_rx();
    let tx_speed = cmd.local_tx_speed;
    let udp = Arc::new(udp);

    let state_tx = state.clone();
    let udp_tx = udp.clone();
    let tx_handle = if client_should_tx {
        Some(tokio::spawn(async move {
            udp_client_tx_loop(&udp_tx, tx_size, tx_speed, state_tx).await
        }))
    } else {
        None
    };

    let state_rx = state.clone();
    let udp_rx = udp.clone();
    let rx_handle = if client_should_rx {
        Some(tokio::spawn(async move {
            udp_client_rx_loop(&udp_rx, state_rx).await
        }))
    } else {
        None
    };

    udp_client_status_loop(stream, cmd, &state).await;

    state.running.store(false, Ordering::SeqCst);
    if let Some(h) = tx_handle { let _ = h.await; }
    if let Some(h) = rx_handle { let _ = h.await; }
    Ok(())
}

async fn udp_client_tx_loop(
    socket: &UdpSocket,
    tx_size: usize,
    initial_tx_speed: u32,
    state: Arc<BandwidthState>,
) {
    let mut seq: u32 = 0;
    let mut packet = vec![0u8; tx_size];
    let mut interval = bandwidth::calc_send_interval(initial_tx_speed, tx_size as u16);
    let mut next_send = Instant::now();
    let mut consecutive_errors: u32 = 0;

    while state.running.load(Ordering::Relaxed) {
        packet[0..4].copy_from_slice(&seq.to_be_bytes());

        match socket.send(&packet).await {
            Ok(n) => {
                seq = seq.wrapping_add(1);
                state.tx_bytes.fetch_add(n as u64, Ordering::Relaxed);
                consecutive_errors = 0;
            }
            Err(e) => {
                consecutive_errors += 1;
                if consecutive_errors == 1 {
                    tracing::debug!("UDP TX send error: {} (target)", e);
                }
                if consecutive_errors > 50000 {
                    tracing::warn!("UDP TX: too many consecutive send errors, stopping");
                    break;
                }
                let backoff = Duration::from_micros(
                    (200 + consecutive_errors.min(5000) as u64 * 10).min(10000)
                );
                tokio::time::sleep(backoff).await;
                continue;
            }
        }

        if state.tx_speed_changed.load(Ordering::Relaxed) {
            state.tx_speed_changed.store(false, Ordering::Relaxed);
            let new_speed = state.tx_speed.load(Ordering::Relaxed);
            interval = bandwidth::calc_send_interval(new_speed, tx_size as u16);
            next_send = Instant::now();
            tracing::debug!("TX speed adjusted to {} bps ({:.2} Mbps)",
                new_speed, new_speed as f64 / 1_000_000.0);
        }

        match interval {
            Some(iv) => {
                let now = Instant::now();
                if let Some(delay) = bandwidth::advance_next_send(&mut next_send, iv, now) {
                    tokio::time::sleep(delay).await;
                }
            }
            None => {
                if seq % 64 == 0 {
                    tokio::task::yield_now().await;
                }
            }
        }
    }
}

async fn udp_client_rx_loop(socket: &UdpSocket, state: Arc<BandwidthState>) {
    let mut buf = vec![0u8; 65536];
    let mut last_seq: Option<u32> = None;

    while state.running.load(Ordering::Relaxed) {
        match tokio::time::timeout(Duration::from_secs(5), socket.recv(&mut buf)).await {
            Ok(Ok(n)) if n >= 4 => {
                state.rx_bytes.fetch_add(n as u64, Ordering::Relaxed);
                state.rx_packets.fetch_add(1, Ordering::Relaxed);

                let seq = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
                if let Some(last) = last_seq {
                    let expected = last.wrapping_add(1);
                    if seq > expected {
                        let lost = seq - expected;
                        state.rx_lost_packets.fetch_add(lost as u64, Ordering::Relaxed);
                    }
                }
                last_seq = Some(seq);
            }
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                tracing::debug!("UDP recv error: {}", e);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(_) => {
                tracing::debug!("UDP RX timeout");
            }
        }
    }
}

// --- Status Loops ---

async fn client_status_loop(cmd: &Command, state: &BandwidthState) {
    let mut seq: u32 = 0;
    let mut interval = tokio::time::interval(Duration::from_secs(1));

    loop {
        interval.tick().await;
        if !state.running.load(Ordering::Relaxed) {
            break;
        }

        seq += 1;

        let tx = if cmd.client_tx() { state.tx_bytes.swap(0, Ordering::Relaxed) } else { 0 };
        let rx = if cmd.client_rx() { state.rx_bytes.swap(0, Ordering::Relaxed) } else { 0 };
        state.record_interval(tx, rx, 0);

        let local_cpu = crate::cpu::get();
        let remote_cpu = state.remote_cpu.load(Ordering::Relaxed);
        if cmd.client_tx() {
            bandwidth::print_status_with_cpu(seq, "TX", tx, Duration::from_secs(1), None, Some(local_cpu), Some(remote_cpu));
        }
        if cmd.client_rx() {
            bandwidth::print_status_with_cpu(seq, "RX", rx, Duration::from_secs(1), None, Some(local_cpu), Some(remote_cpu));
        }
    }
}

/// UDP status exchange - sequential like C pselect():
///   1. Wait up to 1 second for server status
///   2. Read and process if available
///   3. ALWAYS send our status
async fn udp_client_status_loop(
    stream: &mut TcpStream,
    cmd: &Command,
    state: &BandwidthState,
) {
    let mut seq: u32 = 0;
    let (mut reader, mut writer) = tokio::io::split(stream);
    let mut status_buf = [0u8; STATUS_MSG_SIZE];
    let mut next_status = Instant::now() + Duration::from_secs(1);

    loop {
        if !state.running.load(Ordering::Relaxed) {
            break;
        }

        let now = Instant::now();
        let wait_time = if next_status > now {
            next_status - now
        } else {
            Duration::ZERO
        };

        match tokio::time::timeout(wait_time, reader.read_exact(&mut status_buf)).await {
            Ok(Ok(_)) => {
                let server_status = StatusMessage::deserialize(&status_buf);
                state.remote_cpu.store(server_status.cpu_load, Ordering::Relaxed);

                if server_status.bytes_received > 0 && cmd.client_tx() {
                    let new_speed =
                        ((server_status.bytes_received as u64 * 8 * 3) / 2) as u32;
                    state.tx_speed.store(new_speed, Ordering::Relaxed);
                    state.tx_speed_changed.store(true, Ordering::Relaxed);
                    tracing::debug!(
                        "Server received {} bytes → TX {:.2} Mbps",
                        server_status.bytes_received,
                        new_speed as f64 / 1_000_000.0,
                    );
                }

                if Instant::now() < next_status {
                    continue;
                }
            }
            Ok(Err(_)) => {
                state.running.store(false, Ordering::SeqCst);
                break;
            }
            Err(_) => {}
        }

        // ALWAYS send our status every 1 second
        seq += 1;
        next_status = Instant::now() + Duration::from_secs(1);

        let rx_bytes = state.rx_bytes.swap(0, Ordering::Relaxed);
        let tx_bytes = state.tx_bytes.swap(0, Ordering::Relaxed);
        let lost = state.rx_lost_packets.swap(0, Ordering::Relaxed);
        state.record_interval(tx_bytes, rx_bytes, lost);

        let status = StatusMessage { cpu_load: crate::cpu::get(),
            seq,
            bytes_received: rx_bytes as u32,
        };
        if writer.write_all(&status.serialize()).await.is_err() {
            state.running.store(false, Ordering::SeqCst);
            break;
        }
        let _ = writer.flush().await;

        let local_cpu = crate::cpu::get();
        let remote_cpu = state.remote_cpu.load(Ordering::Relaxed);
        if cmd.client_tx() {
            bandwidth::print_status_with_cpu(seq, "TX", tx_bytes, Duration::from_secs(1), None, Some(local_cpu), Some(remote_cpu));
        }
        if cmd.client_rx() {
            bandwidth::print_status_with_cpu(seq, "RX", rx_bytes, Duration::from_secs(1), Some(lost), Some(local_cpu), Some(remote_cpu));
        }
    }
}
