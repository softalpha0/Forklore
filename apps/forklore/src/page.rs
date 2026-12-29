//! `forklore page`: the tree and every machine's lines, in one page to read. It is served to this
//! computer only, or saved as one file that opens anywhere.
//!
//! A store can hold millions of lines, so the page gets them in pieces: the machines first, then for
//! the one that is looked at which lines it has, and the text only of the lines on the screen. All
//! three are the same in a saved file, where they stand beside each other.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use record::{Hash, NO_PARENT, doubt};
use serde_json::{Value, json};

use crate::Failure;
use crate::show::{STORE, plain};
use crate::store::index::{Index, Kind, Place, Run};
use crate::store::{Member, Rollback, Store};

const PAGE: &str = include_str!("page.html");
const LISTEN: &str = "127.0.0.1:8080";

/// What the store says besides the records themselves.
#[derive(Default, PartialEq)]
struct About {
    records: usize,
    members: Vec<Member>,
    authors: Vec<Option<usize>>,
    rollbacks: Vec<Rollback>,
    heads: HashMap<String, Hash>,
}

struct Book {
    store: Store,
    damage: Option<String>,
    index: Index,
    /// SQLite's number for what was last read.
    read: Option<i64>,
    about: About,
    /// Goes up when anything that the page shows has changed. Begins at the time the program did, so
    /// that a page that was open before does not take it for what it knows.
    version: u64,
    undone: HashMap<Place, usize>,
    front: String,
}

impl Book {
    fn open(store: Store) -> Result<Self, Failure> {
        let mut book = Self {
            damage: store.damage()?,
            store,
            index: Index::default(),
            read: None,
            about: About::default(),
            version: u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?,
            undone: HashMap::new(),
            front: String::new(),
        };
        book.look()?;
        Ok(book)
    }

    /// Reads what is new in the store.
    fn look(&mut self) -> Result<(), Failure> {
        let read = self.store.version()?;
        if self.read == Some(read) {
            return Ok(());
        }
        let still = self.store.still()?;
        self.index.more(&self.store)?;
        let (whose, mut members) = (self.store.whose()?, self.store.members()?);
        // When a machine was last heard changes all the time, and the page does not say it.
        members.iter_mut().for_each(|member| member.heard = member.heard.map(|_| 0));
        let about = About {
            records: self.index.len(),
            authors: self.index.authors(&whose, &members),
            rollbacks: self.store.rollbacks()?,
            heads: self.store.heads()?,
            members,
        };
        let recorded = self.store.recorded()?;
        drop(still);
        if self.read.replace(read).is_some() && about == self.about {
            return Ok(());
        }
        self.about = about;
        self.version += 1;
        let About { members, authors, rollbacks, heads, .. } = &self.about;
        self.undone = self.index.undone(rollbacks, members, authors, heads);
        self.front = self.front(recorded.as_ref());
        Ok(())
    }

    /// The machines, and how many lines each has.
    fn front(&self, recorded: Option<&(String, String)>) -> String {
        let About { members, rollbacks, heads, .. } = &self.about;
        let place = |id: &str| members.iter().position(|member| member.id == id);
        let senders: Vec<_> = self.index.senders.iter().map(|id| place(id)).collect();
        let (mut lines, mut total) = (vec![0; members.len()], 0);
        let mut sent = vec![false; members.len()];
        for Run(first, count, kind, author, _) in self.runs(None) {
            total += count;
            let Some(author) = author else { continue };
            lines[author] += count;
            // Whether it sent any line of its own: only a line in doubt or undone has to be asked.
            let own = |at| senders[self.index.sent_by(at) as usize] == Some(author);
            sent[author] |= kind == Kind::Own || (kind != Kind::Rescued && (first..first + count).any(own));
        }
        let machines: Vec<Value> = members
            .iter()
            .enumerate()
            .map(|(at, member)| {
                json!({
                    "id": plain(&member.id), "name": plain(&member.name), "lines": lines[at], "sent": sent[at],
                    "heard": member.heard.is_some(), "missed": member.missed,
                    "parent": member.parent.as_deref().and_then(place),
                    "empty": heads.get(&member.id).is_none_or(|head| *head == NO_PARENT),
                })
            })
            .collect();
        let rollbacks: Vec<_> =
            rollbacks.iter().map(|one| json!([place(&one.machine), place(&one.successor)])).collect();
        let doubts: Vec<_> =
            (0..8).map(|bit| 1 << bit).map(|bit| doubt::words(bit).first().copied()).collect();
        let wrong =
            self.index.wrong.len() + self.index.missing(heads).len() + usize::from(self.damage.is_some());
        text(&json!({
            "version": self.version, "machines": machines, "senders": senders, "rollbacks": rollbacks,
            "lines": total, "records": self.index.len(),
            "parts": self.index.parts.iter().map(|(first, _)| first).collect::<Vec<_>>(),
            "doubts": doubts, "wrong": wrong,
            "recorded": recorded.map(|(run, about)| json!({ "run": run, "about": about })),
        }))
    }

