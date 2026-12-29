//! The commands that read the store: logs, tree and check.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufWriter, Write};

use serde_json::json;

use crate::Failure;
use crate::store::{Line, Member, Rollback, Store, Stored, join};

pub const STORE: &str = "/var/lib/forklore/store.db";

struct Asked {
    store: Store,
    json: bool,
    all: bool,
    words: Vec<String>,
}

fn asked(args: &[String]) -> Result<Asked, Failure> {
    let (mut path, mut json, mut all, mut words) = (STORE.to_owned(), false, false, Vec::new());
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--all" => all = true,
            "--store" => path = args.next().ok_or("--store PATH")?.clone(),
            flag if flag.starts_with('-') => return Err(format!("{flag} is not known").into()),
            word => words.push(word.to_owned()),
        }
    }
    Ok(Asked { store: Store::read(path.as_ref())?, json, all, words })
}

/// A machine by its id, or by its name when only one has it.
pub fn find<'a>(members: &'a [Member], word: &str) -> Result<&'a Member, Failure> {
    let named: Vec<_> = members.iter().filter(|member| member.id == word || member.name == word).collect();
    match named.as_slice() {
        [one] if one.heard.is_some() => Ok(one),
        [one] => Err(format!("{} was never heard from itself: see a copy of it", one.id).into()),
        [] => Err(format!("no machine {word} in the store: see `forklore tree`").into()),
        many => {
            let ids: Vec<_> = many.iter().map(|member| member.id.as_str()).collect();
            Err(format!("more than one machine is called {word}: {}", ids.join(", ")).into())
        }
    }
}

