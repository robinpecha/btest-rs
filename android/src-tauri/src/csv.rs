//! CSV export: one row per interval for a single test, or one row per test for the whole history.

use std::fmt::Write;

use crate::model::{Direction, Mode, Proto, Record, RecordHead};

fn esc(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn proto_str(p: Proto) -> &'static str {
    match p {
        Proto::Tcp => "tcp",
        Proto::Udp => "udp",
    }
}

pub fn dir_str(d: Direction) -> &'static str {
    match d {
        Direction::Down => "download",
        Direction::Up => "upload",
        Direction::Both => "both",
    }
}

fn mode_str(m: Mode) -> &'static str {
    match m {
        Mode::Client => "client",
        Mode::Server => "server",
    }
}

/// ISO-8601 UTC time from Unix milliseconds (no external time crate needed).
pub fn iso_time(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

pub fn record_csv(r: &Record) -> String {
    let mut out = String::from(
        "started_utc,mode,name,host,protocol,direction,t_s,interval_s,rx_mbps,tx_mbps,rx_bytes,tx_bytes,rx_packets,lost_packets,local_cpu_pct,remote_cpu_pct\n",
    );
    let started = iso_time(r.started_ms);
    for s in &r.samples {
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{:.3},{:.3},{:.3},{:.3},{},{},{},{},{},{}",
            started,
            mode_str(r.mode),
            esc(&r.name),
            esc(&r.host),
            proto_str(r.settings.proto),
            dir_str(r.settings.direction),
            s.t,
            s.dt,
            s.rx,
            s.tx,
            s.rx_bytes,
            s.tx_bytes,
            s.rx_packets,
            s.lost,
            s.local_cpu,
            s.remote_cpu
        );
    }
    out
}

pub fn history_csv(heads: &[RecordHead]) -> String {
    let mut out = String::from(
        "started_utc,mode,name,host,protocol,direction,duration_s,rx_avg_mbps,rx_max_mbps,rx_min_mbps,tx_avg_mbps,tx_max_mbps,tx_min_mbps,rx_bytes,tx_bytes,lost_packets,loss_pct,local_cpu_avg,remote_cpu_avg,ended_by,error\n",
    );
    let f = |v: Option<f64>| v.map(|x| format!("{x:.3}")).unwrap_or_default();
    for h in heads {
        let s = &h.summary;
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{:.3},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            iso_time(h.started_ms),
            mode_str(h.mode),
            esc(&h.name),
            esc(&h.host),
            proto_str(h.settings.proto),
            dir_str(h.settings.direction),
            s.duration_s,
            f(s.rx.as_ref().map(|x| x.avg)),
            f(s.rx.as_ref().map(|x| x.max)),
            f(s.rx.as_ref().map(|x| x.min)),
            f(s.tx.as_ref().map(|x| x.avg)),
            f(s.tx.as_ref().map(|x| x.max)),
            f(s.tx.as_ref().map(|x| x.min)),
            s.rx_bytes,
            s.tx_bytes,
            s.lost,
            f(s.loss_pct),
            s.local_cpu_avg,
            s.remote_cpu_avg,
            h.ended_by,
            esc(h.error.as_deref().unwrap_or(""))
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Sample, Summary, TestSettings};

    #[test]
    fn iso_time_known_values() {
        assert_eq!(iso_time(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_time(1_765_550_400_000), "2025-12-12T14:40:00Z");
        assert_eq!(iso_time(951_782_400_000), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn record_csv_has_one_row_per_interval_and_escapes() {
        let r = Record {
            id: "x".into(),
            started_ms: 0,
            mode: Mode::Client,
            name: "lab, \"core\"".into(),
            host: "192.0.2.1".into(),
            port: 2000,
            settings: TestSettings::default(),
            samples: vec![
                Sample {
                    t: 1.0,
                    dt: 1.0,
                    rx: 94.5,
                    ..Default::default()
                },
                Sample {
                    t: 2.0,
                    dt: 1.0,
                    rx: 93.0,
                    ..Default::default()
                },
            ],
            summary: Summary::default(),
            ended_by: "duration".into(),
            error: None,
        };
        let csv = record_csv(&r);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[1].contains("\"lab, \"\"core\"\"\""));
        assert!(lines[1].contains(",94.500,"));
    }
}
