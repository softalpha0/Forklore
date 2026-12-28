//! The agent's queue, on the machine's own disk: every line that was taken and is not confirmed yet,
//! how far each source was taken, and the generations this memory has lived in.
//!
//! Lines and the place they were taken up to are written together, in one transaction that is on
//! disk before anything else happens. So an agent that is killed takes no line twice and skips none.

use std::path::Path;

use prost::Message;
use record::{Hash, Id, NO_PARENT, Record, Stretch};
use rusqlite::{Connection, OptionalExtension, params};

use crate::Failure;
use crate::proto::forklore as wire;
use crate::wire::{hash, to_wire};

/// What one pull carries at most.
const RECORDS: usize = 512;
const BYTES: usize = 1 << 20;

pub struct Queue {
    db: Connection,
}

/// What is kept of a source between two starts of the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub source: [u8; 16],
    pub name: String,
    /// A file's device and inode; none for a pipe, or while there is no file.
    pub file: Option<(u64, u64)>,
    /// The generation in which a look last found no other file at this one's path.
    pub alone: Option<Id>,
    pub epoch: u64,
    /// Every byte before it is in a record.
    pub taken: u64,
    pub stretches: Vec<Stretch>,
}

impl Queue {
    pub fn open(path: &Path) -> Result<Self, Failure> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS head (one INTEGER PRIMARY KEY CHECK (one = 1), hash BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS queue (
                 n INTEGER PRIMARY KEY AUTOINCREMENT, hash BLOB NOT NULL UNIQUE, record BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS sources (
                 source BLOB PRIMARY KEY, name TEXT NOT NULL, device INTEGER, inode INTEGER,
                 alone BLOB, epoch INTEGER NOT NULL, taken INTEGER NOT NULL, stretches TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS lives (
                 n INTEGER PRIMARY KEY AUTOINCREMENT, generation BLOB NOT NULL UNIQUE, machine TEXT);",
        )?;
        Ok(Self { db })
    }

    /// The hash of the last record made here or inherited: the next one's parent.
    pub fn head(&self) -> Result<Hash, Failure> {
        let head: Option<Vec<u8>> =
            self.db.query_row("SELECT hash FROM head", [], |row| row.get(0)).optional()?;
        head.map_or(Ok(NO_PARENT), |head| hash(&head))
    }

    /// Keeps `records`, which follow one another from the head, and the place they were taken up to.
    pub fn keep(&mut self, records: &[(Hash, Record)], place: &Place) -> Result<(), Failure> {
        let tx = self.db.transaction()?;
        for (hash, record) in records {
            tx.prepare_cached("INSERT INTO queue (hash, record) VALUES (?, ?)")?
                .execute(params![hash, to_wire(record).encode_to_vec()])?;
        }
        if let Some((hash, _)) = records.last() {
            tx.execute("INSERT OR REPLACE INTO head (one, hash) VALUES (1, ?)", [hash])?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO sources (source, name, device, inode, alone, epoch, taken, stretches)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                place.source,
                place.name,
                place.file.map(|file| file.0.cast_signed()),
                place.file.map(|file| file.1.cast_signed()),
                place.alone,
                place.epoch.cast_signed(),
                place.taken.cast_signed(),
                stretches_to_text(&place.stretches),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn place(&self, source: [u8; 16]) -> Result<Option<Place>, Failure> {
        self.place_where("source = ?", params![source])
    }

    /// The place of a followed file, by its path.
    pub fn file(&self, path: &str) -> Result<Option<Place>, Failure> {
        self.place_where("name = ? AND name LIKE '/%'", params![path])
    }

    fn place_where(&self, what: &str, with: impl rusqlite::Params) -> Result<Option<Place>, Failure> {
        let sql = format!(
            "SELECT source, name, device, inode, alone, epoch, taken, stretches FROM sources WHERE {what} LIMIT 1"
        );
        let found = self
            .db
            .query_row(&sql, with, |row| {
                let file = row.get::<_, Option<i64>>(2)?.zip(row.get::<_, Option<i64>>(3)?);
                Ok((
                    row.get::<_, [u8; 16]>(0)?,
                    row.get(1)?,
                    file.map(|(device, inode)| (device.cast_unsigned(), inode.cast_unsigned())),
                    row.get(4)?,
                    row.get::<_, i64>(5)?.cast_unsigned(),
                    row.get::<_, i64>(6)?.cast_unsigned(),
                    row.get::<_, String>(7)?,
                ))
            })
            .optional()?;
        let Some((source, name, file, alone, epoch, taken, stretches)) = found else { return Ok(None) };
        let stretches = stretches_from_text(&stretches)?;
        Ok(Some(Place { source, name, file, alone, epoch, taken, stretches }))
    }

    /// Notes the generation this memory lives in now. True when it was not known.
    pub fn live(&self, generation: Id) -> Result<bool, Failure> {
        Ok(self
            .db
            .prepare_cached(
                "INSERT INTO lives (generation) SELECT ?1
                 WHERE NOT EXISTS (SELECT 1 FROM lives WHERE generation = ?1)",
            )?
            .execute([generation])?
            > 0)
    }

    /// Notes which machine a generation is, as init said. The last word counts: a copy taken while
    /// init was speaking to the original hears the original's name first, and then its own.
    pub fn named(&self, generation: Id, machine: &str) -> Result<(), Failure> {
        self.live(generation)?;
        self.db.execute("UPDATE lives SET machine = ? WHERE generation = ?", params![machine, generation])?;
        Ok(())
    }

    pub fn lives(&self) -> Result<Vec<wire::Life>, Failure> {
        let mut asked = self.db.prepare_cached("SELECT generation, machine FROM lives ORDER BY n")?;
        let lives =
            asked.query_map([], |row| Ok(wire::Life { generation: row.get(0)?, machine: row.get(1)? }))?;
        Ok(lives.collect::<Result<_, _>>()?)
    }

    /// Lets go of what the store has: the record with this hash and all before it.
    pub fn stored(&self, hash: &[u8]) -> Result<usize, Failure> {
        Ok(self.db.execute("DELETE FROM queue WHERE n <= (SELECT n FROM queue WHERE hash = ?)", [hash])?)
    }

    pub fn is_empty(&self) -> Result<bool, Failure> {
        Ok(self.db.query_row("SELECT NOT EXISTS (SELECT 1 FROM queue)", [], |row| row.get(0))?)
    }

    pub fn oldest(&self) -> Result<Vec<wire::Record>, Failure> {
        let mut asked = self.db.prepare_cached("SELECT record FROM queue ORDER BY n LIMIT ?")?;
        let mut rows = asked.query([RECORDS])?;
        let (mut records, mut bytes) = (Vec::new(), 0);
        while let Some(row) = rows.next()? {
            let record: Vec<u8> = row.get(0)?;
            bytes += record.len();
            if bytes > BYTES && !records.is_empty() {
                break;
            }
            records.push(wire::Record::decode(record.as_slice())?);
        }
        Ok(records)
    }
}

fn stretches_to_text(stretches: &[Stretch]) -> String {
    let one = |stretch: &Stretch| {
        let generation = stretch.generation.map_or_else(|| "-".to_owned(), |id| record::hex(&id));
        format!("{generation} {} {}", stretch.end, u8::from(stretch.maybe_old))
    };
    stretches.iter().map(one).collect::<Vec<_>>().join("\n")
}

fn stretches_from_text(text: &str) -> Result<Vec<Stretch>, Failure> {
    text.lines()
        .map(|line| {
            let mut words = line.split(' ');
            let mut word = || words.next().ok_or("a stretch is cut short");
            let generation = match word()? {
                "-" => None,
                hex => Some(u128::from_str_radix(hex, 16)?.to_be_bytes()),
            };
            Ok(Stretch { generation, end: word()?.parse()?, maybe_old: word()? == "1" })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_comes_back_as_it_was_kept() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("queue.db");
        let place = Place {
            source: [1; 16],
            name: "/var/log/app.log".into(),
            file: Some((5, u64::MAX)),
            alone: Some([0x0e; 16]),
            epoch: 2,
            taken: 77,
            stretches: vec![
                Stretch { generation: Some([0x0f; 16]), end: 80, maybe_old: false },
                Stretch { generation: None, end: 90, maybe_old: true },
            ],
        };
        Queue::open(&path).unwrap().keep(&[], &place).unwrap();
        let queue = Queue::open(&path).unwrap();
        assert_eq!(queue.place([1; 16]).unwrap().as_ref(), Some(&place));
        assert_eq!(queue.file("/var/log/app.log").unwrap(), Some(place));
        assert_eq!(queue.file("/other").unwrap(), None);
    }

    #[test]
    fn the_last_name_init_gave_a_generation_counts() {
        let directory = tempfile::tempdir().unwrap();
        let queue = Queue::open(&directory.path().join("queue.db")).unwrap();
        queue.named([1; 16], "original").unwrap();
        queue.named([2; 16], "original").unwrap();
        queue.named([2; 16], "copy").unwrap();
        assert!(!queue.live([2; 16]).unwrap());
        let names: Vec<_> = queue.lives().unwrap().into_iter().map(|life| life.machine.unwrap()).collect();
        assert_eq!(names, ["original", "copy"]);
    }
}
