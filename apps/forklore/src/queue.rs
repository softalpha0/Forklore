//! The agent's queue, on the machine's own disk: every line that was taken and is not confirmed yet,
//! how far each source was taken, and the generations this memory has lived in.
//!
//! Lines and the place they were taken up to are written together, in one transaction that is on
//! disk before anything else happens. So an agent that is killed takes no line twice and skips none.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use generation::Life;
use prost::Message;
use record::{Hash, Id, NO_PARENT, Record, Stretch};
use rusqlite::{Connection, OptionalExtension, params};

use crate::Failure;
use crate::proto::forklore as wire;
use crate::wire::{hash, to_wire};

/// What one pull carries at most.
const RECORDS: usize = 512;
const BYTES: usize = 1 << 20;
/// What the queue leaves free of the machine's disk: this, or a tenth of a small disk.
const LEFT: u64 = 64 << 20;
/// Room in the queue's own file that is worth going on for.
const WORTH: u64 = 1 << 20;

pub struct Queue {
    db: Connection,
    /// Where its file is.
    directory: PathBuf,
}

/// What is kept of a source between two starts of the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub source: [u8; 16],
    pub name: String,
    /// None for a pipe, or while there is no file.
    pub file: Option<Identity>,
    /// The generation in which a look last found no other file at this one's path.
    pub alone: Option<Alone>,
    pub epoch: u64,
    /// Every byte before it is in a record.
    pub taken: u64,
    pub stretches: Vec<Stretch>,
}

/// Which file it is, wherever it is moved to in its filesystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub device: u64,
    pub inode: u64,
    /// When it was made, in nanoseconds: a number is given to another file once its own is gone. None
    /// where the filesystem does not say.
    pub born: Option<u64>,
}

/// A file made after `by` was made in this generation, or in one copied from it since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alone {
    pub generation: Id,
    /// No clock of this memory had shown a later time when the generation was first seen.
    pub by: u64,
}

