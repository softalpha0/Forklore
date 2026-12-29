//! A guest service for the tests alone: holds the agent still, lets it go on or kills it, as the file
//! ORDER says (STOP, CONT or KILL), and puts what it did last in DONE. A machine's command cannot do it, as it
//! does not see the processes of the guest services.

use std::time::Duration;

const ORDER: &str = "/run/hold";
const DONE: &str = "/run/held";

fn agents() -> impl Iterator<Item = libc::pid_t> {
    std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|entry| {
        let pid = entry.file_name().to_str()?.parse().ok()?;
        let line = std::fs::read(entry.path().join("cmdline")).ok()?;
        let mut words = line.split(|byte| *byte == 0);
        let program = words.next()?.ends_with(b"/forklore");
        (program && words.next()? == b"agent").then_some(pid)
    })
}

pub fn hold() -> Result<(), Box<dyn std::error::Error>> {
    loop {
        std::thread::sleep(Duration::from_millis(5));
        let order = std::fs::read_to_string(ORDER).unwrap_or_default();
        let signal = match order.trim() {
            "STOP" => libc::SIGSTOP,
            "CONT" => libc::SIGCONT,
            "KILL" => libc::SIGKILL,
            _ => continue,
        };
        let mut told = 0;
        for pid in agents() {
            // SAFETY: a plain signal to a process found by its command line.
            told += i32::from(unsafe { libc::kill(pid, signal) } == 0);
        }
        if told > 0 {
            std::fs::remove_file(ORDER)?;
            std::fs::write(DONE, &order)?;
        }
    }
}
