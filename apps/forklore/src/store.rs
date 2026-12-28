//! The collector's store: every record of every machine, in one SQLite file.
//!
//! Nothing is ever dropped. A record that is there already is known by its hash. A line that two
//! records provably both hold is shown once: the later record stays, as a link of its machine's
//! chain, and points at the one that stands for the line. Everything else is kept and shown.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prost::Message;
use record::{Hash, Id, NO_PARENT, Origin, Record};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, Transaction, params};

use crate::Failure;
use crate::proto::forklore::{self as proto, PullAnswer};
use crate::wire;

pub struct Store {
    db: Connection,
}

/// A machine as virtax names it.
pub struct Machine {
    pub id: String,
    pub name: String,
    /// The point it was started from.
    pub point: Option<String>,
}

/// A record as it is stored.
#[derive(Debug, Clone)]
pub struct Stored {
    pub hash: Hash,
    pub record: Record,
    /// The machine that sent it first.
    pub delivered_by: String,
    /// The record that stands for the same line, when it is provably the same.
    pub repeat_of: Option<Hash>,
}

impl Stored {
    /// The hash of the record that stands for its line.
    pub fn line(&self) -> Hash {
        self.repeat_of.unwrap_or(self.hash)
    }
}

/// What a machine wrote after a point was undone, and another went on from there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rollback {
    pub machine: String,
    pub point: String,
    pub successor: Option<String>,
}

#[derive(Debug, Default)]
pub struct Undone {
    pub rollbacks: Vec<Rollback>,
    /// The records that stand for undone lines.
    pub lines: HashSet<Hash>,
}

/// The machine, and those it comes from, nearest first.
pub fn line_of<'a>(members: &'a [Member], id: &'a str) -> Vec<&'a str> {
    let mut line = vec![id];
    while let Some(parent) = members
        .iter()
        .find(|member| Some(member.id.as_str()) == line.last().copied())
        .and_then(|member| member.parent.as_deref())
        && !line.contains(&parent)
    {
        line.push(parent);
    }
    line
}

/// A machine and the one it was copied from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub point: Option<String>,
    pub parent: Option<String>,
    /// There was a machine between the parent and this one that no agent noted, so the parent is
    /// only the nearest one that is known.
    pub missed: bool,
    /// When it last answered, in nanoseconds; none for one that only its copies tell of.
    pub heard: Option<u64>,
}

#[derive(Debug, Default)]
pub struct Checked {
    pub records: u64,
    pub lines: u64,
    pub repeats: u64,
    pub uncertain: u64,
    pub wrong: Vec<String>,
}

const COLUMNS: &str = "hash, parent, before, after, origin, source, epoch, start, end, doubt, nonce, \
                       monotonic, wall, stream, body, newline, delivered_by, repeat_of";

