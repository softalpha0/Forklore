//! One log line as Forklore keeps it, and its hash.

mod origin;

pub use generation::Id;
pub use origin::{Origin, Seen, Stretch, forget, look, seen};
use sha2::{Digest, Sha256};

pub type Hash = [u8; 32];

/// A line longer than this is taken in pieces, and only the last one has the newline. Always cut at
/// the same places, so that every copy cuts it alike.
pub const LONGEST: usize = 16 << 10;

/// The parent of a chain's first record.
pub const NO_PARENT: Hash = [0; 32];

/// Why a record cannot be vouched for. One that has any of these is always kept.
pub mod doubt {
    /// The machine was copied while the line was being taken.
    pub const CUT: u8 = 1;
    /// The generation id could not be read: whose line it is cannot be known.
    pub const NO_ID: u8 = 2;
    /// The line, or a part of it, may have been written before the machine was copied: other copies
    /// may have it too.
    pub const MAYBE_OLD: u8 = 4;

    pub fn words(doubt: u8) -> Vec<&'static str> {
        [
            (CUT, "copied while the line was taken"),
            (NO_ID, "the generation id could not be read"),
            (MAYBE_OLD, "may have been written before the copy"),
        ]
        .into_iter()
        .filter_map(|(bit, words)| (doubt & bit != 0).then_some(words))
        .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Hash of the record before it in its machine's chain.
    pub parent: Hash,
    /// The generation id, read before anything else about the line, and again after everything else.
    pub before: Option<Id>,
    pub after: Option<Id>,
    /// Where the line was, and in which generation it was first seen there.
    pub origin: Origin,
    pub doubt: u8,
    pub nonce: [u8; 16],
    /// Nanoseconds.
    pub monotonic: u64,
    pub wall: u64,
    /// `stdout`, `stderr` or a file's path.
    pub stream: String,
    /// The line, without its newline.
    pub body: Vec<u8>,
    /// Whether a newline ended it. One that has none was cut for its length, or was a stream's last.
    pub newline: bool,
}

impl Record {
    /// Takes a line: reads the id, the clocks and a nonce, then the id again.
    pub fn take(
        parent: Hash,
        id: &dyn generation::Generation,
        seen: Seen,
        stream: &str,
        body: &[u8],
        newline: bool,
    ) -> Self {
        let before = id.now();
        let monotonic = clock(libc::CLOCK_MONOTONIC);
        let wall = clock(libc::CLOCK_REALTIME);
        let nonce = random();
        let after = id.now();
        let mut doubt = 0;
        if before.is_none() || after.is_none() {
            doubt |= doubt::NO_ID;
        } else if before != after {
            doubt |= doubt::CUT;
        }
        if seen.maybe_old {
            doubt |= doubt::MAYBE_OLD;
        }
        let (origin, stream, body) = (seen.origin, stream.to_owned(), body.to_owned());
        Self { parent, before, after, origin, doubt, nonce, monotonic, wall, stream, body, newline }
    }

