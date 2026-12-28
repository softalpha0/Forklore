//! The host service. A machine's agent says "I am here"; the collector asks virtax which machine
//! called, and pulls from that machine by its id. So whoever answers is that machine, whatever its
//! memory, its address or an old connection says.
//!
//! Records are stored and synced to disk first. Only the next pull tells the agent that it may let
//! them go. If anything is killed in between, they are pulled again and known by their hash.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use hyper_util::rt::TokioIo;
use prost::Message;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tonic::transport::{Channel, Endpoint, Uri};

use crate::Failure;
use crate::proto::cluster::hosted_client::HostedClient;
use crate::proto::cluster::{
    HostedCallRequest, HostedCallStart, HostedChunk, Placed, WhoIsRequest, hosted_call_request,
};
use crate::proto::forklore::{PullAnswer, PullRequest};
use crate::store::{Machine, Store};

const SERVICE: &str = "forklore";
const PULL: &str = "/forklore.Agent/Pull";
const PATIENCE: Duration = Duration::from_secs(20);
/// The largest answer to one pull that is read. An agent sends about 1 MiB at most, so a larger one
/// is not from an agent as it should be.
const ANSWER: usize = 4 << 20;

type Worker = HostedClient<Channel>;

#[derive(Clone)]
struct Collector {
    worker: Worker,
    store: Arc<Mutex<Store>>,
    /// The machines being pulled from now, and whether each said hello again meanwhile.
    pulling: Arc<Mutex<HashMap<String, bool>>>,
}

async fn pull(worker: &mut Worker, machine: &str, stored: Option<Vec<u8>>) -> Result<PullAnswer, Failure> {
    let said = |request| HostedCallRequest { request: Some(request) };
    let start = said(hosted_call_request::Request::Start(HostedCallStart {
        machine: machine.to_owned(),
        service: SERVICE.to_owned(),
        method: PULL.to_owned(),
    }));
    let asked = said(hosted_call_request::Request::Chunk(HostedChunk {
        bytes: PullRequest { stored }.encode_to_vec(),
    }));
    let mut answers = worker.call(tokio_stream::iter([start, asked])).await?.into_inner();
    let mut bytes = Vec::new();
    while let Some(chunk) = answers.message().await? {
        gather(&mut bytes, &chunk.bytes)?;
    }
    Ok(PullAnswer::decode(bytes.as_slice())?)
}

fn gather(bytes: &mut Vec<u8>, chunk: &[u8]) -> Result<(), Failure> {
    if bytes.len() + chunk.len() > ANSWER {
        return Err(format!("the answer is larger than {ANSWER} bytes, so none of it is stored").into());
    }
    bytes.extend_from_slice(chunk);
    Ok(())
}

impl Collector {
    async fn drain(&mut self, machine: &Placed) -> Result<(), Failure> {
        let mut stored = None;
        loop {
            let confirmed = stored.is_some();
            let answer = tokio::time::timeout(PATIENCE, pull(&mut self.worker, &machine.id, stored))
                .await
                .map_err(|_| "no answer in time")??;
            if confirmed {
                crate::kill::at("collector-confirmed");
            }
            if !answer.records.is_empty() {
                crate::kill::at("collector-received");
            }
            let from =
                Machine { id: machine.id.clone(), name: machine.name.clone(), point: machine.from.clone() };
            let store = Arc::clone(&self.store);
            stored = tokio::task::spawn_blocking(move || {
                store.lock().unwrap_or_else(PoisonError::into_inner).take(&from, answer)
            })
            .await??
            .map(Vec::from);
            if stored.is_none() {
                return Ok(());
            }
            crate::kill::at("collector-stored");
        }
    }

    /// One pull at a time from each machine. A hello during one has it pulled from once more.
    async fn heard(mut self, machine: Placed) {
        {
            let mut pulling = self.pulling.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(again) = pulling.get_mut(&machine.id) {
                *again = true;
                return;
            }
            pulling.insert(machine.id.clone(), false);
        }
        loop {
            if let Err(error) = self.drain(&machine).await {
                eprintln!(
                    "pulling from {} failed, and is tried again at its next hello: {}",
                    machine.id,
                    crate::show::plain(&error.to_string())
                );
            }
            let mut pulling = self.pulling.lock().unwrap_or_else(PoisonError::into_inner);
            if pulling.insert(machine.id.clone(), false) != Some(true) {
                pulling.remove(&machine.id);
                return;
            }
        }
    }

    async fn answer(mut self, mut stream: TcpStream) -> Result<(), Failure> {
        let caller = stream.peer_addr()?.ip().to_canonical().to_string();
        let mut asked = [0; 1024];
        let mut length = 0;
        while !asked[..length].windows(4).any(|end| end == b"\r\n\r\n") {
            match stream.read(&mut asked[length..]).await? {
                0 => return Err("the request was cut short or too long".into()),
                got => length += got,
            }
        }
        // Machines reach this address, so this says nothing about what the store holds.
        let status = if !asked.starts_with(b"GET /hello ") {
            "404 Not Found"
        } else {
            match self.worker.who_is(WhoIsRequest { address: caller.clone() }).await {
                Ok(placed) => {
                    tokio::spawn(self.heard(placed.into_inner()));
                    "200 OK"
                }
                Err(status) => {
                    eprintln!("virtax does not know who has {caller}: {status}");
                    "503 Service Unavailable"
                }
            }
        };
        stream.write_all(format!("HTTP/1.0 {status}\r\nContent-Length: 0\r\n\r\n").as_bytes()).await?;
        Ok(())
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
pub async fn serve(args: &[String]) -> Result<(), Failure> {
    let flag = |name: &str| args.iter().find_map(|arg| arg.strip_prefix(name)).map(str::to_owned);
    let missing = |name: &str| format!("virtax runs this, as a host service: there is no {name}");
    let listen = flag("--listen=").ok_or_else(|| missing("--listen="))?;
    let worker = flag("--worker=").ok_or_else(|| missing("--worker="))?;
    let path = flag("--store=").unwrap_or_else(|| crate::show::STORE.to_owned());
    let mut said = String::new();
    let store = loop {
        match Store::open(path.as_ref()) {
            Ok(store) => break store,
            Err(error) => {
                let error = error.to_string();
                if error != said {
                    eprintln!("waiting for a place to store at {path}: {error}");
                    said = error;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    };
    // The uri is never used: the connector always opens the worker's socket.
    let channel = Endpoint::from_static("http://worker").connect_with_connector_lazy(tower::service_fn(
        move |_: Uri| {
            let worker = worker.clone();
            async move { UnixStream::connect(worker).await.map(TokioIo::new) }
        },
    ));
    let collector = Collector {
        worker: HostedClient::new(channel),
        store: Arc::new(Mutex::new(store)),
        pulling: Arc::default(),
    };
    let listener = TcpListener::bind((listen.as_str(), 80)).await?;
    println!("storing in {path}, listening on {listen}:80");
    loop {
        let (stream, _) = listener.accept().await?;
        let collector = collector.clone();
        tokio::spawn(async move {
            match tokio::time::timeout(PATIENCE, collector.answer(stream)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("a call failed: {error}"),
                Err(_) => eprintln!("a call took too long"),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_up_to_the_limit_and_no_further() {
        let mut bytes = Vec::new();
        let chunk = vec![0; ANSWER / 4];
        for _ in 0..4 {
            gather(&mut bytes, &chunk).unwrap();
        }
        assert!(gather(&mut bytes, &[0]).is_err());
        assert_eq!(bytes.len(), ANSWER);
    }
}
