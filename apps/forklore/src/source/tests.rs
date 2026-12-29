use std::os::fd::AsFd;
use std::path::{Path, PathBuf};

use prost::Message;
use record::doubt;

use super::*;
use crate::proto::forklore as wire;

struct Ids(Mutex<Option<Id>>);

impl Generation for Ids {
    fn life(&self) -> Option<generation::Life> {
        self.0.lock().unwrap().map(|id| generation::Life { id, number: 0 })
    }
}

struct Machine {
    directory: tempfile::TempDir,
    id: Arc<Ids>,
}

fn machine() -> Machine {
    Machine { directory: tempfile::tempdir().unwrap(), id: Arc::new(Ids(Mutex::new(Some([1; 16])))) }
}

impl Machine {
    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn agent(&self) -> Taker {
        let queue = Arc::new(Mutex::new(Queue::open(&self.path("queue.db")).unwrap()));
        Taker::new(queue, Arc::clone(&self.id) as Arc<dyn Generation>, Box::new(|| {})).unwrap()
    }

    fn follow(&self, agent: &mut Taker) -> PathBuf {
        let log = self.path("app.log");
        agent.order(Order::Follow(vec![log.to_str().unwrap().to_owned()]));
        log
    }

    fn copied(&self) {
        *self.id.0.lock().unwrap() = Some([2; 16]);
    }
}

fn write(path: &Path, text: &str) {
    let mut file = File::options().append(true).create(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn all(agent: &mut Taker) -> Vec<wire::Record> {
    while agent.pass() {}
    let records = locked(&agent.desk.queue).oldest().unwrap();
    records.iter().map(|record| wire::Record::decode(record.as_slice()).unwrap()).collect()
}

fn bodies(agent: &mut Taker) -> Vec<String> {
    all(agent).into_iter().map(|record| String::from_utf8(record.body).unwrap()).collect()
}

fn doubts(agent: &mut Taker) -> Vec<(String, u8)> {
    let one =
        |record: wire::Record| (String::from_utf8(record.body).unwrap(), u8::try_from(record.doubt).unwrap());
    all(agent).into_iter().map(one).collect()
}

#[test]
fn lines_are_split_alike_however_much_is_read() {
    assert_eq!(lines(b"a\n\nbc", false), [(2, true), (1, true)]);
    assert_eq!(lines(b"a\n\nbc", true), [(2, true), (1, true), (2, false)]);
    let long = [vec![b'x'; LONGEST + 5], b"\ny\n".to_vec()].concat();
    let whole = lines(&long, false);
    assert_eq!(whole, [(LONGEST, false), (6, true), (2, true)]);
    assert_eq!(lines(&long[..LONGEST], false), whole[..1]);
    assert_eq!(lines(&long[..LONGEST - 1], false), []);
}

#[test]
fn a_file_is_followed_over_a_restart_of_the_agent() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    assert!(bodies(&mut agent).is_empty());
    a_moment();
    write(&log, "one\ntwo\nthr");
    assert_eq!(bodies(&mut agent), ["one", "two"]);
    drop(agent);
    write(&log, "ee\nfour\n");
    let mut agent = machine.agent();
    machine.follow(&mut agent);
    let records = all(&mut agent);
    let bodies: Vec<_> = records.iter().map(|record| record.body.as_slice()).collect();
    assert_eq!(bodies, [&b"one"[..], b"two", b"three", b"four"]);
    assert!(records.iter().all(|record| record.doubt == 0));
    for pair in records.windows(2) {
        let hash = crate::wire::from_wire(pair[0].clone()).unwrap().hash();
        assert_eq!(pair[1].parent, hash);
    }
}

#[test]
fn a_file_that_was_emptied_or_replaced_is_read_from_its_beginning() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    agent.pass();
    write(&log, "one\ntwo\n");
    assert_eq!(bodies(&mut agent).len(), 2);
    File::create(&log).unwrap();
    write(&log, "one\n");
    assert_eq!(bodies(&mut agent), ["one", "two", "one"]);
    std::fs::rename(&log, machine.path("app.log.1")).unwrap();
    write(&machine.path("app.log.1"), "late\nend");
    write(&log, "new\n");
    let until = Instant::now() + Duration::from_secs(5);
    while bodies(&mut agent).len() < 6 && Instant::now() < until {
        std::thread::sleep(IDLE);
    }
    let records = all(&mut agent);
    let bodies: Vec<_> = records.iter().map(|record| record.body.as_slice()).collect();
    assert_eq!(bodies, [&b"one"[..], b"two", b"one", b"late", b"end", b"new"]);
    assert_eq!(records.iter().map(|record| record.epoch).collect::<Vec<_>>(), [0, 0, 1, 1, 1, 2]);
}

