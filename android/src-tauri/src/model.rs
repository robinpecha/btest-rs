//! Data types shared by the commands, the storage and the UI (serialized as JSON, camelCase).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Proto {
    Tcp,
    Udp,
}

/// Direction from the phone's point of view.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Router sends, phone receives.
    Down,
    /// Phone sends, router receives.
    Up,
    Both,
}

impl Direction {
    pub fn has_rx(self) -> bool {
        matches!(self, Direction::Down | Direction::Both)
    }
    pub fn has_tx(self) -> bool {
        matches!(self, Direction::Up | Direction::Both)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TestSettings {
    pub proto: Proto,
    pub direction: Direction,
    /// Test length in seconds, 0 = until Stop.
    pub duration_s: u32,
    /// Report (graph) interval in milliseconds, 500–5000.
    pub interval_ms: u32,
    /// Speed limit in Mbit/s per direction, 0 = unlimited.
    pub rate_mbps: f64,
    /// UDP packet size in bytes, 0 = protocol default (1500).
    pub packet_size: u16,
    /// Parallel TCP connections (1 = single).
    pub connections: u8,
}

impl Default for TestSettings {
    fn default() -> Self {
        Self {
            proto: Proto::Tcp,
            direction: Direction::Down,
            duration_s: 20,
            interval_ms: 1000,
            rate_mbps: 0.0,
            packet_size: 0,
            connections: 1,
        }
    }
}

impl TestSettings {
    pub fn sanitized(mut self) -> Self {
        self.interval_ms = self.interval_ms.clamp(500, 5000);
        self.duration_s = self.duration_s.min(24 * 3600);
        if !self.rate_mbps.is_finite() || self.rate_mbps < 0.0 {
            self.rate_mbps = 0.0;
        }
        self.rate_mbps = self.rate_mbps.min(4000.0);
        if self.packet_size != 0 {
            self.packet_size = self.packet_size.clamp(64, 65000);
        }
        self.connections = self.connections.clamp(1, 20);
        self
    }
}

/// Router profile as stored. `secret` is the password encrypted with a key that lives in the
/// Android Keystore (base64 of IV + ciphertext); the plain password is never stored.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

/// Profile as shown to the UI (no secret).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileView {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub has_password: bool,
}

impl From<&Profile> for ProfileView {
    fn from(p: &Profile) -> Self {
        Self {
            id: p.id.clone(),
            name: p.name.clone(),
            host: p.host.clone(),
            port: p.port,
            user: p.user.clone(),
            has_password: p.secret.is_some(),
        }
    }
}

/// Profile edit from the UI. `password`: `None` = keep the stored one, `Some("")` = remove it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileInput {
    pub id: Option<String>,
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub user: String,
    pub password: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ServerAuth {
    None,
    Md5,
    Ecsrp5,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerSettings {
    pub port: u16,
    pub auth: ServerAuth,
    pub user: String,
    /// Encrypted like [`Profile::secret`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

impl Default for ServerSettings {
    fn default() -> Self {
        Self {
            port: 2000,
            auth: ServerAuth::None,
            user: "btest".into(),
            secret: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub last_profile: Option<String>,
    pub test: TestSettings,
    pub server: ServerSettings,
    /// "dark" (default) or "light".
    pub theme: Option<String>,
}

/// Settings as shown to the UI (no secrets).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub last_profile: Option<String>,
    pub test: TestSettings,
    pub server_port: u16,
    pub server_auth: ServerAuth,
    pub server_user: String,
    pub server_has_password: bool,
    pub theme: String,
}

impl From<&AppSettings> for SettingsView {
    fn from(s: &AppSettings) -> Self {
        Self {
            last_profile: s.last_profile.clone(),
            test: s.test.clone(),
            server_port: s.server.port,
            server_auth: s.server.auth,
            server_user: s.server.user.clone(),
            server_has_password: s.server.secret.is_some(),
            theme: s.theme.clone().unwrap_or_else(|| "dark".into()),
        }
    }
}

/// One reporting interval.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// Seconds since the start, at the end of the interval.
    pub t: f64,
    /// Interval length in seconds.
    pub dt: f64,
    /// Mbit/s received by the phone.
    pub rx: f64,
    /// Mbit/s sent by the phone.
    pub tx: f64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub lost: u64,
    pub local_cpu: u8,
    pub remote_cpu: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Stat {
    pub avg: f64,
    pub max: f64,
    pub min: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub duration_s: f64,
    pub rx: Option<Stat>,
    pub tx: Option<Stat>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub lost: u64,
    /// UDP loss in percent of the expected packets (received + lost), `None` for TCP.
    pub loss_pct: Option<f64>,
    pub local_cpu_avg: u8,
    pub local_cpu_max: u8,
    pub remote_cpu_avg: u8,
    pub remote_cpu_max: u8,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Client,
    Server,
}

/// A finished test, stored in the history.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub started_ms: u64,
    pub mode: Mode,
    /// Profile name (client) or "Server mode".
    pub name: String,
    /// Router address (client) or peer address (server).
    pub host: String,
    pub port: u16,
    pub settings: TestSettings,
    pub samples: Vec<Sample>,
    pub summary: Summary,
    /// "duration", "user", "peer" or "error".
    pub ended_by: String,
    pub error: Option<String>,
}

/// History list entry (no samples).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordHead {
    pub id: String,
    pub started_ms: u64,
    pub mode: Mode,
    pub name: String,
    pub host: String,
    pub settings: TestSettings,
    pub summary: Summary,
    pub ended_by: String,
    pub error: Option<String>,
}

impl From<&Record> for RecordHead {
    fn from(r: &Record) -> Self {
        Self {
            id: r.id.clone(),
            started_ms: r.started_ms,
            mode: r.mode,
            name: r.name.clone(),
            host: r.host.clone(),
            settings: r.settings.clone(),
            summary: r.summary.clone(),
            ended_by: r.ended_by.clone(),
            error: r.error.clone(),
        }
    }
}

/// Summary statistics over the samples. Intervals much shorter than the period (the last, partial
/// one) are left out of min/max; averages use all bytes.
pub fn summarize(samples: &[Sample], settings: &TestSettings, has_rx: bool, has_tx: bool) -> Summary {
    let duration_s = samples.iter().map(|s| s.dt).sum::<f64>();
    let rx_bytes: u64 = samples.iter().map(|s| s.rx_bytes).sum();
    let tx_bytes: u64 = samples.iter().map(|s| s.tx_bytes).sum();
    let rx_packets: u64 = samples.iter().map(|s| s.rx_packets).sum();
    let lost: u64 = samples.iter().map(|s| s.lost).sum();
    let period = settings.interval_ms as f64 / 1000.0;
    let full: Vec<&Sample> = samples.iter().filter(|s| s.dt >= period * 0.6).collect();
    let stat = |bytes: u64, f: &dyn Fn(&Sample) -> f64| -> Stat {
        let avg = if duration_s > 0.0 {
            bytes as f64 * 8.0 / duration_s / 1e6
        } else {
            0.0
        };
        let vals: Vec<f64> = full.iter().map(|s| f(s)).collect();
        Stat {
            avg,
            max: vals.iter().cloned().fold(0.0, f64::max),
            min: if vals.is_empty() {
                0.0
            } else {
                vals.iter().cloned().fold(f64::INFINITY, f64::min)
            },
        }
    };
    let cpu = |f: &dyn Fn(&Sample) -> u8| -> (u8, u8) {
        if samples.is_empty() {
            return (0, 0);
        }
        let sum: u32 = samples.iter().map(|s| f(s) as u32).sum();
        let max = samples.iter().map(f).max().unwrap_or(0);
        ((sum / samples.len() as u32) as u8, max)
    };
    let (local_cpu_avg, local_cpu_max) = cpu(&|s| s.local_cpu);
    let (remote_cpu_avg, remote_cpu_max) = cpu(&|s| s.remote_cpu);
    Summary {
        duration_s,
        rx: has_rx.then(|| stat(rx_bytes, &|s| s.rx)),
        tx: has_tx.then(|| stat(tx_bytes, &|s| s.tx)),
        rx_bytes,
        tx_bytes,
        rx_packets,
        lost,
        loss_pct: (settings.proto == Proto::Udp && has_rx).then(|| {
            let expected = rx_packets + lost;
            if expected == 0 {
                0.0
            } else {
                lost as f64 * 100.0 / expected as f64
            }
        }),
        local_cpu_avg,
        local_cpu_max,
        remote_cpu_avg,
        remote_cpu_max,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(t: f64, dt: f64, rx_mbit: f64) -> Sample {
        let bytes = (rx_mbit * 1e6 / 8.0 * dt) as u64;
        Sample {
            t,
            dt,
            rx: rx_mbit,
            rx_bytes: bytes,
            rx_packets: bytes / 1500,
            ..Default::default()
        }
    }

    #[test]
    fn summary_ignores_partial_interval_for_min_max() {
        let s = vec![
            sample(1.0, 1.0, 100.0),
            sample(2.0, 1.0, 50.0),
            sample(2.1, 0.1, 1.0),
        ];
        let sum = summarize(&s, &TestSettings::default(), true, false);
        let rx = sum.rx.unwrap();
        assert_eq!(rx.max, 100.0);
        assert_eq!(rx.min, 50.0);
        assert!((rx.avg - 71.4).abs() < 0.5, "avg {}", rx.avg);
        assert!(sum.tx.is_none());
        assert!(sum.loss_pct.is_none());
    }

    #[test]
    fn udp_loss_percent() {
        let mut s = vec![sample(1.0, 1.0, 12.0)];
        s[0].rx_packets = 990;
        s[0].lost = 10;
        let settings = TestSettings {
            proto: Proto::Udp,
            ..Default::default()
        };
        let sum = summarize(&s, &settings, true, false);
        assert_eq!(sum.loss_pct, Some(1.0));
    }

    #[test]
    fn settings_are_clamped() {
        let s = TestSettings {
            interval_ms: 10,
            connections: 0,
            packet_size: 5,
            rate_mbps: -3.0,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(s.interval_ms, 500);
        assert_eq!(s.connections, 1);
        assert_eq!(s.packet_size, 64);
        assert_eq!(s.rate_mbps, 0.0);
    }
}