    fn runs(&self, machine: Option<usize>) -> Vec<Run> {
        let About { members, authors, heads, .. } = &self.about;
        let Some(at) = machine else {
            return self.index.runs(self.index.every_line(), None, authors, members, &self.undone);
        };
        let id = &members[at].id;
        let history = heads.get(id).map(|head| self.index.history(id, head).0).unwrap_or_default();
        self.index.runs(history.into_iter(), machine, authors, members, &self.undone)
    }

    /// Which lines a machine has, or all lines: runs of [first record, how many, kind, who wrote
    /// them], and for a long line its other pieces.
    fn view(&self, machine: Option<usize>) -> Result<String, Failure> {
        let mut all = String::from("[");
        for (n, Run(first, count, kind, author, pieces)) in self.runs(machine).into_iter().enumerate() {
            let author = author.map_or("null".to_owned(), |author| author.to_string());
            let comma = if n == 0 { "" } else { "," };
            write!(all, "{comma}[{first},{count},{},{author}", kind as u8)?;
            if !pieces.is_empty() {
                let pieces: Vec<_> = pieces.iter().map(|(at, letter)| json!([at, plain(letter)])).collect();
                write!(all, ",{}", text(&Value::from(pieces)))?;
            }
            all.push(']');
        }
        all.push(']');
        Ok(all)
    }

    /// The text of a part's lines: [when, text, who sent it, doubt], and for a piece of a long line
    /// what is left of the letters that were cut through, before and after its text.
    fn part(&self, part: usize) -> Result<String, Failure> {
        let (first, from) = self.index.parts[part];
        let end = self.index.parts.get(part + 1).map_or(self.index.len(), |(next, _)| *next as usize);
        let records = self.store.part(from, end - first as usize)?;
        let rows = (first..).zip(&records).map(|(place, one)| {
            let body = &one.record.body;
            let words = |bytes| plain(&String::from_utf8_lossy(bytes));
            let (head, tail) = self.index.torn(place);
            let middle = words(&body[head..body.len() - tail]);
            let mut row =
                json!([one.record.wall / 1_000_000, middle, self.index.sent_by(place), one.record.doubt]);
            if let (true, Some(row)) = (head + tail > 0, row.as_array_mut()) {
                row.push(json!([words(&body[..head]), words(&body[body.len() - tail..])]));
            }
            row
        });
        Ok(text(&rows.collect()))
    }

    /// One file with everything in it.
    fn save(&self, file: &Path) -> Result<(), Failure> {
        // Under its own name only once it is whole: a page that others open may be saved over.
        let half = file.with_added_extension("part");
        let mut to = BufWriter::new(std::fs::File::create(&half)?);
        let (before, after) = page(&self.front);
        to.write_all(before.as_bytes())?;
        let mut element = |id: String, text: String| {
            writeln!(to, "<script type=\"application/json\" id=\"{id}\">{text}</script>")
        };
        element("view-all".to_owned(), self.view(None)?)?;
        for at in 0..self.about.members.len() {
            element(format!("view-{at}"), self.view(Some(at))?)?;
        }
        for at in 0..self.index.parts.len() {
            element(format!("part-{at}"), self.part(at)?)?;
        }
        to.write_all(after.as_bytes())?;
        to.into_inner()?.sync_all()?;
        std::fs::rename(&half, file)?;
        Ok(())
    }

