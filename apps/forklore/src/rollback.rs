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
/// What virtax calls the disk a machine starts from.
const BOOT: &str = "boot";

struct Asked {
    words: Vec<String>,
    store: String,
    vx: String,
    name: Option<String>,
    by: Option<String>,
    not: bool,
}

fn asked(args: &[String]) -> Result<Asked, Failure> {
    let mut asked = Asked {
        words: Vec::new(),
        store: STORE.to_owned(),
        vx: "vx".to_owned(),
        name: None,
        by: None,
        not: false,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--store" => asked.store = value()?,
            "--vx" => asked.vx = value()?,
            "--name" => asked.name = Some(value()?),
            "--by" => asked.by = Some(value()?),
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

/// A disk of a point, and where the machine has it.
#[derive(Debug, PartialEq, Eq)]
struct Disk<'a> {
    name: &'a str,
    disk: &'a str,
    mount_at: Option<&'a str>,
}

/// Every disk of the point, the boot disk first. A point does not say where its machine mounts a
/// disk, so that is taken from the machine.
fn disks<'a>(point: &'a Value, machine: &'a Value) -> Result<Vec<Disk<'a>>, Failure> {
    let devices = || machine["shape"]["devices"].as_array().into_iter().flatten();
    let mut disks = Vec::new();
    for one in point["disks"].as_array().into_iter().flatten() {
        let name = text(one, "name")?;
        let device = devices().find(|device| device["kind"] == "block" && device["name"] == name);
        let mount_at = device.and_then(|device| device["mount_at"].as_str());
        disks.push(Disk { name, disk: text(one, "disk")?, mount_at });
    }
    disks.sort_by_key(|disk| disk.name != BOOT);
    match disks.first() {
        Some(first) if first.name == BOOT => Ok(disks),
        _ => Err("vx says no boot disk of this point".into()),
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
    let from = disks(point, &running)?;
    vx.run(&["point", "wait", id])?;
    let mut boot = String::new();
    let mut blocks = Vec::new();
    for Disk { name, disk, mount_at } in from {
        let copy = vx.ask(&["disk", "copy", disk])?;
        let copy = text(&copy, "id")?;
        vx.run(&["disk", "wait", copy])?;
        if name == BOOT {
            copy.clone_into(&mut boot);
        } else {
            blocks.push(format!("{name}={copy}{}", mount_at.map(|at| format!(":{at}")).unwrap_or_default()));
        }
    }
    if phase == "running" {
        // Not by force: its app ends, and its agent hands over the last lines.
        vx.run(&["machine", "stop", &old.id, "--wait"])?;
    }
    let mut create = vec!["machine", "create", &boot, "--point", id, "--name", &name, "--wait"];
    for net in &nets {
        create.extend(["--net", net]);
    }
    for block in &blocks {
        create.extend(["--block", block]);
    }
    let made = vx.ask(&create).map_err(|error| {
        format!("{} is stopped, and none was started from {id} in its place: {error}", old.id)
    })?;
    let new = text(&made, "id")?;
    store.undo(&old.id, new, Some(id))?;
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
            let undone = store.undone(&whose, &members)?.count_of(old);
            println!("{undone} lines of {old} are undone. They are kept, and marked.");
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
    let ([machine], Some(new)) = (asked.words.as_slice(), &asked.by) else {
        return Err("forklore undone MACHINE --by NEW [--not]".into());
    };
    let store = Store::note(Path::new(&asked.store))?;
    let members = store.members()?;
    let (old, new) = (find(&members, machine)?, find(&members, new)?);
    if asked.not {
        if !store.redo(&old.id, &new.id)? {
            return Err(format!("nothing says that {} went on in the place of {}", new.id, old.id).into());
        }
        println!("What {} wrote is not undone any more.", old.id);
        return Ok(0);
    }
    // Only a machine that shares the old one's past can have gone on in its place.
    let of = new.parent.as_deref().filter(|_| !new.missed);
    if new.id == old.id || !of.is_some_and(|of| line_of(&members, &old.id).contains(&of)) {
        return Err(format!("{} is not known to come from a point of {}", new.id, old.id).into());
    }
    store.undo(&old.id, &new.id, None)?;
    println!(
        "{} goes on in the place of {}. What only the old one wrote is marked as undone.",
        new.id, old.id
    );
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
    fn every_disk_of_the_point_is_taken_with_its_name_and_place() {
        let machine = json!({ "shape": { "devices": [
            { "kind": "block", "name": "boot", "disk": "old_boot" },
            { "kind": "block", "name": "data", "disk": "old_data", "mount_at": "/data" },
            { "kind": "block", "name": "raw", "disk": "old_raw" },
            { "kind": "net", "name": "eth0", "network": "net_1" },
        ] } });
        let point = json!({ "disks": [
            { "name": "data", "disk": "b" }, { "name": "boot", "disk": "a" }, { "name": "raw", "disk": "c" },
        ] });
        let disk = |name, disk, mount_at| Disk { name, disk, mount_at };
        assert_eq!(
            disks(&point, &machine).unwrap(),
            [disk("boot", "a", None), disk("data", "b", Some("/data")), disk("raw", "c", None)]
        );
        assert!(disks(&json!({ "disks": [{ "name": "data", "disk": "b" }] }), &machine).is_err());
    }
}
