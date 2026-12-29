use record::{Seen, doubt};

use super::*;

const G0: Id = [0xa0; 16];
const G1: Id = [0xa1; 16];
const G2: Id = [0xa2; 16];

struct Place {
    store: Store,
    _directory: tempfile::TempDir,
}

fn place() -> Place {
    let directory = tempfile::tempdir().unwrap();
    Place { store: Store::open(&directory.path().join("store.db")).unwrap(), _directory: directory }
}

/// A line written and taken in one generation, at a place in one source.
fn line(parent: Hash, generation: Id, at: u64, body: &str) -> Record {
    struct Always(Id);
    impl generation::Generation for Always {
        fn life(&self) -> Option<generation::Life> {
            Some(generation::Life { id: self.0, number: 0 })
        }
    }
    let end = at + body.len() as u64 + 1;
    let origin = Origin { generation: Some(generation), source: [5; 16], epoch: 0, start: at, end };
    let seen = Seen { origin, maybe_old: false };
    Record::take(parent, &Always(generation), seen, "stdout", body.as_bytes(), true)
}

fn chain(mut parent: Hash, generation: Id, lines: &[(u64, &str)]) -> Vec<Record> {
    let next = |(at, body): &(u64, &str)| {
        let record = line(parent, generation, *at, body);
        parent = record.hash();
        record
    };
    lines.iter().map(next).collect()
}

fn answer(lives: &[(Id, &str)], head: Hash, records: &[Record]) -> PullAnswer {
    let life = |(number, (generation, machine)): (usize, &(Id, &str))| proto::Life {
        generation: generation.to_vec(),
        machine: Some((*machine).to_owned()),
        number: number as u64,
    };
    PullAnswer {
        generation: lives.last().map(|(generation, _)| generation.to_vec()),
        lives: lives.iter().enumerate().map(life).collect(),
        head: records.last().map_or(head, Record::hash).to_vec(),
        records: records.iter().map(|record| wire::to_wire(record).encode_to_vec()).collect(),
    }
}

impl Place {
    fn take(&mut self, machine: &str, lives: &[(Id, &str)], head: Hash, records: &[Record]) {
        let machine = Machine { id: machine.into(), name: String::new() };
        let last = self.store.take(&machine, answer(lives, head, records)).unwrap();
        assert_eq!(last, records.last().map(Record::hash));
    }

    fn bodies(&self) -> Vec<String> {
        self.store.all().unwrap().iter().map(body).collect()
    }

    fn history(&self, machine: &str) -> Vec<String> {
        let (history, whole) = self.store.history(machine).unwrap();
        assert!(whole);
        history.iter().map(body).collect()
    }

    fn check(&self) -> Checked {
        let checked = self.store.check().unwrap();
        assert_eq!(checked.wrong, Vec::<String>::new());
        checked
    }
}

fn body(one: &Stored) -> String {
    String::from_utf8_lossy(&one.record.body).into_owned()
}

const ORIGINAL: &[(Id, &str)] = &[(G0, "original")];
const ONE: &[(Id, &str)] = &[(G0, "original"), (G1, "one")];
const TWO: &[(Id, &str)] = &[(G0, "original"), (G2, "two")];

/// Run 5 of the feasibility gates, for good: evidence/run-52391649736, gate2-2cpu-b, round 5. Copies
/// 2 and 10 each wrote a record with this same nonce and these same two clock readings. Here they
/// have the same parent, stream, place and text too: the id alone tells them apart.
#[test]
fn two_copies_records_that_differ_in_nothing_but_the_id_are_both_kept() {
    let mut place = place();
    let inherited = line(NO_PARENT, G0, 0, "inherited");
    let twin = |generation: Id| Record {
        parent: inherited.hash(),
        nonce: 0xf778_049a_51a0_bce6_9e12_3599_fb39_f273_u128.to_be_bytes(),
        monotonic: 4_492_455_330,
        wall: 1_798_494_370_156_992_453,
        ..line(inherited.hash(), generation, 10, "same text")
    };
    let (one, two) = (twin(G1), twin(G2));
    let nameless = |record: &Record| {
        let origin = Origin { generation: None, ..record.origin.clone() };
        Record { before: None, after: None, origin, ..record.clone() }
    };
    assert_eq!(nameless(&one), nameless(&two), "they differ in more than the id");

    place.take("one", ONE, NO_PARENT, &[inherited.clone(), one]);
    place.take("two", TWO, NO_PARENT, &[inherited, two]);
    assert_eq!(place.bodies(), ["inherited", "same text", "same text"]);
    assert_eq!(place.history("one"), ["inherited", "same text"]);
    assert_eq!(place.history("two"), ["inherited", "same text"]);
    let checked = place.check();
    assert_eq!((checked.records, checked.repeats, checked.uncertain), (3, 0, 0));
}

