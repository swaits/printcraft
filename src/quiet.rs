//! Quiet printing: some printers (a Canon SELPHY behind ipp-usb) hold an IPP-USB channel for every status request
//! they never answer, and after a few such requests answer nothing until power-cycled. So after a Print-Job is
//! accepted the printer is left completely alone for a quiet period; one status request follows when it ends.
//! Every request this program makes goes through `guard`, so a refresh or discovery probe cannot break the silence.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a printer is left alone for each sheet it prints.
pub const QUIET_PER_SHEET: Duration = Duration::from_secs(150);
/// If the confirming request finds the printer still printing, it is left alone this much longer (at most `RECHECKS` times).
pub const QUIET_RECHECK: Duration = Duration::from_secs(30);
pub const RECHECKS: u32 = 4;

static QUIET: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

fn authority(uri: &str) -> (&str, Option<u16>) {
    let rest = uri.split_once("://").map_or(uri, |(_, r)| r);
    let auth = rest.split('/').next().unwrap_or("");
    let (host, port) = match auth.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h, p.parse().ok()),
        _ => (auth, None),
    };
    (host.trim_start_matches('[').trim_end_matches(']'), port)
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// Printers share one key however they are spelled (127.0.0.1 and localhost are the same endpoint).
fn key(uri: &str) -> String {
    let (host, port) = authority(uri);
    format!("{}:{}", if is_loopback(host) { "loopback" } else { host }, port.unwrap_or(631))
}

/// True for a printer reached on a loopback endpoint other than CUPS itself (ipp-usb), or when `forced`.
pub fn applies_with(uri: &str, forced: bool) -> bool {
    let (host, port) = authority(uri);
    forced || (is_loopback(host) && port.unwrap_or(631) != 631)
}

/// `PRINTCRAFT_QUIET=1` asks for quiet printing on any direct-IPP printer.
pub fn applies(uri: &str) -> bool {
    applies_with(uri, std::env::var("PRINTCRAFT_QUIET").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// Quiet time per sheet (`PRINTCRAFT_QUIET_SECS` overrides it, for tests).
pub fn per_sheet() -> Duration {
    std::env::var("PRINTCRAFT_QUIET_SECS").ok().and_then(|v| v.parse::<f64>().ok()).filter(|s| *s >= 0.0).map_or(QUIET_PER_SHEET, Duration::from_secs_f64)
}

/// Leave this printer alone for `d` from now.
pub fn start(uri: &str, d: Duration) {
    let (k, until) = (key(uri), Instant::now() + d);
    let mut q = QUIET.lock().unwrap_or_else(|e| e.into_inner());
    q.retain(|(_, t)| *t > Instant::now());
    match q.iter_mut().find(|(n, _)| *n == k) {
        Some(e) => e.1 = e.1.max(until),
        None => q.push((k, until)),
    }
}

/// Time left of the quiet period, if this printer is in one.
pub fn remaining(uri: &str) -> Option<Duration> {
    let k = key(uri);
    let q = QUIET.lock().unwrap_or_else(|e| e.into_inner());
    q.iter().find(|(n, _)| *n == k).and_then(|(_, t)| t.checked_duration_since(Instant::now())).filter(|d| !d.is_zero())
}

/// Whether the loopback port `port` is inside a quiet period.
pub fn port_is_quiet(port: u16) -> bool {
    remaining(&format!("http://127.0.0.1:{port}/")).is_some()
}

/// `Err` (nothing is sent) while the printer is in its quiet period.
pub fn guard(uri: &str) -> Result<(), String> {
    match remaining(uri) {
        Some(d) => Err(format!("The printer is still printing and is being left alone for another {} s.", d.as_secs() + 1)),
        None => Ok(()),
    }
}

/// Sleep until the quiet period of this printer is over.
pub fn wait(uri: &str) {
    while let Some(d) = remaining(uri) {
        std::thread::sleep(d.min(Duration::from_millis(500)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_applicability() {
        assert_eq!(key("http://127.0.0.1:60000/ipp/print"), key("http://localhost:60000/x"));
        assert_ne!(key("http://127.0.0.1:60000/ipp/print"), key("http://127.0.0.1:60001/ipp/print"));
        assert!(applies_with("http://127.0.0.1:60000/ipp/print", false));
        assert!(!applies_with("http://localhost:631/printers/q", false), "a CUPS queue is not left alone");
        assert!(!applies_with("http://192.168.1.5:631/ipp/print", false));
        assert!(applies_with("http://192.168.1.5:631/ipp/print", true), "the option works for any direct printer");
    }

    #[test]
    fn quiet_expires() {
        let u = "http://127.0.0.1:59990/ipp/print";
        assert!(guard(u).is_ok());
        start(u, Duration::from_millis(150));
        assert!(guard(u).is_err() && port_is_quiet(59990));
        wait(u);
        assert!(guard(u).is_ok() && !port_is_quiet(59990));
    }
}
