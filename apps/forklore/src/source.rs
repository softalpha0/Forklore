//! Takes lines from the pipes of `forklore run` and from log files.
//!
//! One thread does all of it, always in this order: look how much the source holds, read no more
//! than that, make the records, put them on disk together with the place reached, and only then let
//! the pipe go on. What a look proves about lines from before a copy is in packages/record.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{DirEntryExt, FileExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use generation::Generation;
use record::{Hash, Id, LONGEST, Record, Stretch};

use crate::Failure;
use crate::attach::{Attached, FINISHED};
use crate::queue::{Alone, Identity, Place, Queue};

/// What is read of one source at a time.
const PIECE: u64 = 256 << 10;
const IDLE: Duration = Duration::from_millis(10);
/// How long a file that was replaced may still grow before it is let go.
const REPLACED: Duration = Duration::from_secs(1);

pub enum Order {
    Follow(Vec<String>),
    Attach(Attached),
    /// Take all there is now, then answer.
    Pass(Sender<()>),
}

pub fn locked(queue: &Mutex<Queue>) -> MutexGuard<'_, Queue> {
    queue.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What every source shares.
struct Desk {
    queue: Arc<Mutex<Queue>>,
    id: Arc<dyn Generation>,
    head: Hash,
    /// Told whenever there is something new for the collector.
    news: Box<dyn Fn() + Send>,
    /// Whether the disk has room for more lines, asked once in every round.
    room: bool,
    clock: Clock,
}

/// The time that files are stamped with, in nanoseconds, but never set back.
#[derive(Default)]
struct Clock {
    /// The most that it was ever ahead of the time since the machine started.
    ahead: u64,
}

impl Clock {
    /// No file made until now has a later stamp, even if the clock was set back since the look before.
    fn latest(&mut self) -> u64 {
        let read = |clock| {
            let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            // SAFETY: clock_gettime writes to one live timespec.
            unsafe { libc::clock_gettime(clock, &mut now) };
            now.tv_sec.cast_unsigned() * 1_000_000_000 + now.tv_nsec.cast_unsigned()
        };
        self.shown(read(libc::CLOCK_REALTIME), read(libc::CLOCK_BOOTTIME))
    }

    fn shown(&mut self, wall: u64, started: u64) -> u64 {
        self.ahead = self.ahead.max(wall.saturating_sub(started));
        wall.max(started + self.ahead)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Idle,
    Took,
    Finished,
}

impl Desk {
    /// Looks how much there is, with the generation it was seen in: the same before and after.
    fn look(&self, mut size: impl FnMut() -> io::Result<u64>) -> io::Result<(Option<Id>, u64)> {
        for _ in 0..8 {
            let before = self.id.now();
            let size = size()?;
            if before == self.id.now() {
                return Ok((before, size));
            }
        }
        Ok((None, size()?))
    }

    /// Makes records of the lines in `bytes`, which start at `place.taken`, and keeps them.
    /// `last` says that nothing will ever follow them. Answers how many bytes were taken.
    fn take(&mut self, place: &mut Place, bytes: &[u8], last: bool) -> Result<u64, Failure> {
        let mut next = place.clone();
        let (mut head, mut records) = (self.head, Vec::new());
        for (length, newline) in lines(bytes, last) {
            let from = usize::try_from(next.taken - place.taken)?;
            let body = &bytes[from..from + length - usize::from(newline)];
            let end = next.taken + length as u64;
            let seen = record::seen(&place.stretches, place.source, place.epoch, next.taken, end)
                .ok_or("more was read than was seen")?;
            let record = Record::take(head, &*self.id, seen, &place.name, body, newline);
            head = record.hash();
            records.push((head, record));
            next.taken = end;
        }
        record::forget(&mut next.stretches, next.taken);
        if !records.is_empty() {
            crate::kill::at("agent-taken");
        }
        self.keep(place, next, &records)?;
        self.head = head;
        if !records.is_empty() {
            crate::kill::at("agent-queued");
            (self.news)();
        }
        Ok(records.iter().map(|(_, record)| record.origin.end - record.origin.start).sum())
    }

    fn keep(&self, place: &mut Place, next: Place, records: &[(Hash, Record)]) -> Result<(), Failure> {
        locked(&self.queue).keep(records, &next)?;
        *place = next;
        Ok(())
    }