#[test]
fn the_same_two_records_without_an_id_are_both_kept_too() {
    let mut place = place();
    let mut twin = line(NO_PARENT, G1, 0, "same text");
    (twin.before, twin.after, twin.origin.generation) = (None, None, None);
    twin.doubt = doubt::NO_ID | doubt::MAYBE_OLD;
    place.take("one", &[], NO_PARENT, &[twin.clone()]);
    // Sent again by the same machine, as after a lost confirmation: that is the one record.
    place.take("one", &[], NO_PARENT, &[twin.clone()]);
    assert_eq!(place.bodies(), ["same text"]);
    place.take("two", &[], NO_PARENT, &[twin]);
    assert_eq!(place.bodies(), ["same text", "same text"]);
    assert_eq!(place.check().uncertain, 2);
    assert_eq!(place.history("two"), ["same text"]);
}

#[test]
fn unsent_lines_that_twenty_copies_hold_are_stored_once() {
    let mut place = place();
    let lines: Vec<String> = (0..50).map(|n| format!("line {n}")).collect();
    let lines: Vec<(u64, &str)> =
        lines.iter().enumerate().map(|(at, line)| (at as u64 * 10, line.as_str())).collect();
    let unsent = chain(NO_PARENT, G0, &lines);
    place.take("original", ORIGINAL, NO_PARENT, &unsent);
    for copy in 1..=20u8 {
        let name = format!("copy {copy}");
        place.take(&name, &[(G0, "original"), ([copy; 16], &name)], NO_PARENT, &unsent);
    }
    assert_eq!(place.bodies().len(), 50);
    assert_eq!(place.check().records, 50);
    assert_eq!(place.history("copy 20").len(), 50);
}

#[test]
fn a_line_read_after_the_copy_is_one_line_when_its_place_proves_it() {
    let mut place = place();
    // Both read it after the copy. The original saw it before, and the copy inherited that.
    let original = line(NO_PARENT, G0, 0, "unread");
    let mut copy = line(NO_PARENT, G1, 0, "unread");
    copy.origin.generation = Some(G0);
    let own = line(copy.hash(), G1, 7, "after");
    place.take("one", ONE, NO_PARENT, &[copy, own]);
    place.take("original", ORIGINAL, NO_PARENT, &[original]);
    assert_eq!(place.bodies(), ["unread", "after"]);
    assert_eq!(place.history("one"), ["unread", "after"]);
    assert_eq!(place.history("original"), ["unread"]);
    let checked = place.check();
    assert_eq!((checked.records, checked.lines, checked.repeats), (3, 2, 1));
}

#[test]
fn a_line_that_may_be_a_repeat_is_kept_when_nothing_proves_it() {
    let mut place = place();
    let original = line(NO_PARENT, G0, 0, "unread");
    for doubt in [doubt::MAYBE_OLD, doubt::CUT] {
        let mut copy = line(NO_PARENT, G1, 0, "unread");
        copy.origin.generation = Some(G0);
        copy.doubt = doubt;
        place.take("one", ONE, NO_PARENT, &[copy]);
    }
    place.take("original", ORIGINAL, NO_PARENT, &[original]);
    assert_eq!(place.bodies().len(), 3);
    assert_eq!(place.check().uncertain, 2);
}

#[test]
fn copies_deliver_for_an_original_that_is_gone() {
    let mut place = place();
    let unsent = chain(NO_PARENT, G0, &[(0, "one"), (4, "two")]);
    place.take("one", ONE, NO_PARENT, &unsent);
    let whose = place.store.whose().unwrap();
    assert_eq!(whose[&G0], "original");
    let members = place.store.members().unwrap();
    let original = members.iter().find(|member| member.id == "original").unwrap();
    assert_eq!((original.heard, &original.parent), (None, &None));
    let copy = members.iter().find(|member| member.id == "one").unwrap();
    assert_eq!(copy.parent.as_deref(), Some("original"));
}

#[test]
fn a_pull_is_believed_over_what_a_copy_was_told() {
    let mut place = place();
    // The copy's memory calls G1 "original": it was made while init was still speaking to that.
    place.take("three", &[(G0, "original"), (G1, "original"), (G2, "three")], NO_PARENT, &[]);
    assert_eq!(place.store.whose().unwrap()[&G1], "original");
    place.take("one", ONE, NO_PARENT, &[]);
    assert_eq!(place.store.whose().unwrap()[&G1], "one");
}