impl Store {
    pub fn open(path: &Path) -> Result<Self, Failure> {
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS records (
                 n INTEGER PRIMARY KEY AUTOINCREMENT,
                 hash BLOB NOT NULL,
                 -- Empty, but for a record without a generation id: that one does not say whose it
                 -- is, so an equal hash from another machine proves nothing, and both are kept.
                 holder TEXT NOT NULL,
                 parent BLOB NOT NULL, before BLOB, after BLOB,
                 origin BLOB, source BLOB NOT NULL, epoch INTEGER NOT NULL,
                 start INTEGER NOT NULL, end INTEGER NOT NULL,
                 doubt INTEGER NOT NULL, nonce BLOB NOT NULL,
                 monotonic INTEGER NOT NULL, wall INTEGER NOT NULL,
                 stream TEXT NOT NULL, body BLOB NOT NULL, newline INTEGER NOT NULL,
                 delivered_by TEXT NOT NULL, delivered_at INTEGER NOT NULL, repeat_of BLOB,
                 UNIQUE (hash, holder));
             CREATE INDEX IF NOT EXISTS origins ON records (origin, source, epoch, start);
             -- head: the machine's last record. heard: when it last answered.
             CREATE TABLE IF NOT EXISTS machines (
                 id TEXT PRIMARY KEY, name TEXT NOT NULL, point TEXT, head BLOB NOT NULL, heard INTEGER NOT NULL);
             -- Which machine a generation is, from pulls: the machine that virtax reached by its id
             -- answered with it. Should two machines ever answer with one, whose it is is not known.
             CREATE TABLE IF NOT EXISTS generations (
                 generation BLOB NOT NULL, machine TEXT NOT NULL, PRIMARY KEY (generation, machine));
             -- What each machine's memory says it lived through, oldest first, with the names init gave.
             CREATE TABLE IF NOT EXISTS lives (
                 machine TEXT NOT NULL, n INTEGER NOT NULL, generation BLOB NOT NULL, named TEXT,
                 number INTEGER NOT NULL,
                 PRIMARY KEY (machine, n));
             -- What people said was undone: what the machine wrote after the point. The successor is
             -- the machine that went on from there; none when it is not known yet.
             CREATE TABLE IF NOT EXISTS undone (
                 machine TEXT NOT NULL, point TEXT NOT NULL, successor TEXT, at INTEGER NOT NULL,
                 PRIMARY KEY (machine, point));",
        )?;
        Ok(Self { db })
    }

    /// Opens a store to read it only.
    pub fn read(path: &Path) -> Result<Self, Failure> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        db.pragma_update(None, "query_only", true)?;
        db.busy_timeout(Duration::from_secs(5))?;
        Ok(Self { db })
    }

    /// Opens a store that is there already, to note something in it beside the collector.
    pub fn note(path: &Path) -> Result<Self, Failure> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        db.pragma_update(None, "synchronous", "FULL")?;
        db.busy_timeout(Duration::from_secs(5))?;
        Ok(Self { db })
    }

    /// Notes that what `machine` wrote after `point` is undone.
    pub fn undo(&self, machine: &str, point: &str, successor: Option<&str>) -> Result<(), Failure> {
        self.db.execute(
            "INSERT INTO undone (machine, point, successor, at) VALUES (?, ?, ?, ?)
             ON CONFLICT DO UPDATE SET successor = coalesce(excluded.successor, successor)",
            params![machine, point, successor, now()],
        )?;
        Ok(())
    }

    /// Takes such a note back. False when there was none.
    pub fn redo(&self, machine: &str, point: &str) -> Result<bool, Failure> {
        let gone =
            self.db.execute("DELETE FROM undone WHERE machine = ? AND point = ?", params![machine, point])?;
        Ok(gone > 0)
    }

    /// Stores what a machine answered. It is synced to disk once this returns, with the hash of the
    /// last record, which the machine can then let go of; none when there was no record.
    pub fn take(&mut self, machine: &Machine, answer: PullAnswer) -> Result<Option<Hash>, Failure> {
        let tx = self.db.transaction()?;
        if let Some(generation) = &answer.generation {
            let generation = wire::id(generation)?;
            tx.execute(
                "INSERT OR IGNORE INTO generations (generation, machine) VALUES (?, ?)",
                params![generation, machine.id],
            )?;
        }
        tx.execute("DELETE FROM lives WHERE machine = ?", [&machine.id])?;
        for (n, life) in answer.lives.iter().enumerate() {
            tx.execute(
                "INSERT INTO lives (machine, n, generation, named, number) VALUES (?, ?, ?, ?, ?)",
                params![
                    machine.id,
                    i64::try_from(n)?,
                    wire::id(&life.generation)?,
                    life.machine,
                    life.number.cast_signed()
                ],
            )?;
        }
        let mut last = None;
        for record in answer.records {
            let record = wire::from_wire(proto::Record::decode(record.as_slice())?)?;
            if last.is_some_and(|last| last != record.parent) {
                return Err("a record does not follow the one before it".into());
            }
            last = Some(put(&tx, &record, &machine.id)?);
        }
        let head = match last {
            Some(last) => last,
            None => wire::hash(&answer.head)?,
        };
        tx.execute(
            "INSERT OR REPLACE INTO machines (id, name, point, head, heard) VALUES (?, ?, ?, ?, ?)",
            params![machine.id, machine.name, machine.point, head, now()],
        )?;
        if last.is_some() {
            crate::kill::at("collector-storing");
        }
        tx.commit()?;
        Ok(last)
    }

    fn records(&self, rest: &str, with: impl rusqlite::Params) -> Result<Vec<Stored>, Failure> {
        let mut asked = self.db.prepare_cached(&format!("SELECT {COLUMNS} FROM records {rest}"))?;
        let found = asked.query_map(with, stored)?;
        Ok(found.collect::<Result<_, _>>()?)
    }

    /// Every line of every machine, each once, in the order they came.
    pub fn all(&self) -> Result<Vec<Stored>, Failure> {
        self.records("WHERE repeat_of IS NULL ORDER BY n", [])
    }

    /// Every record in the order it came, repeats too, and each machine's last one.
    pub fn everything(&self) -> Result<(Vec<Stored>, HashMap<String, Hash>), Failure> {
        let mut asked = self.db.prepare("SELECT id, head FROM machines")?;
        let heads = asked.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok((self.records("ORDER BY n", [])?, heads.collect::<Result<_, _>>()?))
    }

    /// For a store saved from a test run: the run's address, and what it shows.
    pub fn recorded(&self) -> Result<Option<(String, String)>, Failure> {
        let there: bool = self.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'recorded')",
            [],
            |row| row.get(0),
        )?;
        if !there {
            return Ok(None);
        }
        let asked =
            self.db.query_row("SELECT run, about FROM recorded", [], |row| Ok((row.get(0)?, row.get(1)?)));
        Ok(asked.optional()?)
    }

    /// A machine's whole history: from its last record back, parent by parent, to the first record
    /// of the machine its line of copies began with. False when a parent is missing on the way.
    pub fn history(&self, machine: &str) -> Result<(Vec<Stored>, bool), Failure> {
        let mut at: Hash =
            self.db.query_row("SELECT head FROM machines WHERE id = ?", [machine], |row| row.get(0))?;
        let mut history = Vec::new();
        while at != NO_PARENT {
            // Of one hash there is more than one record only without a generation id: its own first.
            let mut found =
                self.records("WHERE hash = ?1 ORDER BY holder = ?2 DESC LIMIT 1", params![at, machine])?;
            let Some(one) = found.pop() else {
                history.reverse();
                return Ok((history, false));
            };
            at = one.record.parent;
            history.push(one);
        }
        history.reverse();
        Ok((history, true))
    }

    /// Which machine each generation was. A pull is proof. For a machine that was never pulled from,
    /// what init told it is taken from its copies, if they all say the same.
    pub fn whose(&self) -> Result<HashMap<Id, String>, Failure> {
        let mut whose = HashMap::new();
        let mut unsure = HashSet::new();
        for (sql, proof) in [
            ("SELECT generation, machine FROM generations", true),
            ("SELECT DISTINCT generation, named FROM lives WHERE named IS NOT NULL", false),
        ] {
            let proven: HashSet<Id> = if proof { HashSet::new() } else { whose.keys().copied().collect() };
            let mut asked = self.db.prepare(sql)?;
            let rows = asked.query_map([], |row| Ok((row.get::<_, Id>(0)?, row.get::<_, String>(1)?)))?;
            for row in rows {
                let (generation, machine) = row?;
                if !proven.contains(&generation) && whose.insert(generation, machine).is_some() {
                    unsure.insert(generation);
                }
            }
        }
        whose.retain(|generation, _| !unsure.contains(generation));
        Ok(whose)
    }

    pub fn members(&self) -> Result<Vec<Member>, Failure> {
        let whose = self.whose()?;
        let mut members = BTreeMap::new();
        let mut asked = self.db.prepare("SELECT id, name, point, heard FROM machines ORDER BY id")?;
        let known = asked.query_map([], |row| {
            Ok(Member {
                id: row.get(0)?,
                name: row.get(1)?,
                point: row.get(2)?,
                parent: None,
                missed: false,
                heard: Some(row.get::<_, i64>(3)?.cast_unsigned()),
            })
        })?;
        for member in known {
            let member = member?;
            members.insert(member.id.clone(), member);
        }
        let mut asked =
            self.db.prepare("SELECT generation, number FROM lives WHERE machine = ? ORDER BY n")?;
        for id in members.keys().cloned().collect::<Vec<_>>() {
            let lives = asked
                .query_map([&id], |row| Ok((row.get::<_, Id>(0)?, row.get::<_, i64>(1)?.cast_unsigned())))?;
            // The machines its memory was, one after another. A machine that slept and woke has
            // more than one generation, and is one machine still.
            let mut line: Vec<(String, bool)> = Vec::new();
            let (mut before, mut missed) = (None, false);
            for life in lives {
                let (generation, number) = life?;
                // A machine that booted counts from 0 again.
                missed |= number != 0 && before.is_some_and(|before: u64| before.wrapping_add(1) != number);
                before = Some(number);
                let Some(machine) = whose.get(&generation) else {
                    missed = true;
                    continue;
                };
                if line.last().is_none_or(|(last, _)| last != machine) {
                    line.push((machine.clone(), missed));
                }
                missed = false;
            }
            if line.last().is_none_or(|(last, _)| *last != id) {
                line.push((id, false));
            }
            for (at, (one, missed)) in line.iter().enumerate() {
                let member = members.entry(one.clone()).or_insert_with(|| Member {
                    id: one.clone(),
                    name: String::new(),
                    point: None,
                    parent: None,
                    missed: false,
                    heard: None,
                });
                if at > 0 && member.parent.is_none() {
                    member.parent = Some(line[at - 1].0.clone());
                    member.missed = *missed;
                }
            }
        }
        Ok(members.into_values().collect())
    }

    /// Which lines are undone. A machine that went on from the point has all that was recorded before
    /// it, so what the undone machine wrote and that one does not have came after the point.
    pub fn undone(&self, whose: &HashMap<Id, String>, members: &[Member]) -> Result<Undone, Failure> {
        let mut asked = self.db.prepare("SELECT machine, point, successor FROM undone ORDER BY at")?;
        let rows = asked.query_map([], |row| {
            Ok(Rollback { machine: row.get(0)?, point: row.get(1)?, successor: row.get(2)? })
        })?;
        let mut undone = Undone::default();
        for row in rows {
            let mut one = row?;
            if one.successor.is_none() {
                let from = |member: &&Member| member.point.as_ref() == Some(&one.point);
                one.successor = members.iter().find(from).map(|member| member.id.clone());
            }
            undone.rollbacks.push(one);
        }
        let mut authors: HashMap<&str, Vec<Hash>> = HashMap::new();
        let all = if undone.rollbacks.is_empty() { Vec::new() } else { self.all()? };
        for one in &all {
            if let Some(author) = one.record.written_in().and_then(|generation| whose.get(&generation)) {
                authors.entry(author).or_default().push(one.hash);
            }
        }
        for one in &undone.rollbacks {
            let heard = |id: &String| members.iter().any(|member| member.id == *id && member.heard.is_some());
            let Some(successor) = one.successor.as_ref().filter(|id| heard(id)) else { continue };
            let (history, true) = self.history(successor)? else { continue };
            let went_on: HashSet<Hash> = history.iter().map(Stored::line).collect();
            // A machine that was itself a rollback's successor takes back what the one before it wrote.
            let mut line = vec![one.machine.as_str()];
            let mut at = 0;
            while at < line.len() {
                let before =
                    undone.rollbacks.iter().filter(|other| other.successor.as_deref() == Some(line[at]));
                let before: Vec<_> = before.map(|other| other.machine.as_str()).collect();
                line.extend(before.into_iter().filter(|id| !line.contains(id)).collect::<Vec<_>>());
                at += 1;
            }
            for hash in line.iter().filter_map(|id| authors.get(id)).flatten() {
                if !went_on.contains(hash) {
                    undone.lines.insert(*hash);
                }
            }
        }
        Ok(undone)
    }

    /// Checks the store against itself: every hash is made anew, and every parent looked up.
    pub fn check(&self) -> Result<Checked, Failure> {
        let mut checked = Checked::default();
        let sound: String = self.db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if sound != "ok" {
            checked.wrong.push(format!("SQLite: {sound}"));
        }
        let all = self.records("ORDER BY n", [])?;
        let by_hash: HashMap<Hash, &Stored> = all.iter().map(|one| (one.hash, one)).collect();
        for one in &all {
            let name = record::hex(&one.hash[..8]);
            checked.records += 1;
            checked.uncertain += u64::from(one.record.doubt != 0);
            if one.record.hash() != one.hash {
                checked.wrong.push(format!("{name}: its hash is not that of what is stored"));
            }
            if one.record.parent != NO_PARENT && !by_hash.contains_key(&one.record.parent) {
                checked.wrong.push(format!("{name}: its parent is not stored"));
            }
            match one.repeat_of {
                None => checked.lines += 1,
                Some(first) => {
                    checked.repeats += 1;
                    let proved = by_hash.get(&first).is_some_and(|first| {
                        first.repeat_of.is_none() && first.record.same_line(&one.record)
                    });
                    if !proved {
                        checked.wrong.push(format!("{name}: counted as a repeat without proof"));
                    }
                }
            }
        }
        let mut asked = self.db.prepare("SELECT id, head FROM machines")?;
        let heads = asked.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Hash>(1)?)))?;
        for row in heads {
            let (machine, head) = row?;
            if head != NO_PARENT && !by_hash.contains_key(&head) {
                checked.wrong.push(format!("{machine}: its last record is not stored"));
            }
        }
        Ok(checked)
    }
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_nanos()).unwrap_or(i64::MAX)
}

