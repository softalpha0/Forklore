//! Gate 1. The simple log sender: it holds its lines in memory and sends them all after a while,
//! as a log library with a batch and a flush interval does. It knows nothing of copies.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::Failure;

fn now() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis())
}

/// sender ADDRESS LINES FLUSH_SECONDS
pub fn send(args: &[String]) -> Result<(), Failure> {
    let [to, lines, flush] = args else { return Err("sender ADDRESS LINES FLUSH_SECONDS".into()) };
    let (lines, flush): (u32, u64) = (lines.parse()?, flush.parse()?);

    let mut unsent: Vec<String> =
        (1..=lines).map(|n| format!("event {n:03} of {lines} written_ms={}", now())).collect();
    std::fs::write("/holding", format!("{}\n", unsent.len()))?;

    std::thread::sleep(Duration::from_secs(flush));

    while !unsent.is_empty() {
        match push(to, &unsent) {
            Ok(()) => unsent.clear(),
            Err(error) => {
                eprintln!("not sent, trying again: {error}");
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    std::fs::write("/sent", format!("{}\n", now()))?;
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn push(to: &str, lines: &[String]) -> Result<(), Failure> {
    let mut stream = TcpStream::connect(to)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(format!("{}\n\n", lines.join("\n")).as_bytes())?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    if answer.trim() == "stored" { Ok(()) } else { Err(format!("answered {answer:?}").into()) }
}

/// receiver PORT FILE: appends every line it gets, with who sent it, and removes nothing.
pub fn receive(args: &[String]) -> Result<(), Failure> {
    let [port, file] = args else { return Err("receiver PORT FILE".into()) };
    let listener = TcpListener::bind(("0.0.0.0", port.parse::<u16>()?))?;
    let mut store = std::fs::OpenOptions::new().create(true).append(true).open(file)?;
    for stream in listener.incoming() {
        let stream = stream?;
        let from = stream.peer_addr()?.ip();
        let mut batch = String::new();
        let mut whole = false;
        for line in BufReader::new(&stream).lines() {
            match line {
                Ok(line) if line.is_empty() => {
                    whole = true;
                    break;
                }
                Ok(line) => batch.push_str(&format!("{from}\t{}\t{line}\n", now())),
                Err(_) => break,
            }
        }
        if whole {
            store.write_all(batch.as_bytes())?;
            store.sync_data()?;
            (&stream).write_all(b"stored\n")?;
        }
    }
    Ok(())
}