#[test]
fn a_machine_that_slept_is_one_machine_in_the_tree() {
    let mut place = place();
    place.take("original", ORIGINAL, NO_PARENT, &[]);
    place.take("original", &[(G0, "original"), (G1, "original")], NO_PARENT, &[]);
    place.take("two", &[(G0, "original"), (G1, "original"), (G2, "two")], NO_PARENT, &[]);
    let parents: Vec<_> =
        place.store.members().unwrap().into_iter().map(|member| (member.id, member.parent)).collect();
    assert_eq!(parents, [("original".into(), None), ("two".into(), Some("original".into()))]);
}

const G3: Id = [0xa3; 16];

/// The bodies of the lines that are undone.
fn taken_back(place: &Place) -> Vec<String> {
    let (whose, members) = (place.store.whose().unwrap(), place.store.members().unwrap());
    let undone = place.store.undone(&whose, &members).unwrap().lines;
    place.store.all().unwrap().iter().filter(|one| undone.contains_key(&one.hash)).map(body).collect()
}

#[test]
fn what_was_written_after_the_point_is_undone_and_kept() {
    let mut place = place();
    let before = chain(NO_PARENT, G0, &[(0, "one"), (4, "two")]);
    let at = before[1].hash();
    place.take("original", ORIGINAL, NO_PARENT, &before);
    place.take("original", ORIGINAL, NO_PARENT, &chain(at, G0, &[(8, "gone 1"), (15, "gone 2")]));
    place.store.undo("original", "one", Some("pnt")).unwrap();
    // The new machine has not reported, so nothing is said yet.
    assert!(taken_back(&place).is_empty());
    place.take("one", ONE, NO_PARENT, &chain(at, G1, &[(8, "again")]));
    assert_eq!(taken_back(&place), ["gone 1", "gone 2"]);
    assert_eq!(place.bodies(), ["one", "two", "gone 1", "gone 2", "again"]);
    assert_eq!(place.history("one"), ["one", "two", "again"]);
    // A copy that was only a copy is not undone, though it has the undone lines in its history.
    let tail = place.store.history("original").unwrap().0.last().unwrap().hash;
    place.take("two", TWO, NO_PARENT, &chain(tail, G2, &[(22, "lives")]));
    assert_eq!(taken_back(&place), ["gone 1", "gone 2"]);
    place.check();
    assert!(place.store.redo("original", "one").unwrap());
    assert!(!place.store.redo("original", "one").unwrap());
    assert!(taken_back(&place).is_empty());
}

#[test]
fn going_back_further_undoes_what_the_first_rollback_had_kept() {
    let mut place = place();
    let lines = chain(NO_PARENT, G0, &[(0, "one"), (4, "two"), (8, "three")]);
    place.take("original", ORIGINAL, NO_PARENT, &lines);
    // First back to after "two", then back to after "one".
    place.take("one", ONE, NO_PARENT, &chain(lines[1].hash(), G1, &[(8, "a")]));
    place.store.undo("original", "one", Some("later")).unwrap();
    assert_eq!(taken_back(&place), ["three"]);
    let lives = &[(G0, "original"), (G3, "three")];
    place.take("three", lives, NO_PARENT, &chain(lines[0].hash(), G3, &[(4, "b")]));
    place.store.undo("one", "three", None).unwrap();
    assert_eq!(taken_back(&place), ["two", "three", "a"]);
    // Each counts for the machine that wrote it, not for the last one that was rolled back.
    let (whose, members) = (place.store.whose().unwrap(), place.store.members().unwrap());
    let undone = place.store.undone(&whose, &members).unwrap();
    assert_eq!((undone.count_of("original"), undone.count_of("one"), undone.count_of("three")), (2, 1, 0));
    assert_eq!(place.history("three"), ["one", "b"]);
}

#[test]
fn a_machine_that_was_copied_before_its_agent_looked_is_missed_and_the_tree_says_so() {
    let mut place = place();
    place.take("a", &[(G0, "a")], NO_PARENT, &[]);
    // b was started from a and copied at once: c knows a, and that there was one more.
    let mut told = answer(&[(G0, "a"), (G2, "c")], NO_PARENT, &[]);
    told.lives[1].number = 2;
    let c = Machine { id: "c".into(), name: String::new() };
    place.store.take(&c, told).unwrap();
    place.take("d", &[(G0, "a"), (G1, "d")], NO_PARENT, &[]);
    let members = place.store.members().unwrap();
    let found: Vec<_> =
        members.iter().map(|one| (one.id.as_str(), one.parent.as_deref(), one.missed)).collect();
    assert_eq!(found, [("a", None, false), ("c", Some("a"), true), ("d", Some("a"), false)]);
}