#[test]
fn what_was_in_a_file_before_the_agent_looked_is_in_doubt() {
    let machine = machine();
    let mut agent = machine.agent();
    write(&machine.path("app.log"), "old\n");
    let log = machine.follow(&mut agent);
    agent.pass();
    write(&log, "new\n");
    assert_eq!(doubts(&mut agent), [("old".into(), doubt::MAYBE_OLD), ("new".into(), 0)]);
}

#[test]
fn lines_no_look_saw_before_the_copy_are_kept_in_doubt() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    agent.pass();
    a_moment();
    write(&log, "seen\n");
    agent.pass();
    write(&log, "unseen\n");
    machine.copied();
    agent.pass();
    write(&log, "after\n");
    let expected = [("seen", 0), ("unseen", doubt::MAYBE_OLD), ("after", 0)];
    assert_eq!(doubts(&mut agent), expected.map(|(body, doubt)| (body.to_owned(), doubt)));
}

/// Until the lines are there, or for long enough for an old file to be let go.
fn wait_for(agent: &mut Taker, lines: usize) -> Vec<(String, u8)> {
    let until = Instant::now() + REPLACED * 3;
    while doubts(agent).len() < lines && Instant::now() < until {
        std::thread::sleep(IDLE);
    }
    doubts(agent)
}

/// Long enough for a file made after it to have a later birth time than one made before it.
fn a_moment() {
    std::thread::sleep(Duration::from_millis(20));
}

/// Written before the copy, where no agent looks, and moved into place after it.
#[test]
fn a_file_moved_into_place_after_the_copy_is_in_doubt() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    agent.pass();
    a_moment();
    write(&machine.path("staged"), "early\n");
    machine.copied();
    agent.pass();
    std::fs::rename(machine.path("staged"), &log).unwrap();
    agent.pass();
    write(&log, "after\n");
    assert_eq!(doubts(&mut agent), [("early".into(), doubt::MAYBE_OLD), ("after".into(), 0)]);
}

#[test]
fn a_file_moved_over_the_log_after_the_copy_is_in_doubt() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    File::create(&log).unwrap();
    agent.pass();
    a_moment();
    write(&log, "first\n");
    write(&machine.path("staged"), "early\n");
    agent.pass();
    machine.copied();
    agent.pass();
    std::fs::rename(machine.path("staged"), &log).unwrap();
    assert_eq!(wait_for(&mut agent, 2).last(), Some(&("early".into(), doubt::MAYBE_OLD)));
    write(&log, "after\n");
    assert_eq!(wait_for(&mut agent, 3)[2], ("after".into(), 0));
}

#[test]
fn a_file_made_elsewhere_after_the_copy_is_in_no_doubt() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    agent.pass();
    machine.copied();
    agent.pass();
    a_moment();
    write(&machine.path("staged"), "own\n");
    std::fs::rename(machine.path("staged"), &log).unwrap();
    assert_eq!(doubts(&mut agent), [("own".into(), 0)]);
}

/// The log grows and is then replaced, and no agent runs meanwhile.
fn replaced_unseen(machine: &Machine, log: &Path) {
    write(log, "rest\nend");
    std::fs::rename(log, machine.path("app.log.1")).unwrap();
    a_moment();
    write(log, "new\n");
}

#[test]
fn the_rest_of_a_file_replaced_while_no_agent_ran_is_read_first() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    agent.pass();
    a_moment();
    write(&log, "one\n");
    assert_eq!(bodies(&mut agent), ["one"]);
    drop(agent);
    replaced_unseen(&machine, &log);
    let mut agent = machine.agent();
    machine.follow(&mut agent);
    let expected = ["one", "rest", "end", "new"].map(|body| (body.to_owned(), 0));
    assert_eq!(wait_for(&mut agent, 4), expected);
}

#[test]
fn a_file_that_an_older_agent_followed_is_known_again() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    write(&log, "one\n");
    agent.pass();
    drop(agent);
    // As that agent left it.
    let queue = rusqlite::Connection::open(machine.path("queue.db")).unwrap();
    queue.execute_batch("UPDATE sources SET born = NULL, alone_by = NULL").unwrap();
    write(&log, "two\n");
    let mut agent = machine.agent();
    machine.follow(&mut agent);
    assert_eq!(bodies(&mut agent), ["one", "two"]);
}

