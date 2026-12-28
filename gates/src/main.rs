//! One static program with every part the gates need. Throwaway: not the Forklore agent.

mod guest;
mod host;
mod nonce;
mod sender;

pub mod proto {
    pub mod init {
        tonic::include_proto!("virtax.init");
    }
    pub mod cluster {
        tonic::include_proto!("virtax.cluster");
    }
    pub mod gate {
        tonic::include_proto!("forklore.gate");
    }
}

pub type Failure = Box<dyn std::error::Error>;

fn main() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("sender") => sender::send(&args[1..]),
        Some("receiver") => sender::receive(&args[1..]),
        Some("nonce") => nonce::write(),
        Some("guest-service") => guest::serve(&args[1..]),
        Some("host-service") => host::serve(&args[1..]),
        _ => Err("gate sender | receiver | nonce | guest-service | host-service".into()),
    }
}
