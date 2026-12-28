//! The test app. Writes `line 1`, `line 2`, ... to its output or to a file, unchanged by copies: a
//! copy goes on counting, and writes the same texts as the original and the other copies.
//!
//!   writer LINES PAUSE_US TRUTH [FILE [PADDING]]
//!   writer hold                                   see hold.rs
//!
//! For each line it also puts the generation it wrote it in, and the line's number, in TRUTH. The
//! real events are the distinct pairs over all machines. It waits while the file TRUTH.wait is there,
//! and before going past the line that TRUTH.until names. When FILE was renamed to FILE.1 it makes
//! a new one, as an app does whose log is rotated.

mod hold;

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use generation::{Generation, Virtax};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|first| first == "hold") {
        return hold::hold();
    }
    let [lines, pause, truth, file @ ..] = args.as_slice() else {
        return Err("writer LINES PAUSE_US TRUTH [FILE [PADDING]]".into());
    };
    let padding = match file.get(1) {
        Some(length) => format!(" {}", "x".repeat(length.parse()?)),
        None => String::new(),
    };
    let pause = Duration::from_micros(pause.parse()?);
    let (id, readable) = Virtax::open();
    readable?;
    let id = || id.now().map_or_else(|| "none".to_owned(), |id| format!("{:032x}", u128::from_be_bytes(id)));
    let (wait, until) = (format!("{truth}.wait"), format!("{truth}.until"));
    let held = |n: u64| {
        let until = std::fs::read_to_string(&until).ok().and_then(|text| text.trim().parse::<u64>().ok());
        Path::new(&wait).exists() || until.is_some_and(|until| n > until)
    };
    let append = |path: &str| File::options().append(true).create(true).open(path);
    let mut truth = append(truth)?;
    let mut out: Box<dyn Write> = match file.first() {
        Some(path) => Box::new(append(path)?),
        // Written out at every newline, so each line is one write.
        None => Box::new(std::io::stdout()),
    };
    for n in 1..=lines.parse::<u64>()? {
        while held(n) {
            std::thread::sleep(Duration::from_millis(5));
        }
        // A copy between the two readings leaves open which side the line was written on.
        let before = id();
        if let Some(path) = file.first()
            && !Path::new(path).exists()
            && Path::new(&format!("{path}.1")).exists()
        {
            out = Box::new(append(path)?);
        }
        out.write_all(format!("line {n}{padding}\n").as_bytes())?;
        let after = id();
        writeln!(truth, "{n} {before} {after}")?;
        if !pause.is_zero() {
            std::thread::sleep(pause);
        }
    }
    writeln!(truth, "done")?;
    Ok(())
}
