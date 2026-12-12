//! Live progress reporting for programs that embed btest-rs (GUIs, mobile apps, exporters).
//!
//! The protocol status exchange always runs at a fixed 1 second cadence and the CLI prints one line per
//! second. Embedders often want their own cadence (e.g. 0.5 s for a smooth live graph, or 5 s on slow
//! links) and structured values instead of printed text. [`spawn_reporter`] samples a
//! [`BandwidthState`] at an arbitrary period and sends one [`IntervalReport`] per period over a tokio
//! channel. It only reads the shared counters, so it works the same for client and server sessions,
//! TCP and UDP, and does not change what goes over the wire.
//!
//! ```no_run
//! # async fn demo() {
//! use std::time::Duration;
//! use btest_rs::{bandwidth::BandwidthState, progress};
//!
//! let state = BandwidthState::new();
//! let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
//! let _reporter = progress::spawn_reporter(state.clone(), Duration::from_millis(500), tx);
//! // ... run btest_rs::client::run_client_with_options(&opts, state.clone()) in another task ...
//! while let Some(r) = rx.recv().await {
//!     println!("{:.1}s  rx {:.2} Mbit/s  tx {:.2} Mbit/s", r.elapsed.as_secs_f64(),
//!              r.rx_bps() / 1e6, r.tx_bps() / 1e6);
//! }
//! # }
//! ```

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

use crate::bandwidth::BandwidthState;

/// Statistics for one reporting interval.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IntervalReport {
    /// 1-based interval number.
    pub index: u32,
    /// Time since the reporter started, at the end of this interval.
    pub elapsed: Duration,
    /// Actual length of this interval (the last one of a test may be shorter than the period).
    pub period: Duration,
    /// Bytes sent by this side during the interval.
    pub tx_bytes: u64,
    /// Bytes received by this side during the interval.
    pub rx_bytes: u64,
    /// UDP packets received during the interval (0 for TCP).
    pub rx_packets: u64,
    /// UDP packets detected as lost during the interval (0 for TCP).
    pub lost_packets: u64,
    /// Local CPU usage in percent, see [`crate::cpu::get`] (needs [`crate::cpu::start_sampler`]).
    pub local_cpu: u8,
    /// CPU usage reported by the peer in its status messages, in percent.
    pub remote_cpu: u8,
    /// `true` for the final report, sent once the test has stopped.
    pub last: bool,
}

impl IntervalReport {
    /// Transmit rate in bits per second.
    pub fn tx_bps(&self) -> f64 {
        rate(self.tx_bytes, self.period)
    }

    /// Receive rate in bits per second.
    pub fn rx_bps(&self) -> f64 {
        rate(self.rx_bytes, self.period)
    }
}

fn rate(bytes: u64, period: Duration) -> f64 {
    let secs = period.as_secs_f64();
    if secs > 0.0 {
        bytes as f64 * 8.0 / secs
    } else {
        0.0
    }
}

/// Cumulative counters of a running test, including the bytes of the interval in progress.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveTotals {
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub rx_packets: u64,
    pub lost_packets: u64,
}

impl LiveTotals {
    /// Reads the totals recorded so far plus the not yet recorded bytes of the current interval.
    ///
    /// The status loops move bytes from the per-interval counters into the totals once per second
    /// (swap, then add), so a reader can briefly see slightly smaller values; [`LiveTotals::max`] with
    /// the previous sample hides that.
    pub fn read(state: &BandwidthState) -> Self {
        let r = Ordering::Relaxed;
        Self {
            tx_bytes: state.total_tx_bytes.load(r) + state.tx_bytes.load(r),
            rx_bytes: state.total_rx_bytes.load(r) + state.rx_bytes.load(r),
            rx_packets: state.rx_packets.load(r),
            lost_packets: state.total_lost_packets.load(r) + state.rx_lost_packets.load(r),
        }
    }

