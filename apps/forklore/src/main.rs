//! Forklore: one program for every part.
//!
//!   forklore run -- COMMAND        in a machine: runs an app and hands its output to the agent
//!   forklore agent                 in a machine: the guest service
//!   forklore collector             on the host: the host service
//!   forklore logs | tree | check   on the host: read the store
//!   forklore page                  on the host: the same as a web page
//!   forklore rollback | undone     on the host: go back to a point, and say what is undone

mod agent;
mod attach;
mod collector;
mod kill;
mod page;
mod queue;
mod rollback;
mod run;
mod show;
mod source;
mod store;
mod wire;

pub mod proto {
    #![allow(clippy::all)]
    pub mod init {
        tonic::include_proto!("virtax.init");
    }
    pub mod cluster {
        tonic::include_proto!("virtax.cluster");
    }
    pub mod forklore {
        tonic::include_proto!("forklore");
    }
}

pub type Failure = Box<dyn std::error::Error + Send + Sync>;

const USAGE: &str = "\
forklore run [--] COMMAND [ARGS]   run an app and keep every line it prints
forklore logs MACHINE [--json]     a machine's whole history, from before it was copied too
forklore logs --all [--json]       every line of every machine, each once
forklore tree [--json]             which machine was copied from which
forklore check [--json]            checks every hash and every parent in the store
forklore page [--listen 127.0.0.1:8080]
                                   the tree and every machine's lines as a web page
forklore page --save FILE          the same as one file, to open anywhere
forklore rollback MACHINE POINT [--name NAME] [--vx PATH]
                                   stops the machine, starts one from the point in its place, and
                                   marks what was written after the point as undone
forklore undone MACHINE --after POINT [--not]
                                   marks a rollback that was made by hand, or takes the mark back

All of these work on the store: --store PATH, /var/lib/forklore/store.db unless given.
virtax runs `forklore agent` (guest service) and `forklore collector` (host service).";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or_default();
    let done = match args.first().map(String::as_str) {
        Some("run") => run::run(rest),
        Some("agent") => agent::serve(rest).map(|()| 0),
        Some("collector") => collector::serve(rest).map(|()| 0),
        Some("logs") => show::logs(rest),
        Some("tree") => show::tree(rest),
        Some("check") => show::check(rest),
        Some("page") => page::show(rest),
        Some("rollback") => rollback::rollback(rest),
        Some("undone") => rollback::undone(rest),
        _ => Err(USAGE.into()),
    };
    match done {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            let lines: Vec<_> = error.to_string().lines().map(show::plain).collect();
            eprintln!("{}", lines.join("\n"));
            std::process::exit(1);
        }
    }
}