/// Text from a machine, made safe to print: nothing in it can move the cursor, change a colour or a
/// title, or turn the order of the letters around. Tabs stay.
pub fn plain(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for one in text.chars() {
        let turns = matches!(one, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        match one {
            '\t' => safe.push(one),
            _ if one.is_control() && one.is_ascii() => safe += &format!("\\x{:02x}", u32::from(one)),
            _ if one.is_control() || turns => safe += &format!("\\u{{{:x}}}", u32::from(one)),
            _ => safe.push(one),
        }
    }
    safe
}

/// UTC, to the millisecond.
fn time(wall: u64) -> String {
    let (seconds, millis) = (wall / 1_000_000_000, wall / 1_000_000 % 1000);
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Days to a date in the proleptic Gregorian calendar, with years that start in March.
    let shifted = days + 719_468;
    let (era, day) = (shifted / 146_097, shifted % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let date = of_year - (153 * month + 2) / 5 + 1;
    let (month, year) =
        if month < 10 { (month + 3, year + era * 400) } else { (month - 9, year + era * 400 + 1) };
    let (hour, minute, second) = (rest / 3600, rest / 60 % 60, rest % 60);
    format!("{year:04}-{month:02}-{date:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

pub fn logs(args: &[String]) -> Result<i32, Failure> {
    let asked = asked(args)?;
    let whose = asked.store.whose()?;
    let members = asked.store.members()?;
    let names: HashMap<&str, &str> =
        members.iter().map(|member| (member.id.as_str(), member.name.as_str())).collect();
    let (machine, history, whole) = match (asked.all, asked.words.as_slice()) {
        (true, []) => (None, asked.store.all()?, true),
        (false, [word]) => {
            let machine = find(&members, word)?;
            let (history, whole) = asked.store.history(&machine.id)?;
            (Some(machine.id.as_str()), history, whole)
        }
        _ => return Err("forklore logs MACHINE, or forklore logs --all".into()),
    };
    let undone = asked.store.undone(&whose, &members)?;
    let history = if asked.json {
        // As they are stored, the pieces of a long line too.
        let line = |stored: Stored| Line { undone: undone.lines.contains_key(&stored.line()), stored };
        history.into_iter().map(line).collect()
    } else {
        join(history, asked.all.then_some(&whose), &undone)
    };
    let mut out = BufWriter::new(std::io::stdout().lock());
    for Line { stored: Stored { hash, record, delivered_by, repeat_of }, undone } in &history {
        let undone = *undone;
        let author = record.written_in().and_then(|generation| whose.get(&generation)).map(String::as_str);
        let doubt = record::doubt::words(record.doubt);
        // Sent by another machine than the one that wrote it: that one had not sent it before.
        let rescued = author.is_some_and(|author| author != delivered_by);
        if asked.json {
            let line = json!({
                "time": time(record.wall),
                "author": author,
                "delivered_by": delivered_by,
                "stream": record.stream,
                "body": String::from_utf8_lossy(&record.body),
                "newline": record.newline,
                "uncertain": doubt,
                "undone": undone,
                "hash": record::hex(hash),
                "repeat_of": repeat_of.map(|hash| record::hex(&hash)),
                "written_in": record.written_in().map(|id| record::hex(&id)),
            });
            writeln!(out, "{line}")?;
            continue;
        }
        let name = match author.map(|author| (author, names.get(author).copied().unwrap_or_default())) {
            None => "?".to_owned(),
            Some((id, "")) => id.to_owned(),
            Some((_, name)) => name.to_owned(),
        };
        let name = plain(&name);
        let mut notes = Vec::new();
        if !doubt.is_empty() {
            notes.push(format!("uncertain: {}", doubt.join(", ")));
        } else if machine.is_some() && author != machine {
            notes.push("inherited".to_owned());
        }
        if undone {
            notes.push("undone".to_owned());
        }
        if rescued {
            notes.push(format!("delivered by {}", plain(names.get(delivered_by.as_str()).unwrap_or(&"?"))));
        }
        let notes = if notes.is_empty() { String::new() } else { format!("  [{}]", notes.join("; ")) };
        let body = plain(&String::from_utf8_lossy(&record.body));
        writeln!(out, "{}  {name}  {}  {body}{notes}", time(record.wall), plain(&record.stream))?;
    }
    out.flush()?;
    if !whole {
        eprintln!("the history starts here because a parent is missing: see `forklore check`");
        return Ok(1);
    }
    Ok(0)
}

#[derive(Default, Clone, Copy)]
struct Count {
    lines: u64,
    uncertain: u64,
    rescued: u64,
    undone: u64,
}

pub fn tree(args: &[String]) -> Result<i32, Failure> {
    let asked = asked(args)?;
    let whose = asked.store.whose()?;
    let members = asked.store.members()?;
    let undone = asked.store.undone(&whose, &members)?;
    let mut counts: HashMap<&str, Count> = HashMap::new();
    let mut unknown = 0;
    for Line { stored: line, undone: taken_back } in join(asked.store.all()?, Some(&whose), &undone) {
        let author = line.record.written_in().and_then(|generation| whose.get(&generation));
        let Some(author) = author else {
            unknown += 1;
            continue;
        };
        let count = counts.entry(author).or_default();
        count.lines += 1;
        count.uncertain += u64::from(line.record.doubt != 0);
        count.rescued += u64::from(*author != line.delivered_by);
        count.undone += u64::from(taken_back);
    }
    let count = |member: &Member| counts.get(member.id.as_str()).copied().unwrap_or_default();
    if asked.json {
        let machines: Vec<_> = members
            .iter()
            .map(|member| {
                let count = count(member);
                json!({
                    "id": member.id, "name": member.name,
                    "parent": member.parent, "missed_between": member.missed, "heard": member.heard.map(time),
                    "lines": count.lines, "uncertain": count.uncertain, "rescued": count.rescued,
                    "undone": count.undone,
                })
            })
            .collect();
        let one = |one: &Rollback| json!({ "machine": one.machine, "point": one.point, "goes_on_as": one.successor });
        let rollbacks: Vec<_> = undone.rollbacks.iter().map(one).collect();
        println!(
            "{}",
            json!({ "machines": machines, "rollbacks": rollbacks, "lines_of_unknown_machines": unknown })
        );
        return Ok(0);
    }
    let mut children: BTreeMap<Option<&str>, Vec<&Member>> = BTreeMap::new();
    for member in &members {
        children.entry(member.parent.as_deref()).or_default().push(member);
    }
    let label = |member: &Member| {
        let Count { lines, uncertain, rescued, undone: taken_back } = count(member);
        let mut label = member.id.clone();
        if !member.name.is_empty() {
            label += &format!("  {}", member.name);
        }
        label += &format!("  {lines} line{}", if lines == 1 { "" } else { "s" });
        if uncertain > 0 {
            label += &format!(", {uncertain} uncertain");
        }
        if rescued > 0 {
            label += &format!(", {rescued} delivered by a copy");
        }
        if member.missed {
            label += "  (a copy in between was not seen)";
        }
        if taken_back > 0 {
            label += &format!(", {taken_back} undone");
        }
        for one in undone.rollbacks.iter().filter(|one| one.machine == member.id) {
            label += "  (rolled back";
            if let Some(point) = &one.point {
                label += &format!(" to {point}");
            }
            label += &format!(", goes on as {})", one.successor);
        }
        if member.heard.is_none() {
            label += "  (never heard from itself)";
        }
        plain(&label)
    };
    // Depth first, with what is drawn before each child of a machine.
    let mut left: Vec<(&Member, String, String)> = children
        .get(&None)
        .into_iter()
        .flatten()
        .rev()
        .map(|member| (*member, String::new(), String::new()))
        .collect();
    while let Some((member, lead, below)) = left.pop() {
        println!("{lead}{}", label(member));
        let under = children.get(&Some(member.id.as_str())).map_or(&[][..], Vec::as_slice);
        for (at, child) in under.iter().enumerate().rev() {
            let last = at + 1 == under.len();
            left.push((
                child,
                format!("{below}{}", if last { "└─ " } else { "├─ " }),
                format!("{below}{}", if last { "   " } else { "│  " }),
            ));
        }
    }
    if unknown > 0 {
        println!("{unknown} lines whose machine is not known");
    }
    Ok(0)
}

pub fn check(args: &[String]) -> Result<i32, Failure> {
    let asked = asked(args)?;
    let checked = asked.store.check()?;
    let good = checked.wrong.is_empty();
    if asked.json {
        println!(
            "{}",
            json!({
                "ok": good, "records": checked.records, "lines": checked.lines,
                "repeats": checked.repeats, "uncertain": checked.uncertain, "wrong": checked.wrong,
            })
        );
    } else {
        for wrong in &checked.wrong {
            println!("WRONG  {}", plain(wrong));
        }
        println!(
            "{}: {} records, {} lines, {} proven repeats shown once, {} uncertain",
            if good { "ok" } else { "NOT OK" },
            checked.records,
            checked.lines,
            checked.repeats,
            checked.uncertain
        );
    }
    Ok(i32::from(!good))
}

#[cfg(test)]
mod tests {
    use super::{plain, time};

    #[test]
    fn a_line_cannot_change_the_terminal() {
        assert_eq!(plain("a\tb \\ é 日本 ✓"), "a\tb \\ é 日本 ✓");
        assert_eq!(plain("\x1b[2Jgone\r\n\x07\x7f"), r"\x1b[2Jgone\x0d\x0a\x07\x7f");
        assert_eq!(plain("\u{9b}31m \u{202e}txt"), r"\u{9b}31m \u{202e}txt");
    }

    #[test]
    fn times_are_utc() {
        assert_eq!(time(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(time(951_782_400_000_000_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(time(1_798_494_370_156_992_453), "2026-12-28T21:46:10.156Z");
    }
}
