//! The collector's store: every record of every machine, in one SQLite file.
//!
//! Nothing is ever dropped. A record that is there already is known by its hash. A line that two
//! records provably both hold is shown once: the later record stays, as a link of its machine's
//! chain, and points at the one that stands for the line. Everything else is kept and shown.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prost::Message;
use record::{Hash, Id, LONGEST, NO_PARENT, Origin, Record};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, Transaction, params};

use crate::Failure;
use crate::proto::forklore::{self as proto, PullAnswer};
use crate::wire;

pub mod index;

use index::Index;

pub struct Store {
    db: Connection,
}

/// A machine as virtax names it.
pub struct Machine {
    pub id: String,
    pub name: String,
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
    pub successor: String,
    /// The point it went on from, when Forklore did the rollback.
    pub point: Option<String>,
}

#[derive(Debug, Default)]
pub struct Undone {
    pub rollbacks: Vec<Rollback>,
    /// The records that stand for undone lines, and the machine that wrote each.
    pub lines: HashMap<Hash, String>,
}

impl Undone {
    /// How many of the lines this machine wrote.
    pub fn count_of(&self, machine: &str) -> usize {
        self.lines.values().filter(|author| *author == machine).count()
    }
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
                 id TEXT PRIMARY KEY, name TEXT NOT NULL, head BLOB NOT NULL, heard INTEGER NOT NULL);
             -- Which machine a generation is, from pulls: the machine that virtax reached by its id
             -- answered with it. Should two machines ever answer with one, whose it is is not known.
             CREATE TABLE IF NOT EXISTS generations (
                 generation BLOB NOT NULL, machine TEXT NOT NULL, PRIMARY KEY (generation, machine));
             -- What each machine's memory says it lived through, oldest first, with the names init gave.
             CREATE TABLE IF NOT EXISTS lives (
                 machine TEXT NOT NULL, n INTEGER NOT NULL, generation BLOB NOT NULL, named TEXT,
                 number INTEGER NOT NULL,
                 PRIMARY KEY (machine, n));
             -- What people said was undone: what the machine wrote and its successor does not have. The
             -- successor went on from an earlier point, which is known when Forklore did the rollback.
             CREATE TABLE IF NOT EXISTS undone (
                 machine TEXT NOT NULL, successor TEXT NOT NULL, point TEXT, at INTEGER NOT NULL,
                 PRIMARY KEY (machine, successor));",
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

    /// Notes that `successor` goes on in the place of `machine`, from an earlier point.
    pub fn undo(&self, machine: &str, successor: &str, point: Option<&str>) -> Result<(), Failure> {
        self.db.execute(
            "INSERT INTO undone (machine, successor, point, at) VALUES (?, ?, ?, ?)
             ON CONFLICT DO UPDATE SET point = coalesce(point, excluded.point)",
            params![machine, successor, point, now()],
        )?;
        Ok(())
    }

    /// Takes such a note back. False when there was none.
    pub fn redo(&self, machine: &str, successor: &str) -> Result<bool, Failure> {
        let gone = self
            .db
            .execute("DELETE FROM undone WHERE machine = ? AND successor = ?", params![machine, successor])?;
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
            "INSERT OR REPLACE INTO machines (id, name, head, heard) VALUES (?, ?, ?, ?)",
            params![machine.id, machine.name, head, now()],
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

    /// The records from this one on, so many.
    pub fn part(&self, from: i64, many: usize) -> Result<Vec<Stored>, Failure> {
        self.records("WHERE n >= ? ORDER BY n LIMIT ?", params![from, i64::try_from(many)?])
    }

    /// Each machine's last record.
    pub fn heads(&self) -> Result<HashMap<String, Hash>, Failure> {
        let mut asked = self.db.prepare("SELECT id, head FROM machines")?;
        let heads = asked.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(heads.collect::<Result<_, _>>()?)
    }

    /// While this is held, all that is read is of one moment, whatever the collector stores meanwhile.
    pub fn still(&self) -> Result<Transaction<'_>, Failure> {
        Ok(self.db.unchecked_transaction()?)
    }

    /// Another number each time that something was stored.
    pub fn version(&self) -> Result<i64, Failure> {
        Ok(self.db.query_row("PRAGMA data_version", [], |row| row.get(0))?)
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
        let mut asked = self.db.prepare("SELECT id, name, heard FROM machines ORDER BY id")?;
        let known = asked.query_map([], |row| {
            Ok(Member {
                id: row.get(0)?,
                name: row.get(1)?,
                parent: None,
                missed: false,
                heard: Some(row.get::<_, i64>(2)?.cast_unsigned()),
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

    pub fn rollbacks(&self) -> Result<Vec<Rollback>, Failure> {
        let mut asked = self.db.prepare("SELECT machine, successor, point FROM undone ORDER BY at")?;
        let rows = asked.query_map([], |row| {
            Ok(Rollback { machine: row.get(0)?, successor: row.get(1)?, point: row.get(2)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Which lines are undone.
    pub fn undone(&self, whose: &HashMap<Id, String>, members: &[Member]) -> Result<Undone, Failure> {
        let mut undone = Undone { rollbacks: self.rollbacks()?, ..Undone::default() };
        if undone.rollbacks.is_empty() {
            return Ok(undone);
        }
        let mut index = Index::default();
        index.more(self)?;
        let authors = index.authors(whose, members);
        for (place, author) in index.undone(&undone.rollbacks, members, &authors, &self.heads()?) {
            undone.lines.insert(*index.hash(place), members[author].id.clone());
        }
        Ok(undone)
    }

    /// Checks the store against itself: every hash is made anew, and every parent looked up.
    pub fn check(&self) -> Result<Checked, Failure> {
        let _still = self.still()?;
        let mut index = Index::default();
        index.more(self)?;
        let records = index.len() as u64;
        let mut wrong: Vec<String> = self.damage()?.into_iter().collect();
        wrong.append(&mut index.wrong);
        wrong.extend(index.missing(&self.heads()?));
        let lines = records - index.repeats;
        Ok(Checked { records, lines, repeats: index.repeats, uncertain: index.uncertain, wrong })
    }

    /// What SQLite itself finds wrong with the file.
    pub fn damage(&self) -> Result<Option<String>, Failure> {
        let sound: String = self.db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        Ok((sound != "ok").then(|| format!("SQLite: {sound}")))
    }
}

/// A line to show, of more than one record when it was too long for one.
pub struct Line {
    /// The first record, with the text of all of them and every doubt about any.
    pub stored: Stored,
    pub undone: bool,
}

/// Puts the pieces of each long line together. The records are a machine's history, or all lines.
pub fn join(records: Vec<Stored>, whose: Option<&HashMap<Id, String>>, undone: &Undone) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut open = HashMap::new();
    for one in records {
        // In a machine's history a line may go on across a copy. Among all lines, two copies may
        // each have ended it: there only the same machine goes on with its own.
        let writer = whose.map(|whose| match one.record.written_in().and_then(|id| whose.get(&id)) {
            Some(author) => author.clone(),
            None => format!("by {}", one.delivered_by),
        });
        let origin = one.record.origin.clone();
        let taken_back = undone.lines.contains_key(&one.line());
        let cut = !one.record.newline && one.record.body.len() == LONGEST;
        let at = match open.remove(&(writer.clone(), origin.source, origin.epoch, origin.start)) {
            Some(at) => {
                let line: &mut Line = &mut lines[at];
                line.stored.record.body.extend(one.record.body);
                line.stored.record.doubt |= one.record.doubt;
                line.stored.record.newline = one.record.newline;
                line.undone |= taken_back;
                at
            }
            None => {
                lines.push(Line { stored: one, undone: taken_back });
                lines.len() - 1
            }
        };
        if cut {
            open.insert((writer, origin.source, origin.epoch, origin.end), at);
        }
    }
    lines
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
