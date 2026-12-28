//! `forklore rollback` and `forklore undone`.
//!
//! In virtax a rollback and a copy are one thing: a machine started from a point. Which of the two was
//! meant is known only to the one who did it, so Forklore is told, and never guesses.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::Failure;
use crate::show::{STORE, find};
use crate::store::{Store, line_of};

/// How long the new machine has to report before the command ends without its numbers.
const REPORTS: Duration = Duration::from_secs(30);

struct Asked {
    words: Vec<String>,
    store: String,
    vx: String,
    name: Option<String>,
    after: Option<String>,
    not: bool,
}

fn asked(args: &[String]) -> Result<Asked, Failure> {
    let mut asked = Asked {
        words: Vec::new(),
        store: STORE.to_owned(),
        vx: "vx".to_owned(),
        name: None,
        after: None,
        not: false,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--store" => asked.store = value()?,
            "--vx" => asked.vx = value()?,
            "--name" => asked.name = Some(value()?),
            "--after" => asked.after = Some(value()?),
            "--not" => asked.not = true,
            flag if flag.starts_with('-') => return Err(format!("{flag} is not known").into()),
            word => asked.words.push(word.to_owned()),
        }
    }
    Ok(asked)
}

/// virtax's own command line does the work, with the caller's VIRTAX_API and VIRTAX_API_KEY.
struct Vx(String);

impl Vx {
    fn run(&self, words: &[&str]) -> Result<Vec<u8>, Failure> {
        let done = Command::new(&self.0)
            .args(words)
            .output()
            .map_err(|error| format!("{}: {error}. Say where virtax's vx is with --vx PATH", self.0))?;
        if !done.status.success() {
            let said = String::from_utf8_lossy(&done.stderr);
            return Err(format!("vx {}: {}", words.join(" "), said.trim()).into());
        }
        Ok(done.stdout)
    }