fn put(tx: &Transaction<'_>, record: &Record, machine: &str) -> Result<Hash, Failure> {
    let hash = record.hash();
    let nameless = record.before.is_none() || record.after.is_none();
    let holder = if nameless { machine } else { "" };
    let known: bool = tx
        .prepare_cached("SELECT EXISTS (SELECT 1 FROM records WHERE hash = ? AND holder = ?)")?
        .query_row(params![hash, holder], |row| row.get(0))?;
    if known {
        return Ok(hash);
    }
    let repeat_of = first_of(tx, record)?;
    let origin = &record.origin;
    tx.prepare_cached(&format!(
        "INSERT INTO records ({COLUMNS}, holder, delivered_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
    ))?
    .execute(params![
        hash,
        record.parent,
        record.before,
        record.after,
        origin.generation,
        origin.source,
        origin.epoch.cast_signed(),
        origin.start.cast_signed(),
        origin.end.cast_signed(),
        record.doubt,
        record.nonce,
        record.monotonic.cast_signed(),
        record.wall.cast_signed(),
        record.stream,
        record.body,
        record.newline,
        machine,
        repeat_of,
        holder,
        now(),
    ])?;
    Ok(hash)
}

/// The record that stands for the same line, if one is stored and both prove it.
fn first_of(tx: &Transaction<'_>, record: &Record) -> Result<Option<Hash>, Failure> {
    if !record.provable() {
        return Ok(None);
    }
    let origin = &record.origin;
    let mut asked = tx.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM records
         WHERE origin = ? AND source = ? AND epoch = ? AND start = ? AND repeat_of IS NULL ORDER BY n"
    ))?;
    let found = asked.query_map(
        params![origin.generation, origin.source, origin.epoch.cast_signed(), origin.start.cast_signed()],
        stored,
    )?;
    for one in found {
        let one = one?;
        if one.record.same_line(record) {
            return Ok(Some(one.hash));
        }
    }
    Ok(None)
}

fn stored(row: &Row<'_>) -> rusqlite::Result<Stored> {
    let number = |at: usize| row.get::<_, i64>(at).map(i64::cast_unsigned);
    Ok(Stored {
        hash: row.get(0)?,
        record: Record {
            parent: row.get(1)?,
            before: row.get(2)?,
            after: row.get(3)?,
            origin: Origin {
                generation: row.get(4)?,
                source: row.get(5)?,
                epoch: number(6)?,
                start: number(7)?,
                end: number(8)?,
            },
            doubt: row.get(9)?,
            nonce: row.get(10)?,
            monotonic: number(11)?,
            wall: number(12)?,
            stream: row.get(13)?,
            body: row.get(14)?,
            newline: row.get(15)?,
        },
        delivered_by: row.get(16)?,
        repeat_of: row.get(17)?,
    })
}

#[cfg(test)]
mod tests;
