//! What the page and `check` need to know of every record, without its text. It is read once, and
//! after that only what is new: a record that is stored never changes.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use record::{Hash, Id, LONGEST, NO_PARENT, Origin};

use super::{COLUMNS, Member, Rollback, Store, stored};
use crate::Failure;

/// A record's place in the order they came.
pub type Place = u32;

/// Lines are handed out in parts of so many records, or fewer when their text is long.
const PART: Place = 2000;
const PART_BYTES: usize = 1 << 20;

struct Row {
    hash: Hash,
    parent: Option<Place>,
    /// The record that stands for the same line.
    line: Option<Place>,
    written_in: Option<u32>,
    /// The machine that sent it, by its place in `senders`.
    by: u32,
    uncertain: bool,
}

/// One piece of a line that was too long for one record.
struct Piece {
    origin: Origin,
    cut: bool,
    /// The bytes of a letter that the cut went through.
    head: Vec<u8>,
    tail: Vec<u8>,
}

/// What a line is to a machine. The later one wins where a line is more than one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Own,
    Inherited,
    Rescued,
    Uncertain,
    Undone,
}

/// Lines that follow each other in the store, and are alike in all that a machine's history says of
/// them: the first record, how many, their kind, who wrote them (a place in the list of machines),
/// and for one long line the records of its other pieces, each after the letter that the cut before
/// it went through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run(pub Place, pub Place, pub Kind, pub Option<usize>, pub Vec<(Place, String)>);

#[derive(Default)]
pub struct Index {
    last: i64,
    rows: Vec<Row>,
    /// The first record with this hash.
    places: HashMap<Hash, Place>,
    /// The others. Only records without a generation id can have an equal one, from another machine.
    more: HashMap<(Hash, u32), Place>,
    generations: Vec<Id>,
    generation: HashMap<Id, u32>,
    pub senders: Vec<String>,
    sender: HashMap<String, u32>,
    pieces: HashMap<Place, Piece>,
    ends: HashSet<([u8; 16], u64, u64)>,
    /// Records whose parent is not stored.
    orphans: Vec<(Place, Hash)>,
    /// The first record of each part, and its number in the store.
    pub parts: Vec<(Place, i64)>,
    part_bytes: usize,
    pub uncertain: u64,
    pub repeats: u64,
    pub wrong: Vec<String>,
}

fn numbered<T: Clone + Eq + std::hash::Hash>(
    known: &mut HashMap<T, u32>,
    all: &mut Vec<T>,
    one: &T,
) -> Result<u32, Failure> {
    if let Some(at) = known.get(one) {
        return Ok(*at);
    }
    let at = u32::try_from(all.len())?;
    all.push(one.clone());
    known.insert(one.clone(), at);
    Ok(at)
}