    /// Everything in the record, each part with its length, so that no two records are written alike.
    pub fn hash(&self) -> Hash {
        let mut hash = Sha256::new();
        hash.update(b"forklore record 1\n");
        let mut part = |bytes: &[u8]| {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        part(&self.parent);
        for id in [&self.before, &self.after, &self.origin.generation] {
            part(id.as_ref().map_or(&[], |id| id.as_slice()));
        }
        part(&self.origin.source);
        for number in [self.origin.epoch, self.origin.start, self.origin.end, self.monotonic, self.wall] {
            part(&number.to_le_bytes());
        }
        part(&[self.doubt, u8::from(self.newline)]);
        part(&self.nonce);
        part(self.stream.as_bytes());
        part(&self.body);
        hash.finalize().into()
    }

    /// Whether both records are provably the same line, read twice: both saw it at the same place in
    /// the same source, in the same generation, and nothing about either is in doubt.
    pub fn same_line(&self, other: &Self) -> bool {
        self.provable()
            && other.provable()
            && self.origin == other.origin
            && (&self.stream, &self.body, self.newline) == (&other.stream, &other.body, other.newline)
    }

    /// Whether the record can prove anything about where its line came from.
    pub fn provable(&self) -> bool {
        self.doubt == 0 && self.origin.generation.is_some()
    }

    /// The generation the app wrote the line in, as far as it is known.
    pub fn written_in(&self) -> Option<Id> {
        if self.provable() { self.origin.generation } else { self.before }
    }
}

fn clock(which: libc::clockid_t) -> u64 {
    let mut at = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `at` is a live timespec.
    unsafe { libc::clock_gettime(which, &mut at) };
    at.tv_sec as u64 * 1_000_000_000 + at.tv_nsec as u64
}

/// 16 bytes from the kernel, by the system call itself: nothing buffers them.
pub fn random() -> [u8; 16] {
    let mut bytes = [0u8; 16];
    // SAFETY: the pointer and length are those of a live, writable array.
    let got = unsafe { libc::syscall(libc::SYS_getrandom, bytes.as_mut_ptr(), bytes.len(), 0) };
    assert_eq!(got, 16, "getrandom answered {got}");
    bytes
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> Record {
        Record {
            parent: [7; 32],
            before: Some([1; 16]),
            after: Some([1; 16]),
            origin: Origin { generation: Some([1; 16]), source: [3; 16], epoch: 0, start: 10, end: 15 },
            doubt: 0,
            nonce: [4; 16],
            monotonic: 5,
            wall: 6,
            stream: "stdout".into(),
            body: b"line".to_vec(),
            newline: true,
        }
    }

    #[test]
    fn every_field_is_in_the_hash() {
        type Change = fn(&mut Record);
        let changes: [Change; 16] = [
            |r| r.parent[0] ^= 1,
            |r| r.before = Some([2; 16]),
            |r| r.after = None,
            |r| r.origin.generation = Some([2; 16]),
            |r| r.origin.source[0] ^= 1,
            |r| r.origin.epoch += 1,
            |r| r.origin.start += 1,
            |r| r.origin.end += 1,
            |r| r.doubt = doubt::CUT,
            |r| r.nonce[0] ^= 1,
            |r| r.monotonic += 1,
            |r| r.wall += 1,
            |r| r.stream.push('x'),
            |r| r.body.push(b'x'),
            |r| r.newline = false,
            |r| {
                // The same bytes, split elsewhere between two fields.
                r.stream.push('l');
                r.body.remove(0);
            },
        ];
        let mut hashes = vec![record().hash()];
        for change in changes {
            let mut other = record();
            change(&mut other);
            hashes.push(other.hash());
        }
        let all = hashes.len();
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), all);
    }

    #[test]
    fn a_line_is_the_same_only_when_both_records_prove_it() {
        let mut copy = Record { before: Some([2; 16]), after: Some([2; 16]), nonce: [9; 16], ..record() };
        assert!(record().same_line(&copy));
        copy.doubt = doubt::MAYBE_OLD;
        assert!(!record().same_line(&copy));
        assert!(!copy.same_line(&record()));
        copy.doubt = 0;
        copy.origin.start += 1;
        assert!(!record().same_line(&copy));
    }

    #[test]
    fn records_without_an_id_prove_nothing() {
        let nameless = Record { doubt: doubt::NO_ID, before: None, after: None, ..record() };
        assert!(!nameless.same_line(&nameless.clone()));
    }

    struct Ids(std::sync::Mutex<Vec<Option<Id>>>);
    impl generation::Generation for Ids {
        fn life(&self) -> Option<generation::Life> {
            self.0.lock().unwrap().remove(0).map(|id| generation::Life { id, number: 0 })
        }
    }

    fn taken(before: Option<Id>, after: Option<Id>) -> Record {
        let ids = Ids(vec![before, after].into());
        let seen = Seen { origin: record().origin, maybe_old: false };
        Record::take(NO_PARENT, &ids, seen, "stdout", b"line", true)
    }

    #[test]
    fn an_id_that_changes_while_a_line_is_taken_leaves_it_in_doubt() {
        assert_eq!(taken(Some([1; 16]), Some([1; 16])).doubt, 0);
        assert_eq!(taken(Some([1; 16]), Some([2; 16])).doubt, doubt::CUT);
        assert_eq!(taken(None, None).doubt, doubt::NO_ID);
        assert_eq!(taken(Some([1; 16]), None).doubt, doubt::NO_ID);
    }
}