#[test]
fn a_generation_that_two_machines_answer_with_is_nobodys_and_nothing_is_lost() {
    let mut place = place();
    place.take("one", &[(G1, "one")], NO_PARENT, &[line(NO_PARENT, G1, 0, "a")]);
    place.take("two", &[(G1, "two")], NO_PARENT, &[line(NO_PARENT, G1, 0, "b")]);
    assert!(!place.store.whose().unwrap().contains_key(&G1));
    assert_eq!(place.bodies(), ["a", "b"]);
}

/// A line in pieces, as the agent takes one that is too long.
fn pieces(parent: Hash, generation: Id, at: u64, bodies: &[&[u8]]) -> Vec<Record> {
    let (mut parent, mut at, mut records) = (parent, at, Vec::new());
    for (n, body) in bodies.iter().enumerate() {
        let last = n + 1 == bodies.len();
        let mut record = line(parent, generation, at, "");
        record.body = body.to_vec();
        record.newline = last;
        record.origin.end = at + body.len() as u64 + u64::from(last);
        (parent, at) = (record.hash(), record.origin.end);
        records.push(record);
    }
    records
}

#[test]
fn the_pieces_of_a_long_line_are_one_line_also_across_a_copy() {
    let mut place = place();
    // The cut falls inside a letter of two bytes.
    let (first, last) =
        ([&vec![b'a'; record::LONGEST - 1][..], &[0xc3]].concat(), [&[0xa9][..], b" end"].concat());
    let mut records = chain(NO_PARENT, G0, &[(0, "before")]);
    let long = pieces(records[0].hash(), G0, 7, &[&first, &last]);
    records.extend(long.clone());
    place.take("original", &[(G0, "original")], NO_PARENT, &records);
    // The copy was made between the pieces, and read the second one itself.
    let mut own = pieces(long[0].hash(), G1, 7 + record::LONGEST as u64, &[&last]);
    own[0].doubt = doubt::MAYBE_OLD;
    place.take("one", &[(G0, "original"), (G1, "one")], NO_PARENT, &own);
    place.check();

    let whole = format!("{}é end", "a".repeat(record::LONGEST - 1));
    let text = |one: &Line| String::from_utf8_lossy(&one.stored.record.body).into_owned();
    let whose = place.store.whose().unwrap();
    let undone = Undone::default();
    let all = join(place.store.all().unwrap(), Some(&whose), &undone);
    assert_eq!(all.iter().map(text).collect::<Vec<_>>()[..2], ["before".to_owned(), whole.clone()]);
    // The copy's piece alone: whether it is the same line's end is not proven.
    assert_eq!(all.len(), 3);
    let of_one = join(place.store.history("one").unwrap().0, None, &undone);
    assert_eq!(of_one.iter().map(text).collect::<Vec<_>>(), ["before".to_owned(), whole]);
    assert_eq!(of_one[1].stored.record.doubt, doubt::MAYBE_OLD);
}

#[test]
fn an_index_that_grows_says_what_a_new_one_says() {
    let mut place = place();
    let mut index = Index::default();
    let mut look = |place: &Place| {
        index.more(&place.store).unwrap();
        let mut new = Index::default();
        new.more(&place.store).unwrap();
        let (members, heads) = (place.store.members().unwrap(), place.store.heads().unwrap());
        let said = |index: &Index| {
            let authors = index.authors(&place.store.whose().unwrap(), &members);
            let undone = index.undone(&place.store.rollbacks().unwrap(), &members, &authors, &heads);
            let mut views = vec![index.runs(index.every_line(), None, &authors, &members, &undone)];
            for (at, member) in members.iter().enumerate() {
                let (history, whole) = index.history(&member.id, &heads[&member.id]);
                assert!(whole);
                assert_eq!(history.len(), place.store.history(&member.id).unwrap().0.len());
                views.push(index.runs(history.into_iter(), Some(at), &authors, &members, &undone));
            }
            (views, index.parts.clone(), index.len(), index.repeats, index.missing(&heads))
        };
        assert_eq!(said(&index), said(&new));
        said(&new).0
    };
    let shared = chain(NO_PARENT, G0, &[(0, "one"), (4, "two")]);
    place.take("original", &[(G0, "original")], NO_PARENT, &shared[..1]);
    look(&place);
    place.take("copy", &[(G0, "original"), (G1, "copy")], NO_PARENT, &shared);
    place.take("original", &[(G0, "original")], shared[0].hash(), &shared[1..]);
    look(&place);
    let own = chain(shared[1].hash(), G1, &[(8, "three")]);
    place.take("copy", &[(G0, "original"), (G1, "copy")], NO_PARENT, &own);
    let later = chain(shared[1].hash(), G0, &[(8, "gone")]);
    place.take("original", &[(G0, "original")], NO_PARENT, &later);
    place.store.undo("original", "copy", None).unwrap();
    let views = look(&place);
    let kinds = |view: &[index::Run]| view.iter().map(|run| (run.1, run.2)).collect::<Vec<_>>();
    use index::Kind::{Inherited, Own, Rescued, Undone};
    // Of machines by their ids: the copy, then the original. The copy sent line two first.
    assert_eq!(kinds(&views[1]), [(1, Inherited), (1, Rescued), (1, Own)]);
    assert_eq!(kinds(&views[2]), [(1, Own), (1, Rescued), (1, Undone)]);
}