impl Queue {
    pub fn open(path: &Path) -> Result<Self, Failure> {
        let directory = path.parent().ok_or("the queue has no directory")?.to_owned();
        std::fs::create_dir_all(&directory)?;
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS head (one INTEGER PRIMARY KEY CHECK (one = 1), hash BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS queue (
                 n INTEGER PRIMARY KEY AUTOINCREMENT, hash BLOB NOT NULL UNIQUE, record BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS sources (
                 source BLOB PRIMARY KEY, name TEXT NOT NULL, device INTEGER, inode INTEGER, born INTEGER,
                 alone BLOB, alone_by INTEGER, epoch INTEGER NOT NULL, taken INTEGER NOT NULL, stretches TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS lives (
                 n INTEGER PRIMARY KEY AUTOINCREMENT, generation BLOB NOT NULL UNIQUE, number INTEGER NOT NULL, machine TEXT);",
        )?;
        // A file that an agent of the first version made lacks these.
        for column in ["born", "alone_by"] {
            let there: bool = db.query_row(
                "SELECT EXISTS (SELECT 1 FROM pragma_table_info('sources') WHERE name = ?)",
                [column],
                |row| row.get(0),
            )?;
            if !there {
                db.execute_batch(&format!("ALTER TABLE sources ADD COLUMN {column} INTEGER"))?;
            }
        }
        Ok(Self { db, directory })
    }

    /// Whether more lines can be taken without filling the machine's disk. While not, they wait
    /// where they are, in the pipe or the file, and none is dropped.
    pub fn room(&self) -> Result<bool, Failure> {
        let path = CString::new(self.directory.as_os_str().as_bytes())?;
        // SAFETY: statvfs reads a live C string and writes to a live struct.
        let (done, disk) = unsafe {
            let mut disk = std::mem::zeroed::<libc::statvfs>();
            (libc::statvfs(path.as_ptr(), &mut disk), disk)
        };
        if done != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if disk.f_bavail * disk.f_frsize >= LEFT.min(disk.f_blocks * disk.f_frsize / 10) {
            return Ok(true);
        }
        Ok(self.unused()? >= WORTH)
    }

    /// What confirmed lines left behind in the queue's file. New lines go there first.
    fn unused(&self) -> Result<u64, Failure> {
        let ask = |what| self.db.pragma_query_value(None, what, |row| row.get::<_, u32>(0));
        Ok(u64::from(ask("freelist_count")?) * u64::from(ask("page_size")?))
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
            "INSERT OR REPLACE INTO sources (source, name, device, inode, born, alone, alone_by, epoch, taken, stretches)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                place.source,
                place.name,
                place.file.map(|file| file.device.cast_signed()),
                place.file.map(|file| file.inode.cast_signed()),
                place.file.and_then(|file| file.born).map(u64::cast_signed),
                place.alone.map(|alone| alone.generation),
                place.alone.map(|alone| alone.by.cast_signed()),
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
            "SELECT source, name, device, inode, born, alone, alone_by, epoch, taken, stretches FROM sources WHERE {what} LIMIT 1"
        );
        let found = self
            .db
            .query_row(&sql, with, |row| {
                let number =
                    |at| Ok::<_, rusqlite::Error>(row.get::<_, Option<i64>>(at)?.map(i64::cast_unsigned));
                let (device, inode, born) = (number(2)?, number(3)?, number(4)?);
                let alone = row.get::<_, Option<Id>>(5)?.zip(number(6)?);
                Ok((
                    row.get::<_, [u8; 16]>(0)?,
                    row.get(1)?,
                    device.zip(inode).map(|(device, inode)| Identity { device, inode, born }),
                    alone.map(|(generation, by)| Alone { generation, by }),
                    row.get::<_, i64>(7)?.cast_unsigned(),
                    row.get::<_, i64>(8)?.cast_unsigned(),
                    row.get::<_, String>(9)?,
                ))
            })
            .optional()?;
        let Some((source, name, file, alone, epoch, taken, stretches)) = found else { return Ok(None) };
        let stretches = stretches_from_text(&stretches)?;
        Ok(Some(Place { source, name, file, alone, epoch, taken, stretches }))
    }

    /// Notes the generation this memory lives in now. True when it was not known.
    pub fn live(&self, life: Life) -> Result<bool, Failure> {
        Ok(self
            .db
            .prepare_cached(
                "INSERT INTO lives (generation, number) SELECT ?1, ?2
                 WHERE NOT EXISTS (SELECT 1 FROM lives WHERE generation = ?1)",
            )?
            .execute(params![life.id, life.number.cast_signed()])?
            > 0)
    }

    /// Notes which machine a generation is, as init said. The last word counts: a copy taken while
    /// init was speaking to the original hears the original's name first, and then its own.
    pub fn named(&self, life: Life, machine: &str) -> Result<(), Failure> {
        self.live(life)?;
        self.db.execute("UPDATE lives SET machine = ? WHERE generation = ?", params![machine, life.id])?;
        Ok(())
    }

    pub fn lives(&self) -> Result<Vec<wire::Life>, Failure> {
        let mut asked = self.db.prepare_cached("SELECT generation, machine, number FROM lives ORDER BY n")?;
        let lives = asked.query_map([], |row| {
            Ok(wire::Life {
                generation: row.get(0)?,
                machine: row.get(1)?,
                number: row.get::<_, i64>(2)?.cast_unsigned(),
            })
        })?;
        Ok(lives.collect::<Result<_, _>>()?)
    }

    /// Lets go of what the store has: the record with this hash and all before it.
    pub fn stored(&self, hash: &[u8]) -> Result<usize, Failure> {
        Ok(self.db.execute("DELETE FROM queue WHERE n <= (SELECT n FROM queue WHERE hash = ?)", [hash])?)
    }

    pub fn is_empty(&self) -> Result<bool, Failure> {
        Ok(self.db.query_row("SELECT NOT EXISTS (SELECT 1 FROM queue)", [], |row| row.get(0))?)
    }

    /// The oldest records, each as it is sent.
    pub fn oldest(&self) -> Result<Vec<Vec<u8>>, Failure> {
        let mut asked = self.db.prepare_cached("SELECT record FROM queue ORDER BY n LIMIT ?")?;
        let mut rows = asked.query([RECORDS])?;
        let (mut records, mut bytes) = (Vec::new(), 0);
        while let Some(row) = rows.next()? {
            let record: Vec<u8> = row.get(0)?;
            bytes += record.len();
            if bytes > BYTES && !records.is_empty() {
                break;
            }
            records.push(record);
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
            file: Some(Identity { device: 5, inode: u64::MAX, born: Some(7) }),
            alone: Some(Alone { generation: [0x0e; 16], by: 8 }),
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

    /// SQLite's own limit on the file stands in for a disk that is full.
    #[test]
    fn a_full_disk_loses_nothing_and_what_is_confirmed_makes_room() {
        let directory = tempfile::tempdir().unwrap();
        let mut queue = Queue::open(&directory.path().join("queue.db")).unwrap();
        queue.db.pragma_update(None, "max_page_count", 600).unwrap();
        let mut place = Place {
            source: [1; 16],
            name: "stdout".into(),
            file: None,
            alone: None,
            epoch: 0,
            taken: 0,
            stretches: Vec::new(),
        };
        let mut head = NO_PARENT;
        let mut add = |queue: &mut Queue| {
            let origin =
                record::Origin { generation: None, source: [1; 16], epoch: 0, start: place.taken, end: 0 };
            let seen = record::Seen { origin, maybe_old: true };
            let record =
                Record::take(head, &generation::Virtax::open().0, seen, "stdout", &[7; 10_000], true);
            let next = Place { taken: place.taken + 10_001, ..place.clone() };
            queue.keep(&[(record.hash(), record.clone())], &next)?;
            (head, place) = (record.hash(), next);
            Ok::<_, Failure>(head)
        };
        let mut last = NO_PARENT;
        let mut kept = 0;
        let full = loop {
            match add(&mut queue) {
                Ok(hash) => (last, kept) = (hash, kept + 1),
                Err(error) => break error,
            }
        };
        assert!(full.to_string().contains("full"), "{full}");
        let count = |queue: &Queue| {
            queue.db.query_row("SELECT count(*) FROM queue", [], |row| row.get::<_, i64>(0)).unwrap()
        };
        assert_eq!((count(&queue), queue.head().unwrap()), (kept, last));
        assert_eq!(queue.place([1; 16]).unwrap().unwrap().taken, kept.unsigned_abs() * 10_001);
        assert!(queue.unused().unwrap() < WORTH);
        queue.stored(&last).unwrap();
        assert!(queue.unused().unwrap() >= WORTH);
        add(&mut queue).unwrap();
        assert_eq!(count(&queue), 1);
    }

    #[test]
    fn a_file_of_the_first_version_is_taken_on() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("queue.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE sources (
                     source BLOB PRIMARY KEY, name TEXT NOT NULL, device INTEGER, inode INTEGER, alone BLOB,
                     epoch INTEGER NOT NULL, taken INTEGER NOT NULL, stretches TEXT NOT NULL);
                 INSERT INTO sources VALUES (x'05050505050505050505050505050505', '/log', 1, 2, NULL, 0, 7, '');",
            )
            .unwrap();
        for _ in 0..2 {
            Queue::open(&path).unwrap();
        }
        let place = Queue::open(&path).unwrap().file("/log").unwrap().unwrap();
        assert_eq!(place.file, Some(Identity { device: 1, inode: 2, born: None }));
        assert_eq!((place.taken, place.alone), (7, None));
    }

    #[test]
    fn the_last_name_init_gave_a_generation_counts() {
        let directory = tempfile::tempdir().unwrap();
        let queue = Queue::open(&directory.path().join("queue.db")).unwrap();
        let [first, second] = [1, 2].map(|number| Life { id: [number; 16], number: number.into() });
        queue.named(first, "original").unwrap();
        queue.named(second, "original").unwrap();
        queue.named(second, "copy").unwrap();
        assert!(!queue.live(second).unwrap());
        let names: Vec<_> = queue.lives().unwrap().into_iter().map(|life| life.machine.unwrap()).collect();
        assert_eq!(names, ["original", "copy"]);
    }
}