    /// What the page asks for by this path; none for a path that is not known, or no longer.
    fn asked(&mut self, path: &str) -> Result<Option<(&'static str, String)>, Failure> {
        const JSON: &str = "application/json";
        let words: Vec<_> = path.split('/').skip(1).collect();
        let current = |version: &str, book: &Self| version == book.version.to_string();
        Ok(match words.as_slice() {
            [""] => {
                self.look()?;
                let (before, after) = page(&self.front);
                let before = before.replacen("data-from=\"file\"", "data-from=\"forklore\"", 1);
                Some(("text/html; charset=utf-8", before + &after))
            }
            ["front"] => {
                self.look()?;
                Some((JSON, self.front.clone()))
            }
            ["view", version, "all"] if current(version, self) => Some((JSON, self.view(None)?)),
            ["view", version, at] if current(version, self) => match at.parse() {
                Ok(at) if at < self.about.members.len() => Some((JSON, self.view(Some(at))?)),
                _ => None,
            },
            ["part", at] => match at.parse() {
                Ok(at) if at < self.index.parts.len() => Some((JSON, self.part(at)?)),
                _ => None,
            },
            _ => None,
        })
    }
}

/// JSON that can stand in a page: nothing in it can end the element it is in.
fn text(data: &Value) -> String {
    data.to_string().replace('<', "\\u003c")
}

/// The page around its data: what comes before the lines of a saved file, and after them.
fn page(front: &str) -> (String, String) {
    let (before, after) = PAGE.split_once("<!--LINES-->").unwrap_or((PAGE, ""));
    (before.replacen("/*FRONT*/", front, 1), after.to_owned())
}

fn answer(book: &mut Book, listen: &str, stream: &mut TcpStream) -> Result<(), Failure> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut asked = Vec::new();
    for line in BufReader::new(std::io::Read::take(&*stream, 16 << 10)).lines() {
        let line = line?;
        if line.is_empty() {
            break;
        }
        asked.push(line);
    }
    let first = asked.first().map(String::as_str).unwrap_or_default();
    // Asked for by another name, it is a web page elsewhere that had its name lead here.
    let port = listen.rsplit(':').next().unwrap_or_default();
    let known = [listen.to_owned(), format!("localhost:{port}"), format!("127.0.0.1:{port}")];
    let host = asked.iter().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("host").then(|| value.trim().to_owned())
    });
    let path = first.strip_prefix("GET ").and_then(|rest| rest.split(' ').next()).unwrap_or_default();
    let (status, kind, body) = if host.is_some_and(|host| known.contains(&host)) {
        match book.asked(path)? {
            Some((kind, body)) => ("200 OK", kind, body),
            None => ("404 Not Found", "text/plain", "there is one page: /\n".to_owned()),
        }
    } else {
        ("403 Forbidden", "text/plain", "ask for it by its own address\n".to_owned())
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(())
}

pub fn show(args: &[String]) -> Result<i32, Failure> {
    let (mut path, mut listen, mut save) = (STORE.to_owned(), LISTEN.to_owned(), None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let value = args.next().cloned().ok_or(format!("{arg} needs a value"))?;
        match arg.as_str() {
            "--store" => path = value,
            "--listen" => listen = value,
            "--save" => save = Some(value),
            other => return Err(format!("{other} is not known").into()),
        }
    }
    let mut book = Book::open(Store::read(Path::new(&path))?)?;
    if let Some(file) = save {
        book.save(Path::new(&file))?;
        println!("{file} is saved. It opens in any browser.");
        return Ok(0);
    }
    let listener = TcpListener::bind(&listen).map_err(|error| format!("{listen}: {error}"))?;
    println!("http://{listen}/ shows {path}. End it with Ctrl-C.");
    for stream in listener.incoming() {
        if let Err(error) = answer(&mut book, &listen, &mut stream?) {
            eprintln!("{error}");
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_cannot_end_the_element_it_is_in() {
        let (page, _) = page(&text(&json!({ "name": "</script><script>alert(1)</script>" })));
        assert!(!page.contains("alert(1)</script>"));
        assert!(page.contains(r"\u003c/script>\u003cscript>alert(1)"));
    }
}