#[test]
fn the_rest_is_read_before_the_app_has_made_its_new_file() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    agent.pass();
    a_moment();
    write(&log, "one\n");
    agent.pass();
    drop(agent);
    write(&log, "rest\n");
    std::fs::rename(&log, machine.path("app.log.1")).unwrap();
    let mut agent = machine.agent();
    machine.follow(&mut agent);
    assert_eq!(bodies(&mut agent), ["one", "rest"]);
    a_moment();
    write(&log, "new\n");
    assert_eq!(wait_for(&mut agent, 3).last(), Some(&("new".into(), 0)));
}

/// A copy cannot tell which side of the copy the rest was written on.
#[test]
fn the_rest_of_a_replaced_file_is_in_doubt_after_a_copy() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    agent.pass();
    a_moment();
    write(&log, "one\n");
    agent.pass();
    drop(agent);
    replaced_unseen(&machine, &log);
    machine.copied();
    let mut agent = machine.agent();
    machine.follow(&mut agent);
    let doubts: Vec<u8> = wait_for(&mut agent, 4).into_iter().map(|(_, doubt)| doubt).collect();
    assert_eq!(doubts, [0, doubt::MAYBE_OLD, doubt::MAYBE_OLD, doubt::MAYBE_OLD]);
}

/// Files are stamped with a clock that may be set back, and the proof must not follow it.
#[test]
fn a_clock_that_is_set_back_does_not_make_the_latest_time_earlier() {
    let mut clock = Clock::default();
    assert_eq!(clock.shown(1_000, 100), 1_000);
    assert_eq!(clock.shown(700, 200), 1_100);
    assert_eq!(clock.shown(2_000, 300), 2_000);
}

/// Another file with the old one's number is not the old one: numbers are used again.
#[test]
fn a_file_with_only_the_old_ones_number_is_not_taken_for_it() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    agent.pass();
    a_moment();
    write(&log, "one\n");
    agent.pass();
    drop(agent);
    let known = identity(&File::open(&log).unwrap()).unwrap();
    std::fs::remove_file(&log).unwrap();
    a_moment();
    // The same number, or none to test: how a filesystem gives them is its own affair.
    for n in 0..200 {
        write(&machine.path(&format!("other.{n}")), "not the log's\n");
    }
    let again = (0..200).any(|n| {
        let other = identity(&File::open(machine.path(&format!("other.{n}"))).unwrap()).unwrap();
        (other.device, other.inode) == (known.device, known.inode)
    });
    write(&log, "new\n");
    let mut agent = machine.agent();
    machine.follow(&mut agent);
    assert_eq!(wait_for(&mut agent, 2).last().unwrap().0, "new", "number used again: {again}");
}

/// The log is renamed and the app writes to a new one, which no look finds before the copy.
fn rotated(machine: &Machine, log: &Path) {
    write(log, "old\n");
    std::fs::rename(log, machine.path("app.log.1")).unwrap();
    a_moment();
    write(log, "new\n");
}

#[test]
fn a_new_file_written_before_the_copy_is_in_doubt_when_the_copy_lets_the_old_one_go() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    File::create(&log).unwrap();
    agent.pass();
    write(&log, "first\n");
    agent.pass();
    rotated(&machine, &log);
    agent.pass();
    machine.copied();
    let lines = wait_for(&mut agent, 3);
    assert_eq!(lines, [("first".into(), 0), ("old".into(), 0), ("new".into(), doubt::MAYBE_OLD)]);
    // What the copy writes to it from now on is its own.
    write(&log, "after\n");
    assert_eq!(wait_for(&mut agent, 4)[3], ("after".into(), 0));
}

#[test]
fn a_new_file_written_before_the_copy_is_in_doubt_after_a_restart_of_the_copys_agent() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    File::create(&log).unwrap();
    agent.pass();
    rotated(&machine, &log);
    machine.copied();
    // The copy's agent looks at the old file, and is killed before it lets it go.
    agent.pass();
    drop(agent);
    let mut agent = machine.agent();
    machine.follow(&mut agent);
    assert_eq!(wait_for(&mut agent, 2).last(), Some(&("new".into(), doubt::MAYBE_OLD)));
}

#[test]
fn a_file_replaced_without_a_copy_is_in_no_doubt() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    File::create(&log).unwrap();
    agent.pass();
    rotated(&machine, &log);
    assert_eq!(wait_for(&mut agent, 2), [("old".into(), 0), ("new".into(), 0)]);
}

#[test]
fn an_agent_killed_before_a_copy_does_not_vouch_for_what_it_finds() {
    let machine = machine();
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    agent.pass();
    drop(agent);
    write(&log, "unseen\n");
    machine.copied();
    let mut agent = machine.agent();
    machine.follow(&mut agent);
    assert_eq!(doubts(&mut agent), [("unseen".into(), doubt::MAYBE_OLD)]);
}