    fn ask(&self, words: &[&str]) -> Result<Value, Failure> {
        Ok(serde_json::from_slice(&self.run(&[words, &["--json"]].concat())?)?)
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, Failure> {
    value[key].as_str().ok_or_else(|| format!("vx says no {key}").into())
}

/// The nets a machine made in this one's place gets: the same ones, each with a new address.
fn nets(machine: &Value) -> Result<Vec<String>, Failure> {
    let devices = machine["shape"]["devices"].as_array().into_iter().flatten();
    devices
        .filter(|device| device["kind"] == "net")
        .map(|net| Ok(format!("{}={}", text(net, "name")?, text(net, "network")?)))
        .collect()
}

/// The disk to start from. Machines with more disks than the boot disk are not taken on.
fn boot_disk(point: &Value) -> Result<&str, Failure> {
    match point["disks"].as_array().map(Vec::as_slice) {
        Some([only]) => text(only, "disk"),
        _ => Err("this rolls back machines with one disk only: go back with vx, \
                  and mark it with `forklore undone`"
            .into()),
    }
}

pub fn rollback(args: &[String]) -> Result<i32, Failure> {
    let asked = asked(args)?;
    let [machine, point] = asked.words.as_slice() else {
        return Err("forklore rollback MACHINE POINT [--name NAME]".into());
    };
    let store = Store::note(Path::new(&asked.store))?;
    let members = store.members()?;
    let old = find(&members, machine)?;
    let vx = Vx(asked.vx);

    let point = vx.ask(&["point", "get", point])?;
    let (of, point) = (text(&point, "of")?, &point);
    let id = text(point, "id")?;
    if !line_of(&members, &old.id).contains(&of) {
        return Err(format!("{id} is a point of {of}, which {} does not come from", old.id).into());
    }
    let running = vx.ask(&["machine", "get", &old.id])?;
    let phase = text(&running, "phase")?;
    if !["running", "stopped"].contains(&phase) {
        return Err(format!("{} is {phase}: resume, wake or stop it first", old.id).into());
    }
    let nets = nets(&running)?;
    let name = asked.name.unwrap_or_else(|| match old.name.as_str() {
        "" => "back".to_owned(),
        name => format!("{name}-back"),
    });

    // All that can fail without harm comes first. Only then is the machine stopped.
    let from = boot_disk(point)?;
    vx.run(&["point", "wait", id])?;
    let disk = vx.ask(&["disk", "copy", from])?;
    let disk = text(&disk, "id")?;
    vx.run(&["disk", "wait", disk])?;
    if phase == "running" {
        // Not by force: its app ends, and its agent hands over the last lines.
        vx.run(&["machine", "stop", &old.id, "--wait"])?;
    }
    let mut create = vec!["machine", "create", disk, "--point", id, "--name", &name, "--wait"];
    for net in &nets {
        create.extend(["--net", net]);
    }
    let made = vx.ask(&create).map_err(|error| {
        format!("{} is stopped, and none was started from {id} in its place: {error}", old.id)
    })?;
    let new = text(&made, "id")?;
    store.undo(&old.id, id, Some(new))?;
    println!("{} is stopped and keeps its disks. {new} ({name}) goes on from {id}.", old.id);
    report(&store, &old.id, new)?;
    Ok(0)
}

/// Says how many lines are undone, once the new machine has reported.
fn report(store: &Store, old: &str, new: &str) -> Result<(), Failure> {
    let until = Instant::now() + REPORTS;
    loop {
        let members = store.members()?;
        if members.iter().any(|member| member.id == new && member.heard.is_some()) {
            let whose = store.whose()?;
            let undone = store.undone(&whose, &members)?.lines;
            println!("{} lines of {old} are undone. They are kept, and marked.", undone.len());
            return Ok(());
        }
        if Instant::now() > until {
            println!("{new} has not reported yet: `forklore tree` shows what is undone once it has.");
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn undone(args: &[String]) -> Result<i32, Failure> {
    let asked = asked(args)?;
    let ([machine], Some(point)) = (asked.words.as_slice(), &asked.after) else {
        return Err("forklore undone MACHINE --after POINT [--not]".into());
    };
    let store = Store::note(Path::new(&asked.store))?;
    let members = store.members()?;
    let machine = &find(&members, machine)?.id;
    if asked.not {
        if !store.redo(machine, point)? {
            return Err(format!("nothing says that {machine} was undone after {point}").into());
        }
        println!("What {machine} wrote after {point} is not undone any more.");
        return Ok(0);
    }
    let from = members.iter().find(|member| member.point.as_ref() == Some(point));
    let successor = match from {
        Some(new) => {
            let of = new.parent.as_deref().ok_or("it is not known yet which machine that point is of")?;
            if new.missed {
                return Err(format!(
                    "a copy between {of} and {} was not seen, so whose point {point} is is not known",
                    new.id
                )
                .into());
            }
            if new.id == *machine || !line_of(&members, machine).contains(&of) {
                return Err(format!("{point} is a point of {of}, which {machine} does not come from").into());
            }
            new.id.as_str()
        }
        None => {
            return Err(format!(
                "no machine started from {point} has reported yet, and only that shows what came after it"
            )
            .into());
        }
    };
    store.undo(machine, point, Some(successor))?;
    println!("What {machine} wrote after {point} is marked as undone. {successor} goes on from there.");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_new_machine_gets_the_old_ones_nets_and_no_address() {
        let machine = json!({ "shape": { "devices": [
            { "kind": "block", "name": "boot", "disk": "dsk_1" },
            { "kind": "net", "name": "eth0", "network": "net_1", "address": "10.0.0.2" },
            { "kind": "net", "name": "eth1", "network": "net_2" },
        ] } });
        assert_eq!(nets(&machine).unwrap(), ["eth0=net_1", "eth1=net_2"]);
    }

    #[test]
    fn only_a_machine_with_one_disk_is_taken_on() {
        let one = json!({ "disks": [{ "name": "boot", "disk": "dsk_1" }] });
        assert_eq!(boot_disk(&one).unwrap(), "dsk_1");
        let two = json!({ "disks": [{ "name": "boot", "disk": "a" }, { "name": "data", "disk": "b" }] });
        assert!(boot_disk(&two).is_err());
    }
}
