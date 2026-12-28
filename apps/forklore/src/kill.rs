//! Places where a test has the program killed, as `kill -9` would. They are only in a build with the
//! feature `kill-points`, which is made for tests/machines/kills.py and nothing else.
//!
//! The file names a place and how often to pass it first: "agent-queued 3" dies at the third time.

#[cfg(not(feature = "kill-points"))]
pub fn at(_place: &str) {}

#[cfg(feature = "kill-points")]
pub fn at(place: &str) {
    use std::sync::atomic::{AtomicU32, Ordering};

    /// In a machine, and on the host.
    const ORDERS: [&str; 2] = ["/run/forklore-kill", "/var/lib/forklore/kill"];
    static PASSED: AtomicU32 = AtomicU32::new(0);
    for order in ORDERS {
        let Ok(text) = std::fs::read_to_string(order) else { continue };
        let mut words = text.split_whitespace();
        if words.next() != Some(place) {
            continue;
        }
        let times = words.next().and_then(|times| times.parse().ok()).unwrap_or(1);
        if PASSED.fetch_add(1, Ordering::Relaxed) + 1 >= times && std::fs::remove_file(order).is_ok() {
            // SAFETY: a plain signal to this process itself.
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        }
    }
}