    /// Adds a look to what is known of a source. A generation's first look is put on disk at once,
    /// so that an agent started again knows in which generation it last looked.
    fn note(&self, place: &mut Place, generation: Option<Id>, end: u64) -> Result<(), Failure> {
        let mut next = place.clone();
        record::look(&mut next.stretches, generation, end);
        let last = |place: &Place| place.stretches.last().map(|last| last.generation);
        if last(&next) == last(place) {
            *place = next;
            return Ok(());
        }
        self.keep(place, next, &[])
    }
}

/// Splits bytes into lines: their lengths, and whether a newline (counted in the length) ends them.
fn lines(bytes: &[u8], last: bool) -> Vec<(usize, bool)> {
    let mut found = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let near = &rest[..rest.len().min(LONGEST)];
        let line = match near.iter().position(|byte| *byte == b'\n') {
            Some(at) => (at + 1, true),
            None if near.len() == LONGEST || last => (near.len(), false),
            None => break,
        };
        found.push(line);
        rest = &rest[line.0..];
    }
    found
}

struct Pipe {
    pipe: File,
    /// Where `tee` puts what it shows of the pipe without taking it out.
    shown: (File, File),
    /// `forklore run`, which alone takes bytes out of the pipe, when told that they are on disk.
    runner: Option<UnixStream>,
    waiting: bool,
    place: Place,
}

fn os(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(result) }
}

fn held(pipe: RawFd) -> io::Result<u64> {
    let mut held: libc::c_int = 0;
    // SAFETY: FIONREAD writes one int to a live int.
    os(unsafe { libc::ioctl(pipe, libc::FIONREAD, &mut held) })?;
    Ok(held.unsigned_abs().into())
}

pub fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut ends = [0; 2];
    // SAFETY: pipe2 writes two descriptors to a live array of two; both are ours alone.
    unsafe {
        os(libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC))?;
        Ok((OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])))
    }
}

/// Whether no one can write to the pipe any more.
fn closed(pipe: RawFd) -> io::Result<bool> {
    let mut asked = libc::pollfd { fd: pipe, events: 0, revents: 0 };
    // SAFETY: one live pollfd.
    os(unsafe { libc::poll(&mut asked, 1, 0) })?;
    Ok(asked.revents & libc::POLLHUP != 0)
}

impl Pipe {
    fn attach(desk: &Desk, attached: Attached) -> Result<Self, Failure> {
        let Attached { source, name, consumed, pipe, runner } = attached;
        let known = locked(&desk.queue).place(source)?;
        let mut place = known.unwrap_or_else(|| Place {
            source,
            name,
            file: None,
            alone: None,
            epoch: 0,
            taken: consumed,
            stretches: Vec::new(),
        });
        let (generation, held) = desk.look(|| self::held(pipe.as_raw_fd()))?;
        desk.note(&mut place, generation, consumed + held)?;
        let (read, write) = self::pipe()?;
        // SAFETY: plain fcntl calls on live descriptors; when it fails the pipe keeps its size.
        unsafe {
            let size = libc::fcntl(pipe.as_raw_fd(), libc::F_GETPIPE_SZ);
            libc::fcntl(write.as_raw_fd(), libc::F_SETPIPE_SZ, size);
        }
        let mut pipe = Self {
            pipe: File::from(pipe),
            shown: (File::from(read), File::from(write)),
            runner: Some(runner),
            waiting: false,
            place,
        };
        // What an agent before this one put on disk, but did not live to have taken out.
        pipe.take_out(0)?;
        Ok(pipe)
    }