    /// Field-wise maximum (counters only grow).
    pub fn max(self, other: Self) -> Self {
        Self {
            tx_bytes: self.tx_bytes.max(other.tx_bytes),
            rx_bytes: self.rx_bytes.max(other.rx_bytes),
            rx_packets: self.rx_packets.max(other.rx_packets),
            lost_packets: self.lost_packets.max(other.lost_packets),
        }
    }
}

/// Spawns a task that sends an [`IntervalReport`] every `period` while `state.running` is true, then
/// one final report (`last == true`) and exits. The task also exits when the receiver is dropped.
///
/// Start it right before (or right after) starting the client or server session that uses `state`.
pub fn spawn_reporter(
    state: Arc<BandwidthState>,
    period: Duration,
    sender: UnboundedSender<IntervalReport>,
) -> JoinHandle<()> {
    let period = period.max(Duration::from_millis(100));
    // Baseline at call time, not when the task first runs.
    let start = Instant::now();
    let mut prev = LiveTotals::read(&state);
    tokio::spawn(async move {
        let mut prev_at = start;
        let mut index = 0u32;
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            // Wake up on the period or shortly after the test stops, whichever comes first.
            let stopped = tokio::select! {
                _ = tick.tick() => !state.running.load(Ordering::Relaxed),
                _ = wait_stopped(&state) => true,
            };
            let now = Instant::now();
            let cur = LiveTotals::read(&state).max(prev);
            index += 1;
            let report = IntervalReport {
                index,
                elapsed: now - start,
                period: now - prev_at,
                tx_bytes: cur.tx_bytes - prev.tx_bytes,
                rx_bytes: cur.rx_bytes - prev.rx_bytes,
                rx_packets: cur.rx_packets - prev.rx_packets,
                lost_packets: cur.lost_packets - prev.lost_packets,
                local_cpu: crate::cpu::get(),
                remote_cpu: state.remote_cpu.load(Ordering::Relaxed),
                last: stopped,
            };
            prev = cur;
            prev_at = now;
            if sender.send(report).is_err() || stopped {
                break;
            }
        }
    })
}

async fn wait_stopped(state: &BandwidthState) {
    while state.running.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_totals_include_pending_interval() {
        let state = BandwidthState::new();
        state.record_interval(1000, 2000, 3);
        state.tx_bytes.store(10, Ordering::Relaxed);
        state.rx_bytes.store(20, Ordering::Relaxed);
        state.rx_lost_packets.store(1, Ordering::Relaxed);
        state.rx_packets.store(7, Ordering::Relaxed);
        let t = LiveTotals::read(&state);
        assert_eq!(
            t,
            LiveTotals {
                tx_bytes: 1010,
                rx_bytes: 2020,
                rx_packets: 7,
                lost_packets: 4
            }
        );
    }

    #[test]
    fn report_rates() {
        let r = IntervalReport {
            period: Duration::from_millis(500),
            tx_bytes: 1_000_000,
            rx_bytes: 250_000,
            ..Default::default()
        };
        assert_eq!(r.tx_bps(), 16_000_000.0);
        assert_eq!(r.rx_bps(), 4_000_000.0);
        assert_eq!(IntervalReport::default().rx_bps(), 0.0);
    }

    #[tokio::test]
    async fn reporter_emits_intervals_and_final_report() {
        let state = BandwidthState::new();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let handle = spawn_reporter(state.clone(), Duration::from_millis(100), tx);
        state.rx_bytes.fetch_add(12_500, Ordering::Relaxed);
        let first = rx.recv().await.unwrap();
        assert_eq!(first.index, 1);
        assert_eq!(first.rx_bytes, 12_500);
        assert!(!first.last);
        // Simulate the status loop moving the bytes into the totals: nothing is counted twice.
        let moved = state.rx_bytes.swap(0, Ordering::Relaxed);
        state.record_interval(0, moved, 0);
        state.rx_bytes.fetch_add(500, Ordering::Relaxed);
        state.running.store(false, Ordering::SeqCst);
        let mut total = first.rx_bytes;
        loop {
            let r = rx.recv().await.unwrap();
            total += r.rx_bytes;
            if r.last {
                break;
            }
        }
        assert_eq!(total, 13_000);
        handle.await.unwrap();
    }
}
