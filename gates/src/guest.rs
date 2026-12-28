//! Gate 3, inside each machine: a guest service that holds data and gives it when it is pulled.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{Request, Response, Status};

use crate::Failure;
use crate::proto::gate::held_server::{Held, HeldServer};
use crate::proto::gate::{PullAnswer, PullRequest};
use crate::proto::init::guest_server::{Guest, GuestServer};
use crate::proto::init::{ConfigureAnswer, ConfigureRequest, HookAnswer, HookRequest};

#[derive(Default)]
struct State {
    configured: Vec<String>,
    hooks: Vec<i32>,
    /// Written once, by the first machine: every copy inherits it in memory.
    held: Vec<String>,
}

#[derive(Clone, Default)]
struct Service(Arc<Mutex<State>>);

#[tonic::async_trait]
impl Guest for Service {
    async fn configure(&self, asked: Request<ConfigureRequest>) -> Result<Response<ConfigureAnswer>, Status> {
        let asked = asked.into_inner();
        println!("configured for {} (why {}) with {}", asked.machine, asked.why, asked.config);
        {
            let mut state = self.0.lock().map_err(|_| Status::internal("poisoned"))?;
            if state.held.is_empty() {
                state.held = (1..=5).map(|n| format!("line {n} written by {}", asked.machine)).collect();
            }
            state.configured.push(asked.machine);
        }
        let host = serde_json::from_str::<serde_json::Value>(&asked.config)
            .ok()
            .and_then(|config| config["host"].as_str().map(str::to_owned));
        if let Some(host) = host {
            tokio::spawn(async move {
                for _ in 0..60 {
                    match hello(&host).await {
                        Ok(answer) => return println!("said hello: {answer}"),
                        Err(error) => eprintln!("hello failed: {error}"),
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            });
        }
        Ok(Response::new(ConfigureAnswer { configured: true }))
    }

    async fn hook(&self, asked: Request<HookRequest>) -> Result<Response<HookAnswer>, Status> {
        let moment = asked.into_inner().moment;
        self.0.lock().map_err(|_| Status::internal("poisoned"))?.hooks.push(moment);
        Ok(Response::new(HookAnswer { done: true }))
    }
}

/// "I am here", with no name in it: the host service works out who called.
async fn hello(host: &str) -> std::io::Result<String> {
    let mut stream = tokio::net::TcpStream::connect(host).await?;
    stream.write_all(b"GET /hello HTTP/1.0\r\n\r\n").await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    match answer.split_once("\r\n\r\n") {
        Some((head, body)) if head.contains(" 200 ") => Ok(body.trim().to_owned()),
        _ => Err(std::io::Error::other(answer)),
    }
}

#[tonic::async_trait]
impl Held for Service {
    async fn pull(&self, _: Request<PullRequest>) -> Result<Response<PullAnswer>, Status> {
        // The test puts a different token in each machine, through the control API. It says which
        // machine answered without trusting anything this service was told.
        let token = std::fs::read_to_string("/token").map(|token| token.trim().to_owned()).ok();
        let state = self.0.lock().map_err(|_| Status::internal("poisoned"))?;
        let json = json!({
            "token": token,
            "configured": state.configured,
            "hooks_told": state.hooks,
            "held": state.held,
            // Beside the gate: can a guest service read the id that told gate 2's copies apart?
            "generation_id": match crate::nonce::Carry::open() {
                Ok(carry) => format!("{:016x}", carry.generation()),
                Err(error) => format!("unread: {error}"),
            },
        });
        Ok(Response::new(PullAnswer { json: json.to_string() }))
    }
}

#[tokio::main(flavor = "current_thread")]
pub async fn serve(args: &[String]) -> Result<(), Failure> {
    let socket = args.last().ok_or("init names the socket as the last argument")?;
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    println!("listening on {socket}");
    let service = Service::default();
    tonic::transport::Server::builder()
        .add_service(GuestServer::new(service.clone()))
        .add_service(HeldServer::new(service))
        .serve_with_incoming(UnixListenerStream::new(listener))
        .await?;
    Ok(())
}