/// Writes a store of many lines, for the test of the page in a browser: a machine, and two copies of
/// it that go on, one of them rolled back. MANY says how many lines, STORE where to.
#[test]
#[ignore = "only makes a large store"]
fn a_large_store() {
    let many: u64 = std::env::var("MANY").map_or(1_000_000, |many| many.parse().unwrap());
    let mut store = Store::open(Path::new(&std::env::var("STORE").unwrap())).unwrap();
    store.db.pragma_update(None, "synchronous", "OFF").unwrap();
    let mut write = |id: &str, lives: &[(Id, &str)], mut head: Hash, lines: std::ops::Range<u64>| {
        let generation = lives.last().unwrap().0;
        for from in lines.clone().step_by(5000) {
            let texts: Vec<_> = (from..lines.end.min(from + 5000))
                .map(|n| (n * 100, format!("order {n} paid by card")))
                .collect();
            let records = chain(
                head,
                generation,
                &texts.iter().map(|(at, text)| (*at, text.as_str())).collect::<Vec<_>>(),
            );
            store.take(&Machine { id: id.into(), name: id.into() }, answer(lives, head, &records)).unwrap();
            head = records.last().unwrap().hash();
        }
        head
    };
    let (first, second) = (many / 2, many * 3 / 4);
    let point = write("shop", &[(G0, "shop")], NO_PARENT, 1..first + 1);
    write("shop-2", &[(G0, "shop"), (G1, "shop-2")], point, first + 1..second);
    // One line in nine pieces, with letters of two bytes, one byte off the places of the cuts.
    let long = format!("x{}", "é".repeat(4 * record::LONGEST));
    let bodies: Vec<_> = long.as_bytes().chunks(record::LONGEST).collect();
    let head = write("shop-3", &[(G0, "shop"), (G2, "shop-3")], point, second..many);
    let machine = Machine { id: "shop-3".into(), name: "shop-3".into() };
    store
        .take(&machine, answer(&[(G0, "shop"), (G2, "shop-3")], head, &pieces(head, G2, many * 100, &bodies)))
        .unwrap();
    store.undo("shop-2", "shop-3", Some("point")).unwrap();
}

#[test]
fn check_finds_what_was_changed_and_what_is_missing() {
    let mut place = place();
    place.take("original", ORIGINAL, NO_PARENT, &chain(NO_PARENT, G0, &[(0, "a"), (2, "b"), (4, "c")]));
    place.check();
    let wrong = |place: &Place| place.store.check().unwrap().wrong.len();
    place.store.db.execute("UPDATE records SET body = X'78' WHERE n = 1", []).unwrap();
    assert_eq!(wrong(&place), 1);
    place.store.db.execute("DELETE FROM records WHERE n = 2", []).unwrap();
    assert_eq!(wrong(&place), 2);
    assert!(!place.store.history("original").unwrap().1);
}

#[test]
fn an_answer_that_skips_a_record_is_not_stored() {
    let mut place = place();
    let mut lines = chain(NO_PARENT, G0, &[(0, "a"), (2, "b"), (4, "c")]);
    lines.remove(1);
    let machine = Machine { id: "original".into(), name: String::new() };
    assert!(place.store.take(&machine, answer(ORIGINAL, NO_PARENT, &lines)).is_err());
    assert!(place.bodies().is_empty());
}
