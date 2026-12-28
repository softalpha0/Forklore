//! Gate 3, on the host: a host service that pulls from a machine's guest service by machine id.
//!
//! GET /hello          who is calling (WhoIs), then pull from that id
//! GET /pull?id=ID     pull from that id
//! GET /seen           every hello so far

use std::sync::{Arc, Mutex};

use hyper_util::rt::TokioIo;
use prost::Message;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tonic::transport::{Channel, Endpoint, Uri};

use crate::Failure;
use crate::proto::cluster::hosted_client::HostedClient;
use crate::proto::cluster::{HostedCallRequest, HostedCallStart, HostedChunk, WhoIsRequest, hosted_call_request};
use crate::proto::gate::{PullAnswer, PullRequest};

const SERVICE: &str = "gate-guest";
const PULL: &str = "/forklore.gate.Held/Pull";

async fn pull(worker: &mut HostedClient<Channel>, machine: &str) -> Result<Value, String> {
    let said = |request| HostedCallRequest { request: Some(request) };
    let start = said(hosted_call_request::Request::Start(HostedCallStart {
        machine: machine.to_owned(),
        service: SERVICE.to_owned(),
        method: PULL.to_owned(),
    }));
    let asked = said(hosted_call_request::Request::Chunk(HostedChunk { bytes: PullRequest {}.encode_to_vec() }));
    let status = |status: tonic::Status| format!("{:?}: {}", status.code(), status.message());
    let mut answers = worker.call(tokio_stream::iter([start, asked])).await.map_err(status)?.into_inner();
    let mut bytes = Vec::new();
    while let Some(chunk) = answers.message().await.map_err(status)? {
        bytes.extend(chunk.bytes);
    }
    let answer = PullAnswer::decode(bytes.as_slice()).map_err(|error| error.to_string())?;
    serde_json::from_str(&answer.json).map_err(|error| format!("{error}: {:?}", answer.json))
}

async fn answer(
    mut stream: TcpStream,
    mut worker: HostedClient<Channel>,
    seen: Arc<Mutex<Vec<Value>>>,
) -> Result<(), Failure> {
    let caller = stream.peer_addr()?.ip().to_canonical().to_string();
    let mut asked = Vec::new();
    let mut piece = [0; 1024];
    while !asked.windows(4).any(|end| end == b"\r\n\r\n") {
        match stream.read(&mut piece).await? {
            0 => break,
            got => asked.extend(&piece[..got]),
        }
    }
    let asked = String::from_utf8_lossy(&asked).into_owned();
    let path = asked.split_whitespace().nth(1).unwrap_or("/").to_owned();

    let pulled = |id: &str, pulled: Result<Value, String>| match pulled {
        Ok(data) => json!({ "machine": id, "pulled": data }),
        Err(error) => json!({ "machine": id, "error": error }),
    };
    let body = if let Some(id) = path.strip_prefix("/pull?id=") {
        pulled(id, pull(&mut worker, id).await)
    } else if path == "/hello" {
        let who = match worker.who_is(WhoIsRequest { address: caller.clone() }).await {
            Ok(placed) => {
                let id = placed.into_inner().id;
                pulled(&id, pull(&mut worker, &id).await)
            }
            Err(status) => json!({ "error": format!("{:?}: {}", status.code(), status.message()) }),
        };
        println!("hello from {caller}: {who}");
        if let Ok(mut seen) = seen.lock() {
            seen.push(json!({ "caller": caller, "answer": who }));
        }
        who
    } else {
        json!(*seen.lock().map_err(|_| "poisoned")?)
    };
    let body = format!("{body}\n");
    let head = format!(
        "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
pub async fn serve(args: &[String]) -> Result<(), Failure> {
    let flag = |name: &str| args.iter().find_map(|arg| arg.strip_prefix(name)).map(str::to_owned);
    let listen = flag("--listen=").ok_or("no --listen=")?;
    let worker = flag("--worker=").ok_or("no --worker=")?;
    // The uri is never used: the connector always opens the worker's socket.
    let channel = Endpoint::from_static("http://worker").connect_with_connector_lazy(tower::service_fn(
        move |_: Uri| {
            let worker = worker.clone();
            async move { UnixStream::connect(worker).await.map(TokioIo::new) }
        },
    ));
    let worker = HostedClient::new(channel);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let listener = TcpListener::bind((listen.as_str(), 80)).await?;
    println!("listening on {listen}:80");
    loop {
        let (stream, _) = listener.accept().await?;
        let (worker, seen) = (worker.clone(), Arc::clone(&seen));
        tokio::spawn(async move {
            if let Err(error) = answer(stream, worker, seen).await {
                eprintln!("a call failed: {error}");
            }
        });
    }
}
