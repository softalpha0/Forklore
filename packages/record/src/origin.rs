//! What can be proved about when a line was written, for lines an app wrote before a copy that the
//! agent had not read yet.
//!
//! A pipe and a log file only grow at their end. So once the agent has looked at one, and seen in
//! generation G that it holds N bytes, those N bytes were written in G or before. Every copy made
//! later inherits that knowledge with the agent's memory, and gives such a line the same origin:
//! (G, source, place). Two records of one origin are one line.
//!
//! Bytes the first look after a copy finds, that no look before it had seen, could have been written
//! on either side of the copy. Nothing proves which, so their lines are left in doubt.

use generation::Id;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Origin {
    /// The generation in which the line was first seen; none when the id could not be read.
    pub generation: Option<Id>,
    /// The pipe or file, by an id given to it when it was first looked at.
    pub source: [u8; 16],
    /// Counts the times the file was emptied or replaced: its places start again from 0.
    pub epoch: u64,
    /// The line's bytes in the source, its newline included.
    pub start: u64,
    pub end: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub origin: Origin,
    pub maybe_old: bool,
}

/// The bytes up to `end`, from where the stretch before ends, were first seen in `generation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stretch {
    pub generation: Option<Id>,
    pub end: u64,
    /// They may have been written before it, too.
    pub maybe_old: bool,
}

/// Notes a look at a source: it held `end` bytes, in `generation`. The id was the same before and
/// after the look.
pub fn look(stretches: &mut Vec<Stretch>, generation: Option<Id>, end: u64) {
    match stretches.last_mut() {
        // Without an id, a stretch only grows, and stays in doubt.
        Some(last) if last.generation == generation => {
            last.end = last.end.max(end);
        }
        last => {
            // The first look in this generation, or no id at all: what is new since the look before
            // may be older than the generation.
            let from = last.map_or(0, |last| last.end);
            stretches.push(Stretch { generation, end: end.max(from), maybe_old: true });
            if generation.is_some() {
                stretches.push(Stretch { generation, end: end.max(from), maybe_old: false });
            }
        }
    }
}

/// Forgets the stretches that lie whole before `taken`: every line in them has its record.
pub fn forget(stretches: &mut Vec<Stretch>, taken: u64) {
    let keep = stretches.len().saturating_sub(1);
    let gone = stretches[..keep].iter().take_while(|stretch| stretch.end <= taken).count();
    stretches.drain(..gone);
}

/// Where a line's bytes were first seen, `None` when no look has seen them all.
pub fn seen(stretches: &[Stretch], source: [u8; 16], epoch: u64, start: u64, end: u64) -> Option<Seen> {
    let first = stretches.iter().find(|stretch| start < stretch.end)?;
    if stretches.last()?.end < end {
        return None;
    }
    // A line begun in one stretch and ended in a later one was finished after a copy: other copies
    // may have finished it otherwise.
    let maybe_old = first.maybe_old || first.end < end;
    Some(Seen { origin: Origin { generation: first.generation, source, epoch, start, end }, maybe_old })
}

#[cfg(test)]
mod tests {
    use super::*;

    const G0: Option<Id> = Some([0xa0; 16]);
    const G1: Option<Id> = Some([0xa1; 16]);
    const G2: Option<Id> = Some([0xa2; 16]);

    fn at(stretches: &[Stretch], start: u64, end: u64) -> (Option<Id>, bool) {
        let seen = seen(stretches, [1; 16], 0, start, end).unwrap();
        (seen.origin.generation, seen.maybe_old)
    }

    /// A source looked at while it was still empty, as `forklore run` has it done.
    fn fresh() -> Vec<Stretch> {
        let mut stretches = Vec::new();
        look(&mut stretches, G0, 0);
        stretches
    }

    #[test]
    fn what_was_seen_before_the_copy_has_one_origin_in_every_copy() {
        let mut original = fresh();
        look(&mut original, G0, 100);
        let (mut one, mut two) = (original.clone(), original.clone());
        look(&mut original, G0, 130);
        look(&mut one, G1, 120);
        look(&mut two, G2, 120);
        for stretches in [&original, &one, &two] {
            assert_eq!(at(stretches, 90, 100), (G0, false));
        }
    }

    #[test]
    fn what_no_look_had_seen_before_the_copy_stays_in_doubt() {
        let mut copy = fresh();
        look(&mut copy, G0, 100);
        look(&mut copy, G1, 120);
        assert_eq!(at(&copy, 100, 110), (G1, true));
        // Written after a look in the copy: the copy's own, for certain.
        look(&mut copy, G1, 140);
        assert_eq!(at(&copy, 120, 130), (G1, false));
    }

    #[test]
    fn a_line_finished_after_the_copy_stays_in_doubt() {
        let mut copy = fresh();
        look(&mut copy, G0, 100);
        look(&mut copy, G1, 100);
        look(&mut copy, G1, 120);
        assert_eq!(at(&copy, 95, 105), (G0, true));
        assert_eq!(at(&copy, 105, 110), (G1, false));
    }

    #[test]
    fn what_was_there_before_the_first_look_stays_in_doubt() {
        let mut stretches = Vec::new();
        look(&mut stretches, G0, 50);
        look(&mut stretches, G0, 70);
        assert_eq!(at(&stretches, 0, 10), (G0, true));
        assert_eq!(at(&stretches, 50, 60), (G0, false));
    }

    #[test]
    fn without_an_id_everything_stays_in_doubt() {
        let mut stretches = Vec::new();
        for end in [0, 10, 20] {
            look(&mut stretches, None, end);
        }
        assert_eq!(at(&stretches, 10, 20), (None, true));
        // And what comes once it can be read again is known only from the second look on.
        look(&mut stretches, G0, 30);
        look(&mut stretches, G0, 40);
        assert_eq!(at(&stretches, 20, 30), (G0, true));
        assert_eq!(at(&stretches, 30, 40), (G0, false));
    }

    #[test]
    fn what_has_its_record_is_forgotten_and_the_rest_is_not() {
        let mut stretches = fresh();
        look(&mut stretches, G0, 100);
        look(&mut stretches, G1, 120);
        forget(&mut stretches, 100);
        assert_eq!(at(&stretches, 100, 110), (G1, true));
        forget(&mut stretches, 120);
        look(&mut stretches, G1, 130);
        assert_eq!(at(&stretches, 120, 130), (G1, false));
        assert!(stretches.len() <= 2);
    }

    #[test]
    fn a_line_no_look_has_seen_whole_waits() {
        let stretches = fresh();
        assert_eq!(seen(&stretches, [1; 16], 0, 0, 5), None);
    }
}