    /// The first `length` bytes in the pipe, which stay there.
    fn show(&mut self, length: u64) -> io::Result<Vec<u8>> {
        // SAFETY: tee works on two live pipe descriptors and no memory of ours.
        let shown = unsafe {
            libc::tee(
                self.pipe.as_raw_fd(),
                self.shown.1.as_raw_fd(),
                usize::try_from(length).unwrap_or(usize::MAX),
                libc::SPLICE_F_NONBLOCK,
            )
        };
        let Ok(shown) = usize::try_from(shown) else { return Err(io::Error::last_os_error()) };
        let mut bytes = vec![0; shown];
        self.shown.0.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    /// Has the bytes before `place.taken`, which are on disk now, taken out of the pipe.
    fn take_out(&mut self, length: u64) -> io::Result<()> {
        if let Some(runner) = &mut self.runner {
            if runner.write_all(&self.place.taken.to_le_bytes()).is_ok() {
                self.waiting = true;
                return Ok(());
            }
            self.runner = None;
        }
        io::copy(&mut (&self.pipe).take(length), &mut io::sink())?;
        Ok(())
    }

    /// Whether the runner did what it was told. It is never waited for.
    fn answered(&mut self) -> bool {
        let Some(runner) = &mut self.runner else { return true };
        let mut answer = [0; 8];
        match runner.read(&mut answer) {
            Ok(0) => {}
            Ok(_) => {
                self.waiting = false;
                return true;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return !self.waiting,
            Err(_) => {}
        }
        // The runner is gone, and the app may still write. From now on the bytes are taken out here.
        self.runner = None;
        if std::mem::take(&mut self.waiting) {
            // It was killed between being told and answering: whether the last lines are still in
            // the pipe cannot be known, so nothing more is claimed about where a line is.
            self.place.epoch += 1;
            self.place.taken = 0;
            self.place.stretches.clear();
        }
        true
    }

    fn step(&mut self, desk: &mut Desk) -> Result<Step, Failure> {
        if !self.answered() {
            return Ok(Step::Idle);
        }
        let closed = closed(self.pipe.as_raw_fd())?;
        let (generation, held) = desk.look(|| held(self.pipe.as_raw_fd()))?;
        let end = self.place.taken + held;
        desk.note(&mut self.place, generation, end)?;
        if held == 0 {
            if !closed {
                return Ok(Step::Idle);
            }
            if let Some(runner) = &mut self.runner {
                let _ = runner.write_all(&FINISHED.to_le_bytes());
            }
            return Ok(Step::Finished);
        }
        if !desk.room {
            return Ok(Step::Idle);
        }
        let bytes = self.show(held.min(PIECE))?;
        let last = closed && bytes.len() as u64 == held;
        let took = desk.take(&mut self.place, &bytes, last)?;
        if took == 0 {
            return Ok(Step::Idle);
        }
        self.take_out(took)?;
        Ok(Step::Took)
    }
}

struct Followed {
    path: String,
    file: Option<File>,
    place: Place,
    /// Since when another file has been at the path, and this one has not grown.
    replaced: Option<Instant>,
    /// The folder was searched for the file that was read last, and it is not there.
    missed: bool,
}

impl Followed {
    fn new(desk: &Desk, path: String) -> Result<Self, Failure> {
        let place = locked(&desk.queue).file(&path)?.unwrap_or_else(|| Place {
            source: record::random(),
            name: path.clone(),
            file: None,
            alone: None,
            epoch: 0,
            taken: 0,
            stretches: Vec::new(),
        });
        Ok(Self { path, file: None, place, replaced: None, missed: false })
    }

    /// What comes next is read from the beginning of a file. `none_yet` is the generation in which
    /// it is proved that none of it was written yet: a later one may have been copied since.
    fn again(&mut self, file: Option<Identity>, none_yet: Option<Id>) {
        self.place.file = file;
        self.place.epoch += 1;
        self.place.taken = 0;
        self.begin(none_yet);
    }

    fn begin(&mut self, none_yet: Option<Id>) {
        self.place.stretches = none_yet
            .map(|generation| Stretch { generation: Some(generation), end: 0, maybe_old: false })
            .into_iter()
            .collect();
    }

    /// The generation a file was certainly made in or after. That it was not at the path proves
    /// nothing: it may have been written elsewhere before a copy, and moved here since.
    fn made_in(&self, file: Identity) -> Option<Id> {
        let alone = self.place.alone?;
        (file.born? > alone.by).then_some(alone.generation)
    }

    /// Notes this generation as one in which no file was at the path but the one that is read.
    fn alone(&mut self, desk: &mut Desk, generation: Option<Id>) -> Result<(), Failure> {
        let by = desk.clock.latest();
        if generation == self.place.alone.map(|alone| alone.generation) {
            return Ok(());
        }
        let by = self.place.alone.map_or(by, |before| before.by.max(by));
        let alone = generation.map(|generation| Alone { generation, by });
        desk.keep(&mut self.place.clone(), Place { alone, ..self.place.clone() }, &[])?;
        self.place.alone = alone;
        Ok(())
    }

    /// The file that was read last, when it was moved within its folder while no agent ran.
    fn moved(&self, known: Identity) -> io::Result<Option<File>> {
        let folder = Path::new(&self.path).parent().unwrap_or(Path::new("/"));
        for entry in std::fs::read_dir(folder)?.flatten() {
            // Only a file with the same number is opened: opening a pipe would wait for its writer.
            if known.born.is_none() || entry.ino() != known.inode || !entry.file_type()?.is_file() {
                continue;
            }
            let Ok(file) = File::open(entry.path()) else { continue };
            if identity(&file)? == known {
                return Ok(Some(file));
            }
        }
        Ok(None)
    }

    /// Whether another file has taken this one's path. While none has, this generation is noted as
    /// one in which nothing of the next file was written.
    fn replaced(&mut self, desk: &mut Desk) -> Result<bool, Failure> {
        let mut other = false;
        let path = CString::new(self.path.as_str())?;
        let (generation, _) = desk.look(|| {
            other = match stat(libc::AT_FDCWD, &path, 0) {
                Ok(at) => Some(at) != self.place.file,
                Err(error) if error.kind() == ErrorKind::NotFound => false,
                Err(error) => return Err(error),
            };
            Ok(0)
        })?;
        if !other {
            self.alone(desk, generation)?;
        }
        Ok(other)
    }

    fn open(&mut self, desk: &mut Desk) -> Result<bool, Failure> {
        let mut opened = None;
        let (generation, _) = desk.look(|| {
            opened = match File::open(&self.path) {
                Ok(file) => Some(file),
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            Ok(0)
        })?;
        let found = opened.as_ref().map(identity).transpose()?;
        // An agent of the first version did not note when the file was made.
        self.place.file = self.place.file.map(|known| match found {
            Some(found)
                if known.born.is_none() && (known.device, known.inode) == (found.device, found.inode) =>
            {
                found
            }
            _ => known,
        });
        match self.place.file {
            Some(known) if found != Some(known) => {
                // Replaced while no agent ran. What is left of the old file comes first; then it is
                // let go like any other that was replaced.
                if !self.missed {
                    if let Some(old) = self.moved(known)? {
                        self.file = Some(old);
                        return Ok(true);
                    }
                    self.missed = true;
                }
                if let Some(found) = found {
                    eprintln!(
                        "{} was replaced while no agent ran, and the old file is not in its folder: \
                         what was left of it is not read",
                        self.path
                    );
                    self.again(Some(found), self.made_in(found));
                }
            }
            Some(_) => {}
            None => match found {
                None => self.alone(desk, generation)?,
                Some(found) => {
                    self.place.file = Some(found);
                    self.begin(self.made_in(found));
                }
            },
        }
        self.missed &= opened.is_none();
        self.file = opened;
        Ok(self.file.is_some())
    }

    fn step(&mut self, desk: &mut Desk) -> Result<Step, Failure> {
        if self.file.is_none() && !self.open(desk)? {
            return Ok(Step::Idle);
        }
        let Some(file) = &self.file else { return Ok(Step::Idle) };
        let (generation, size) = desk.look(|| Ok(file.metadata()?.len()))?;
        if size < self.place.taken {
            // Emptied after the last look at it.
            let last = self.place.stretches.last().and_then(|last| last.generation);
            self.again(self.place.file, last);
        }
        desk.note(&mut self.place, generation, size)?;

        let other = self.replaced(desk)?;
        if !desk.room {
            // The file is held on to as well, so that nothing in it is missed.
            return Ok(Step::Idle);
        }
        let let_go = other && self.replaced.is_some_and(|since| since.elapsed() > REPLACED);
        let left = size.saturating_sub(self.place.taken);
        let Some(file) = &self.file else { return Ok(Step::Idle) };
        let mut bytes = vec![0; usize::try_from(left.min(PIECE))?];
        let read = file.read_at(&mut bytes, self.place.taken)?;
        bytes.truncate(read);
        let took = desk.take(&mut self.place, &bytes, let_go && read as u64 == left)?;
        if took > 0 {
            self.replaced = None;
            return Ok(Step::Took);
        }
        if let_go {
            self.file = None;
            self.replaced = None;
            self.again(None, None);
            return Ok(Step::Took);
        }
        if other && self.replaced.is_none() {
            self.replaced = Some(Instant::now());
        }
        Ok(Step::Idle)
    }
}

/// Asked of the kernel itself: with musl, the standard library does not say when a file was made.
fn stat(folder: RawFd, path: &CStr, how: libc::c_int) -> io::Result<Identity> {
    // SAFETY: statx reads a live C string and writes to a live struct.
    let (done, found) = unsafe {
        let mut found = std::mem::zeroed::<libc::statx>();
        let asked = libc::STATX_INO | libc::STATX_BTIME;
        (libc::statx(folder, path.as_ptr(), how, asked, &mut found), found)
    };
    os(done)?;
    let born = found.stx_mask & libc::STATX_BTIME != 0;
    let nanos = found.stx_btime.tv_sec.cast_unsigned() * 1_000_000_000 + u64::from(found.stx_btime.tv_nsec);
    Ok(Identity {
        device: libc::makedev(found.stx_dev_major, found.stx_dev_minor),
        inode: found.stx_ino,
        born: born.then_some(nanos),
    })
}

fn identity(file: &File) -> io::Result<Identity> {
    stat(file.as_raw_fd(), c"", libc::AT_EMPTY_PATH)
}

enum Source {
    Pipe(Pipe),
    File(Followed),
}

impl Source {
    fn step(&mut self, desk: &mut Desk) -> Result<Step, Failure> {
        match self {
            Self::Pipe(pipe) => pipe.step(desk),
            Self::File(file) => file.step(desk),
        }
    }
}

pub struct Taker {
    desk: Desk,
    sources: Vec<Source>,
    generation: Option<Id>,
    /// The last thing that went wrong, said once.
    said: String,
}

impl Taker {
    pub fn new(
        queue: Arc<Mutex<Queue>>,
        id: Arc<dyn Generation>,
        news: Box<dyn Fn() + Send>,
    ) -> Result<Self, Failure> {
        let head = locked(&queue).head()?;
        let desk = Desk { queue, id, head, news, room: true, clock: Clock::default() };
        Ok(Self { desk, sources: Vec::new(), generation: None, said: String::new() })
    }

    pub fn work(mut self, orders: &Receiver<Order>) {
        let mut wait = Duration::ZERO;
        loop {
            match orders.recv_timeout(wait) {
                Ok(order) => self.order(order),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            wait = if self.pass() { Duration::ZERO } else { IDLE };
        }
    }

    fn order(&mut self, order: Order) {
        match order {
            Order::Follow(paths) => {
                self.sources
                    .retain(|source| !matches!(source, Source::File(file) if !paths.contains(&file.path)));
                for path in paths {
                    if self
                        .sources
                        .iter()
                        .any(|source| matches!(source, Source::File(file) if file.path == path))
                    {
                        continue;
                    }
                    match Followed::new(&self.desk, path) {
                        Ok(file) => self.sources.push(Source::File(file)),
                        Err(error) => self.say(&error),
                    }
                }
            }
            Order::Attach(attached) => match Pipe::attach(&self.desk, attached) {
                Ok(pipe) => self.sources.push(Source::Pipe(pipe)),
                Err(error) => self.say(&error),
            },
            Order::Pass(done) => {
                while self.pass() {}
                let _ = done.send(());
            }
        }
    }

    /// Goes once over every source. True when anything was taken.
    pub fn pass(&mut self) -> bool {
        let life = self.desk.id.life();
        let generation = life.map(|life| life.id);
        if generation != self.generation {
            let noted = life.map_or(Ok(true), |life| locked(&self.desk.queue).live(life));
            match noted {
                Ok(_) => {
                    self.generation = generation;
                    (self.desk.news)();
                }
                Err(error) => self.say(&error),
            }
        }
        let room = locked(&self.desk.queue).room().unwrap_or(true);
        if room != self.desk.room {
            eprintln!(
                "{}",
                if room {
                    "there is room on the disk again: lines are taken on"
                } else {
                    "the disk is nearly full: lines wait in the pipe or the file until there is room"
                }
            );
            self.desk.room = room;
        }
        self.desk.clock.latest();
        let mut took = false;
        let mut sources = std::mem::take(&mut self.sources);
        sources.retain_mut(|source| match source.step(&mut self.desk) {
            Ok(Step::Idle) => true,
            Ok(Step::Took) => {
                took = true;
                true
            }
            Ok(Step::Finished) => false,
            Err(error) => {
                self.say(&error);
                true
            }
        });
        self.sources = sources;
        took
    }

    fn say(&mut self, error: &Failure) {
        let error = error.to_string();
        if self.said != error {
            eprintln!("{error}");
            self.said = error;
        }
    }
}

#[cfg(test)]
mod tests;