#[test]
fn without_an_id_every_line_is_kept_and_in_doubt() {
    let machine = machine();
    *machine.id.0.lock().unwrap() = None;
    let mut agent = machine.agent();
    let log = machine.follow(&mut agent);
    agent.pass();
    write(&log, "one\n");
    agent.pass();
    write(&log, "two\n");
    let doubt = doubt::NO_ID | doubt::MAYBE_OLD;
    assert_eq!(doubts(&mut agent), [("one".into(), doubt), ("two".into(), doubt)]);
}

/// The runner's side of one pipe, moved by hand.
struct Runner {
    pipe: OwnedFd,
    consumed: u64,
    agent: UnixStream,
}

fn attach(agent: &mut Taker, pipe: OwnedFd, consumed: u64) -> Runner {
    let (mut mine, theirs) = UnixStream::pair().unwrap();
    crate::attach::give(&mut mine, [9; 16], "stdout", consumed, pipe.as_fd()).unwrap();
    let attached = crate::attach::receive(theirs).unwrap();
    attached.runner.set_nonblocking(true).unwrap();
    agent.order(Order::Attach(attached));
    Runner { pipe, consumed, agent: mine }
}

impl Runner {
    /// Does what the agent says next, and answers how far that was.
    fn turn(&mut self) -> u64 {
        let mut up_to = [0; 8];
        self.agent.read_exact(&mut up_to).unwrap();
        let up_to = u64::from_le_bytes(up_to);
        if up_to != FINISHED {
            let mut pipe = File::from(self.pipe.try_clone().unwrap());
            io::copy(&mut (&mut pipe).take(up_to - self.consumed), &mut io::sink()).unwrap();
            self.consumed = up_to;
            self.agent.write_all(&up_to.to_le_bytes()).unwrap();
        }
        up_to
    }
}

#[test]
fn a_pipe_loses_and_repeats_nothing_when_the_agent_is_killed_before_it_is_emptied() {
    let machine = machine();
    let mut agent = machine.agent();
    let (read, write) = pipe().unwrap();
    let mut app = File::from(write);
    let mut runner = attach(&mut agent, read, 0);
    assert_eq!(runner.turn(), 0);
    app.write_all(b"one\ntwo\nthr").unwrap();
    assert_eq!(bodies(&mut agent), ["one", "two"]);
    // On disk, but still in the pipe: the runner was told, and the agent dies before it answers.
    let pipe = runner.pipe.try_clone().unwrap();
    drop((agent, runner));
    let mut agent = machine.agent();
    let mut runner = attach(&mut agent, pipe, 0);
    assert_eq!(runner.turn(), 8);
    app.write_all(b"ee\nend").unwrap();
    assert_eq!(bodies(&mut agent), ["one", "two", "three"]);
    assert_eq!(runner.turn(), 14);
    drop(app);
    let records = all(&mut agent);
    assert_eq!(records.last().unwrap().body, b"end");
    assert!(!records.last().unwrap().newline);
    assert!(records.iter().all(|record| record.doubt == 0));
    assert_eq!(runner.turn(), 17);
    agent.pass();
    assert_eq!(runner.turn(), FINISHED);
    assert!(agent.sources.is_empty());
}

#[test]
fn a_pipe_is_read_on_when_its_runner_is_killed() {
    let machine = machine();
    let mut agent = machine.agent();
    let (read, write) = pipe().unwrap();
    let mut app = File::from(write);
    let mut runner = attach(&mut agent, read, 0);
    runner.turn();
    drop(runner);
    for n in 0..3 {
        writeln!(app, "line {n}").unwrap();
        agent.pass();
    }
    assert_eq!(bodies(&mut agent), ["line 0", "line 1", "line 2"]);
}

#[test]
fn a_line_longer_than_the_pipe_does_not_hold_it_up() {
    let machine = machine();
    let mut agent = machine.agent();
    let (read, write) = pipe().unwrap();
    let mut runner = attach(&mut agent, read, 0);
    runner.turn();
    let writer = std::thread::spawn(move || {
        let mut app = File::from(write);
        app.write_all(&vec![b'x'; 300_000]).unwrap();
        app.write_all(b"\n").unwrap();
    });
    let turns = std::thread::spawn(move || while runner.turn() != FINISHED {});
    let until = Instant::now() + Duration::from_secs(20);
    while !agent.sources.is_empty() && Instant::now() < until {
        agent.pass();
    }
    turns.join().unwrap();
    writer.join().unwrap();
    let records = all(&mut agent);
    assert_eq!(records.iter().map(|record| record.body.len()).sum::<usize>(), 300_000);
    assert_eq!(records.iter().filter(|record| record.newline).count(), 1);
}
