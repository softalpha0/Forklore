//! `forklore run -- COMMAND`: runs an app, unchanged, with its output in pipes that the agent reads.

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crate::Failure;
use crate::attach::{FINISHED, SOCKET, give};

/// How long the app waits for an agent before it is started without one.
const FOR_AN_AGENT: Duration = Duration::from_secs(10);
/// How long the last lines wait for an agent once the app has ended.
const FOR_THE_LAST: Duration = Duration::from_secs(30);
const AGAIN: Duration = Duration::from_millis(100);

enum Said {
    Attached,
    Finished,
}

/// Keeps one pipe: gives it to the agent, again to each new one, and takes out of it what the agent
/// says is on disk.
fn mind(pipe: &OwnedFd, name: &str, said: &Sender<Said>) {
    let source = record::random();
    let mut consumed = 0;
    loop {
        if let Ok(true) = with_agent(pipe, name, source, &mut consumed, said) {
            let _ = said.send(Said::Finished);
            return;
        }
        std::thread::sleep(AGAIN);
    }
}

fn with_agent(
    pipe: &OwnedFd,
    name: &str,
    source: [u8; 16],
    consumed: &mut u64,
    said: &Sender<Said>,
) -> io::Result<bool> {
    let mut agent = UnixStream::connect(SOCKET)?;
    give(&mut agent, source, name, *consumed, pipe.as_fd())?;
    let mut reader = std::fs::File::from(pipe.try_clone()?);
    let mut first = true;
    loop {
        let mut up_to = [0; 8];
        agent.read_exact(&mut up_to)?;
        let up_to = u64::from_le_bytes(up_to);
        if first {
            let _ = said.send(Said::Attached);
            first = false;
        }
        if up_to == FINISHED {
            return Ok(true);
        }
        let length = up_to.checked_sub(*consumed).ok_or_else(|| io::Error::other("the agent went back"))?;
        // They are in the pipe, as the agent saw them there: this does not wait.
        io::copy(&mut (&mut reader).take(length), &mut io::sink())?;
        *consumed = up_to;
        agent.write_all(&consumed.to_le_bytes())?;
    }
}

fn wait_for(said: &Receiver<Said>, wanted: fn(&Said) -> bool, count: usize, until: Instant) -> bool {
    let mut seen = 0;
    while seen < count {
        match said.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(one) => seen += usize::from(wanted(&one)),
            Err(_) => return false,
        }
    }
    true
}

const PASSED_ON: [libc::c_int; 5] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGUSR1, libc::SIGUSR2];

fn signals() -> libc::sigset_t {
    // SAFETY: a zeroed set is made a valid one by sigemptyset before it is used.
    unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in PASSED_ON {
            libc::sigaddset(&mut set, signal);
        }
        set
    }
}

pub fn run(args: &[String]) -> Result<i32, Failure> {
    let args = args.strip_prefix(&["--".to_owned()]).unwrap_or(args);
    let (program, rest) = args.split_first().ok_or("forklore run -- COMMAND")?;
    let set = signals();
    // SAFETY: blocks signals in this thread, and so in every thread it starts, with a valid set.
    unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) };

    let (tell, said) = channel();
    let mut ends = Vec::new();
    for name in ["stdout", "stderr"] {
        let (read, write) = crate::source::pipe()?;
        let tell = tell.clone();
        std::thread::spawn(move || mind(&read, name, &tell));
        ends.push(write);
    }
    // The app starts once the agent has seen both pipes empty: every line is then known to be its.
    if !wait_for(&said, |said| matches!(said, Said::Attached), 2, Instant::now() + FOR_AN_AGENT) {
        eprintln!("forklore: no agent yet: the app is started, and its output waits in the pipe");
    }
    let mut command = Command::new(program);
    command.args(rest);
    if let (Some(stderr), Some(stdout)) = (ends.pop(), ends.pop()) {
        command.stdout(Stdio::from(stdout)).stderr(Stdio::from(stderr));
    }
    // SAFETY: pthread_sigmask may be called between fork and exec, with a set made before.
    unsafe {
        command.pre_exec(move || {
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(|error| format!("{program}: {error}"))?;
    // The command holds the writing ends too, and a pipe is closed only once all of them are.
    drop(command);
    let pid = libc::pid_t::try_from(child.id())?;
    std::thread::spawn(move || {
        loop {
            let mut signal = 0;
            // SAFETY: waits for a signal of a valid set, and passes it to our own child.
            unsafe {
                if libc::sigwait(&set, &mut signal) == 0 {
                    libc::kill(pid, signal);
                }
            }
        }
    });
    let status = child.wait()?;
    if !wait_for(&said, |said| matches!(said, Said::Finished), 2, Instant::now() + FOR_THE_LAST) {
        eprintln!("forklore: the app ended, but its last output was not all taken by an agent");
    }
    Ok(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsRawFd;

    use super::*;

    #[test]
    fn a_pipe_is_minded_until_all_of_it_is_on_disk() {
        // The agent's side is in source/tests.rs; here only that the pipe's end is handed over whole.
        let (mine, theirs) = UnixStream::pair().unwrap();
        let (read, write) = crate::source::pipe().unwrap();
        std::fs::File::from(write).write_all(b"hello").unwrap();
        let mut mine = mine;
        give(&mut mine, [7; 16], "stdout", 3, read.as_fd()).unwrap();
        let got = crate::attach::receive(theirs).unwrap();
        assert_eq!((got.source, got.name.as_str(), got.consumed), ([7; 16], "stdout", 3));
        assert_ne!(got.pipe.as_raw_fd(), read.as_raw_fd());
        let mut text = [0; 5];
        std::fs::File::from(got.pipe).read_exact(&mut text).unwrap();
        assert_eq!(&text, b"hello");
    }
}
