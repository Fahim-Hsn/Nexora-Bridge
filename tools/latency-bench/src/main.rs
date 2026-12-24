//! Measures the round trip send -> inject -> reply against a listening daemon.
//!
//! The daemon handles messages in order on one thread, so the reply to a ping that
//! follows a motion is sent only after that motion has been injected. The result is an
//! upper bound for the one-way latency. The cursor jitters by one point while it runs.

use std::net::IpAddr;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use nb_net::{Identity, QuicSender, Trust, DEFAULT_PORT};
use nb_protocol::Msg;

const USAGE: &str = "Usage: latency-bench [--peer <ip>] [--port <n>] [--count <n>]";
/// Time between samples, like a 250 Hz stream of motion packets.
const INTERVAL: Duration = Duration::from_millis(4);
const TIMEOUT: Duration = Duration::from_millis(200);

fn main() -> Result<()> {
    let mut count = 2000u32;
    let (mut peer, mut port) = (IpAddr::from([127, 0, 0, 1]), DEFAULT_PORT);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--peer" => peer = value()?.parse()?,
            "--port" => port = value()?.parse()?,
            "--count" => count = value()?.parse()?,
            _ => bail!("{USAGE}"),
        }
    }

    let mut net = QuicSender::connect(&Identity::ephemeral()?, Trust::Any, (peer, port).into())?;
    if !net.wait_connected(Duration::from_secs(2)) {
        bail!("no answer from {peer}:{port}. Is `nexora-bridge-daemon --listen` running?");
    }
    let replies = net.replies(TIMEOUT)?;
    let mut samples = Vec::with_capacity(count as usize);
    for i in 0..count {
        let sent = Instant::now();
        let t = u64::from(i);
        // A failed send shows up as a missing reply.
        let _ = net.send(&Msg::Motion {
            seq: i as u16,
            dx: if i % 2 == 0 { 1 } else { -1 },
            dy: 0,
        });
        let _ = net.send(&Msg::Ping { t });
        while sent.elapsed() < TIMEOUT {
            match replies.recv() {
                Some(Msg::Pong { t: got }) if got == t => {
                    samples.push(sent.elapsed());
                    break;
                }
                Some(_) => {} // a late reply to an earlier ping
                None => break,
            }
        }
        if i == 9 && samples.is_empty() {
            bail!("no answer from {peer}:{port}. Is `nexora-bridge-daemon --listen` running?");
        }
        sleep(INTERVAL.saturating_sub(sent.elapsed()));
    }

    samples.sort_unstable();
    let ms = |p: f64| percentile(&samples, p).as_secs_f64() * 1000.0;
    println!(
        "samples {}  lost {}",
        samples.len(),
        count as usize - samples.len()
    );
    println!(
        "round trip ms  p50 {:.3}  p95 {:.3}  p99 {:.3}  max {:.3}",
        ms(0.50),
        ms(0.95),
        ms(0.99),
        ms(1.0)
    );
    let pass = ms(0.99) < 10.0;
    println!("gate p99 < 10 ms: {}", if pass { "PASS" } else { "FAIL" });
    Ok(())
}

/// Nearest-rank percentile of sorted samples.
fn percentile(sorted: &[Duration], p: f64) -> Duration {
    let rank = (p * sorted.len() as f64).ceil() as usize;
    sorted
        .get(rank.saturating_sub(1))
        .copied()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank() {
        let v: Vec<_> = (1..=100).map(Duration::from_millis).collect();
        assert_eq!(percentile(&v, 0.50), Duration::from_millis(50));
        assert_eq!(percentile(&v, 0.99), Duration::from_millis(99));
        assert_eq!(percentile(&v, 1.0), Duration::from_millis(100));
        assert_eq!(percentile(&[], 0.5), Duration::ZERO);
    }
}