/// How many bytes at the start end a letter that began before, and how many at the end begin one
/// that goes on after.
fn torn(bytes: &[u8]) -> (usize, usize) {
    let head = bytes.iter().take(3).take_while(|byte| **byte & 0xc0 == 0x80).count();
    let mut tail = 0;
    for (back, byte) in (1..=3).zip(bytes[head..].iter().rev()) {
        if *byte & 0xc0 == 0x80 {
            continue;
        }
        let whole = match byte {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        tail = if whole > back { back } else { 0 };
        break;
    }
    (head, tail)
}

impl Index {
    /// Reads what came since the last time, and checks it.
    pub fn more(&mut self, store: &Store) -> Result<(), Failure> {
        let mut asked =
            store.db.prepare(&format!("SELECT {COLUMNS}, n FROM records WHERE n > ? ORDER BY n"))?;
        let mut first = store.db.prepare(&format!("SELECT {COLUMNS} FROM records WHERE hash = ?"))?;
        let mut found = asked.query([self.last])?;
        while let Some(row) = found.next()? {
            let (one, n) = (stored(row)?, row.get(18)?);
            let place = Place::try_from(self.rows.len())?;
            let by = numbered(&mut self.sender, &mut self.senders, &one.delivered_by)?;
            let written_in = match one.record.written_in() {
                Some(id) => Some(numbered(&mut self.generation, &mut self.generations, &id)?),
                None => None,
            };
            let name = || record::hex(&one.hash[..8]);
            if one.record.hash() != one.hash {
                self.wrong.push(format!("{}: its hash is not that of what is stored", name()));
            }
            if let Some(line) = one.repeat_of {
                self.repeats += 1;
                let mut found = first.query_map([line], stored)?;
                let first = found.next().transpose()?;
                if !first
                    .is_some_and(|first| first.repeat_of.is_none() && first.record.same_line(&one.record))
                {
                    self.wrong.push(format!("{}: counted as a repeat without proof", name()));
                }
            }
            self.uncertain += u64::from(one.record.doubt != 0);
            let origin = &one.record.origin;
            let cut = !one.record.newline && one.record.body.len() == LONGEST;
            let goes_on = self.ends.contains(&(origin.source, origin.epoch, origin.start));
            if cut || goes_on {
                let (head, tail) = torn(&one.record.body);
                let (head, tail) = (if goes_on { head } else { 0 }, if cut { tail } else { 0 });
                let body = &one.record.body;
                let (head, tail) = (body[..head].to_vec(), body[body.len() - tail..].to_vec());
                self.pieces.insert(place, Piece { origin: origin.clone(), cut, head, tail });
            }
            if cut {
                self.ends.insert((origin.source, origin.epoch, origin.end));
            }
            let parent = self.place(&one.record.parent, by);
            if parent.is_none() && one.record.parent != NO_PARENT {
                self.orphans.push((place, one.record.parent));
            }
            let bytes = one.record.body.len();
            let full =
                |(start, _): &(Place, i64)| place - start >= PART || self.part_bytes + bytes > PART_BYTES;
            if self.parts.last().is_none_or(full) {
                self.parts.push((place, n));
                self.part_bytes = 0;
            }
            self.part_bytes += bytes;
            let line = one.repeat_of.and_then(|line| self.place(&line, by));
            self.rows.push(Row {
                hash: one.hash,
                parent,
                line,
                written_in,
                by,
                uncertain: one.record.doubt != 0,
            });
            match self.places.entry(one.hash) {
                Entry::Occupied(_) => _ = self.more.insert((one.hash, by), place),
                Entry::Vacant(free) => _ = free.insert(place),
            }
            self.last = n;
        }
        for (place, parent) in std::mem::take(&mut self.orphans) {
            let row = usize::try_from(place)?;
            self.rows[row].parent = self.place(&parent, self.rows[row].by);
            if self.rows[row].parent.is_none() {
                self.orphans.push((place, parent));
            }
        }
        Ok(())
    }

    /// Which records are not there that others name.
    pub fn missing(&self, heads: &HashMap<String, Hash>) -> Vec<String> {
        let parents = self
            .orphans
            .iter()
            .map(|(place, _)| format!("{}: its parent is not stored", record::hex(&self.hash(*place)[..8])));
        let heads = heads.iter().filter(|(_, head)| **head != NO_PARENT && !self.places.contains_key(*head));
        parents.chain(heads.map(|(machine, _)| format!("{machine}: its last record is not stored"))).collect()
    }

    fn row(&self, place: Place) -> &Row {
        &self.rows[place as usize]
    }

    /// The record with this hash. Of more than one, that of this machine, or else the first.
    fn place(&self, hash: &Hash, by: u32) -> Option<Place> {
        self.more.get(&(*hash, by)).or_else(|| self.places.get(hash)).copied()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn hash(&self, place: Place) -> &Hash {
        &self.row(place).hash
    }

    /// The machine that sent the line this record is, first.
    pub fn sent_by(&self, place: Place) -> u32 {
        self.row(self.row(place).line.unwrap_or(place)).by
    }

    /// Who wrote what: for each generation the machine, by its place in the list.
    pub fn authors(&self, whose: &HashMap<Id, String>, members: &[Member]) -> Vec<Option<usize>> {
        let machine: HashMap<&str, usize> =
            members.iter().enumerate().map(|(at, member)| (member.id.as_str(), at)).collect();
        let of = |id| whose.get(id).and_then(|id: &String| machine.get(id.as_str()).copied());
        self.generations.iter().map(of).collect()
    }

    fn author(&self, place: Place, authors: &[Option<usize>]) -> Option<usize> {
        self.row(place).written_in.and_then(|generation| authors[generation as usize])
    }

    /// A machine's records from its last one back to the first of its line. False when a parent is
    /// missing on the way.
    pub fn history(&self, machine: &str, head: &Hash) -> (Vec<Place>, bool) {
        let by = self.sender.get(machine).copied().unwrap_or(u32::MAX);
        let mut history = Vec::new();
        let mut next = self.place(head, by);
        let mut whole = next.is_some() || *head == NO_PARENT;
        while let Some(at) = next {
            history.push(at);
            next = self.row(at).parent;
        }
        if let Some(first) = history.last() {
            whole = !self.orphans.iter().any(|(orphan, _)| orphan == first);
        }
        history.reverse();
        (history, whole)
    }

    /// Which lines are undone. A machine that went on from the point has all that was recorded before
    /// it, so what the undone machine wrote and that one does not have came after the point.
    pub fn undone(
        &self,
        rollbacks: &[Rollback],
        members: &[Member],
        authors: &[Option<usize>],
        heads: &HashMap<String, Hash>,
    ) -> HashMap<Place, usize> {
        let mut undone = HashMap::new();
        for one in rollbacks {
            let Some(head) = heads.get(&one.successor) else { continue };
            let (history, true) = self.history(&one.successor, head) else { continue };
            let went_on: HashSet<Place> =
                history.into_iter().map(|place| self.row(place).line.unwrap_or(place)).collect();
            // A machine that was itself a rollback's successor takes back what the one before it wrote.
            let mut line = vec![one.machine.as_str()];
            let mut at = 0;
            while at < line.len() {
                for other in rollbacks.iter().filter(|other| other.successor == line[at]).collect::<Vec<_>>()
                {
                    if !line.contains(&other.machine.as_str()) {
                        line.push(&other.machine);
                    }
                }
                at += 1;
            }
            let line: HashSet<usize> =
                line.iter().filter_map(|id| members.iter().position(|member| member.id == **id)).collect();
            for place in self.every_line() {
                if let Some(author) = self.author(place, authors).filter(|author| line.contains(author))
                    && !went_on.contains(&place)
                {
                    undone.insert(place, author);
                }
            }
        }
        undone
    }

    /// Every line once, in the order they came.
    pub fn every_line(&self) -> impl Iterator<Item = Place> {
        (0..).zip(&self.rows).filter(|(_, row)| row.line.is_none()).map(|(place, _)| place)
    }

    /// Lines, as they are to a machine; to none, when they are those of all.
    pub fn runs(
        &self,
        places: impl Iterator<Item = Place>,
        machine: Option<usize>,
        authors: &[Option<usize>],
        members: &[Member],
        undone: &HashMap<Place, usize>,
    ) -> Vec<Run> {
        let sends: Vec<Option<usize>> =
            self.senders.iter().map(|id| members.iter().position(|member| member.id == *id)).collect();
        let mut runs: Vec<Run> = Vec::new();
        // Lines that go on: where, and the run and the last piece of each.
        let mut open: HashMap<_, (usize, Place)> = HashMap::new();
        let mut single = false;
        for place in places {
            let author = self.author(place, authors);
            let first = self.row(place).line.unwrap_or(place);
            let kind = if undone.contains_key(&first) {
                Kind::Undone
            } else if self.row(place).uncertain {
                Kind::Uncertain
            } else if author.is_some() && sends[self.row(first).by as usize] != author {
                Kind::Rescued
            } else if machine.is_none() || author == machine {
                Kind::Own
            } else {
                Kind::Inherited
            };
            let piece = self.pieces.get(&place);
            // In a machine's history a line may go on across a copy. Among all lines, two copies may
            // each have ended it: there only the same machine goes on with its own.
            let whose = machine.is_none().then(|| (author, author.is_none().then_some(self.row(first).by)));
            let at = |origin: &Origin, end| (whose, origin.source, origin.epoch, end);
            let begun = piece.and_then(|piece| open.remove(&at(&piece.origin, piece.origin.start)));
            if let (Some(piece), Some((run, before))) = (piece, begun) {
                let letter = [&self.pieces[&before].tail[..], &piece.head].concat();
                runs[run].4.push((place, String::from_utf8_lossy(&letter).into_owned()));
                runs[run].2 = runs[run].2.max(kind);
                if piece.cut {
                    open.insert(at(&piece.origin, piece.origin.end), (run, place));
                }
                continue;
            }
            let cut = piece.is_some_and(|piece| piece.cut);
            match runs.last_mut() {
                Some(Run(start, count, of, by, _))
                    if !single && !cut && *start + *count == place && (*of, *by) == (kind, author) =>
                {
                    *count += 1;
                }
                _ => runs.push(Run(place, 1, kind, author, Vec::new())),
            }
            single = cut;
            if let (true, Some(piece)) = (cut, piece) {
                open.insert(at(&piece.origin, piece.origin.end), (runs.len() - 1, place));
            }
        }
        runs
    }

    /// How many bytes of this record's text belong to letters that a cut went through.
    pub fn torn(&self, place: Place) -> (usize, usize) {
        self.pieces.get(&place).map_or((0, 0), |piece| (piece.head.len(), piece.tail.len()))
    }
}
