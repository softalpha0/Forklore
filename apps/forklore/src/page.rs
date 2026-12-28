//! `forklore page`: the tree and every machine's lines, in one page to read. It is served to this
//! computer only, or saved as one file that opens anywhere.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::Failure;
use crate::show::{STORE, plain};
use crate::store::Store;

const PAGE: &str = include_str!("page.html");
const LISTEN: &str = "127.0.0.1:8080";

/// Everything the page shows. Machines and records are named by their place in their lists.
fn data(store: &Store) -> Result<Value, Failure> {
    let (whose, members) = (store.whose()?, store.members()?);
    let undone = store.undone(&whose, &members)?;
    let (records, heads) = store.everything()?;
    let machine: HashMap<&str, usize> =
        members.iter().enumerate().map(|(at, member)| (member.id.as_str(), at)).collect();
    // Of one hash there is more than one record only without a generation id: a machine's own first.
    let mut places = HashMap::new();
    for (at, one) in records.iter().enumerate() {
        places.entry((one.hash, Some(one.delivered_by.as_str()))).or_insert(at);
        places.entry((one.hash, None)).or_insert(at);
    }
    let place = |hash, by| places.get(&(hash, Some(by))).or_else(|| places.get(&(hash, None))).copied();

    let mut lines = vec![0; members.len()];
    let shown: Vec<Value> = records
        .iter()
        .map(|one| {
            let author = one.record.written_in().and_then(|generation| whose.get(&generation));
            let author = author.and_then(|author| machine.get(author.as_str()).copied());
            if let (Some(author), None) = (author, one.repeat_of) {
                lines[author] += 1;
            }
            json!({
                "time": one.record.wall / 1_000_000,
                "body": plain(&String::from_utf8_lossy(&one.record.body)),
                "stream": plain(&one.record.stream),
                "author": author,
                "by": machine.get(one.delivered_by.as_str()),
                "uncertain": record::doubt::words(one.record.doubt),
                "undone": undone.lines.contains(&one.line()),
                "parent": place(one.record.parent, one.delivered_by.as_str()),
                "line": one.repeat_of.and_then(|first| place(first, one.delivered_by.as_str())),
            })
        })
        .collect();
    let machines: Vec<Value> = members
        .iter()
        .zip(&lines)
        .map(|(member, lines)| {
            json!({
                "id": plain(&member.id), "name": plain(&member.name), "lines": lines,
                "heard": member.heard.is_some(), "missed": member.missed,
                "parent": member.parent.as_deref().and_then(|parent| machine.get(parent)),
                "head": heads.get(&member.id).and_then(|head| place(*head, member.id.as_str())),
            })
        })
        .collect();
    let rollbacks: Vec<Value> = undone
        .rollbacks
        .iter()
        .map(|one| {
            let next = one.successor.as_deref().and_then(|next| machine.get(next));
            json!({ "machine": machine.get(one.machine.as_str()), "next": next })
        })
        .collect();
    let recorded = store.recorded()?.map(|(run, about)| json!({ "run": run, "about": about }));
    Ok(json!({
        "machines": machines, "records": shown, "rollbacks": rollbacks, "recorded": recorded,
        "wrong": store.check()?.wrong.len(),
    }))
}

/// JSON that can stand in a page: nothing in it can end the element it is in.
fn text(data: &Value) -> String {
    data.to_string().replace('<', "\\u003c")
}

fn page(data: &Value) -> String {
    PAGE.replacen("/*DATA*/", &text(data), 1)
}

fn answer(store: &Store, listen: &str, stream: &mut TcpStream) -> Result<(), Failure> {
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
    let (status, kind, body) = if !host.is_some_and(|host| known.contains(&host)) {
        ("403 Forbidden", "text/plain", "ask for it by its own address\n".to_owned())
    } else if first.starts_with("GET / ") {
        ("200 OK", "text/html; charset=utf-8", page(&data(store)?))
    } else if first.starts_with("GET /data ") {
        ("200 OK", "application/json", text(&data(store)?))
    } else {
        ("404 Not Found", "text/plain", "there is one page: /\n".to_owned())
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
    let store = Store::read(Path::new(&path))?;
    if let Some(file) = save {
        std::fs::write(&file, page(&data(&store)?))?;
        println!("{file} is saved. It opens in any browser.");
        return Ok(0);
    }
    let listener = TcpListener::bind(&listen).map_err(|error| format!("{listen}: {error}"))?;
    println!("http://{listen}/ shows {path}. End it with Ctrl-C.");
    for stream in listener.incoming() {
        if let Err(error) = answer(&store, &listen, &mut stream?) {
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
        let page = page(&json!({ "body": "</script><script>alert(1)</script>" }));
        assert!(!page.contains("alert(1)</script>"));
        assert!(page.contains(r"\u003c/script>\u003cscript>alert(1)"));
    }
}
