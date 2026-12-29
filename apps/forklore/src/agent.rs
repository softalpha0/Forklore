//! The guest service: one in every machine. It takes the lines, and gives them when it is pulled.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use generation::{Generation, Virtax};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;
use tokio::sync::Notify;
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{Request, Response, Status};

use crate::Failure;
use crate::proto::forklore::agent_server::{Agent, AgentServer};
use crate::proto::forklore::{PullAnswer, PullRequest};
use crate::proto::init::guest_server::{Guest, GuestServer};
use crate::proto::init::{ConfigureAnswer, ConfigureRequest, HookAnswer, HookRequest};
use crate::queue::Queue;
use crate::source::{Order, Taker, locked};

const QUEUE: &str = "/var/lib/forklore-agent/queue.db";
const BEFORE_CAPTURE: i32 = 0;
const AGAIN: Duration = Duration::from_secs(1);
/// init kills a guest service 5 s after it asked it to end.
const LAST: Duration = Duration::from_secs(2);

struct Shared {
    queue: Arc<Mutex<Queue>>,
    id: Arc<dyn Generation>,
    orders: Sender<Order>,
    collector: Mutex<Option<String>>,
    news: Notify,
    /// This generation has not said hello yet.
    unheard: AtomicBool,
}

#[derive(Clone)]
struct Service(Arc<Shared>);

fn failed(error: impl std::fmt::Display) -> Status {
    Status::internal(error.to_string())
}

#[tonic::async_trait]
impl Guest for Service {
    async fn configure(&self, asked: Request<ConfigureRequest>) -> Result<Response<ConfigureAnswer>, Status> {
        let ConfigureRequest { config, machine, .. } = asked.into_inner();
        let shared = &self.0;
        let config: serde_json::Value = serde_json::from_str(&config)
            .map_err(|error| Status::invalid_argument(format!("the config is not JSON: {error}")))?;
        let collector = config["collector"].as_str().ok_or_else(|| {
            Status::invalid_argument(
                r#"the config names no collector: {"collector": "ADDRESS", "files": []}"#,
            )
        })?;
        if let Some(life) = shared.id.life() {
            locked(&shared.queue).named(life, &machine).map_err(failed)?;
        }
        let files = config["files"].as_array().into_iter().flatten();
        let files = files.filter_map(|path| path.as_str().map(str::to_owned)).collect();
        shared.orders.send(Order::Follow(files)).map_err(failed)?;
        *shared.collector.lock().unwrap_or_else(PoisonError::into_inner) = Some(collector.to_owned());
        println!("this is {machine}, and the collector is at {collector}");
        shared.unheard.store(true, Ordering::Release);
        shared.news.notify_one();
        Ok(Response::new(ConfigureAnswer { configured: true }))
    }

    /// Hooks only make things quicker, and leave fewer lines in doubt. Nothing depends on them.
    async fn hook(&self, asked: Request<HookRequest>) -> Result<Response<HookAnswer>, Status> {
        if asked.into_inner().moment == BEFORE_CAPTURE {
            let (done, wait) = channel();
            self.0.orders.send(Order::Pass(done)).map_err(failed)?;
            tokio::task::spawn_blocking(move || wait.recv_timeout(Duration::from_secs(4)))
                .await
                .map_err(failed)?
                .map_err(failed)?;
        }
        self.0.news.notify_one();
        Ok(Response::new(HookAnswer { done: true }))
    }
}

#[tonic::async_trait]
impl Agent for Service {
    async fn pull(&self, asked: Request<PullRequest>) -> Result<Response<PullAnswer>, Status> {
        let shared = &self.0;
        let before = shared.id.life();
        let answer = {
            let queue = locked(&shared.queue);
            if let Some(stored) = &asked.into_inner().stored {
                crate::kill::at("agent-asked");
                queue.stored(stored).map_err(failed)?;
                crate::kill::at("agent-deleted");
            }
            if let Some(life) = before {
                queue.live(life).map_err(failed)?;
            }
            PullAnswer {
                generation: before.map(|life| life.id.to_vec()),
                lives: queue.lives().map_err(failed)?,
                head: queue.head().map_err(failed)?.to_vec(),
                records: queue.oldest().map_err(failed)?,
            }
        };
        if shared.id.life() != before {
            return Err(Status::unavailable("the machine was copied meanwhile: ask again"));
        }
        if !answer.records.is_empty() {
            crate::kill::at("agent-answers");
        }
        Ok(Response::new(answer))
    }
}

/// "I am here", with no name in it: the collector asks virtax who called.
async fn hello(collector: &str) -> std::io::Result<()> {
    let mut stream = tokio::net::TcpStream::connect((collector, 80)).await?;
    stream.write_all(b"GET /hello HTTP/1.0\r\n\r\n").await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    if answer.contains(" 200 ") { Ok(()) } else { Err(std::io::Error::other(answer)) }
}

/// The machine is being stopped, and the app has ended: takes what is left, and gives the collector a
/// moment to fetch it. What it does not fetch stays on the machine's disk.
async fn hand_over(shared: &Shared) {
    let (done, wait) = channel();
    if shared.orders.send(Order::Pass(done)).is_ok() {
        let _ = tokio::task::spawn_blocking(move || wait.recv_timeout(LAST)).await;
    }
    let until = tokio::time::Instant::now() + LAST;
    shared.news.notify_one();
    while !locked(&shared.queue).is_empty().unwrap_or(true) && tokio::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn call(shared: Arc<Shared>) {
    let mut said = String::new();
    loop {
        let waiting =
            shared.unheard.load(Ordering::Acquire) || !locked(&shared.queue).is_empty().unwrap_or(false);
        if !waiting {
            shared.news.notified().await;
            continue;
        }
        let collector = shared.collector.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(collector) = collector {
            shared.unheard.store(false, Ordering::Release);
            let problem = match tokio::time::timeout(Duration::from_secs(3), hello(&collector)).await {
                Ok(Ok(())) => String::new(),
                Ok(Err(error)) => error.to_string(),
                Err(_) => "no answer".to_owned(),
            };
            if !problem.is_empty() {
                shared.unheard.store(true, Ordering::Release);
                if problem != said {
                    eprintln!("the collector at {collector} cannot be told: {problem}");
                }
            }
            said = problem;
        }
        let _ = tokio::time::timeout(AGAIN, shared.news.notified()).await;
        // Lines come one by one: gather a few before the next hello.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn listen(orders: Sender<Order>) -> Result<(), Failure> {
    let path = crate::attach::SOCKET;
    let _ = std::fs::remove_file(path);
    let listener = std::os::unix::net::UnixListener::bind(path)?;
    // Like /dev/log: whatever runs in the machine may log.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
    std::thread::spawn(move || {
        for runner in listener.incoming().flatten() {
            let _ = runner.set_read_timeout(Some(AGAIN));
            let attached = crate::attach::receive(runner).and_then(|attached| {
                attached.runner.set_nonblocking(true)?;
                Ok(attached)
            });
            match attached {
                Ok(attached) => {
                    if orders.send(Order::Attach(attached)).is_err() {
                        return;
                    }
                }
                Err(error) => eprintln!("a pipe could not be attached: {error}"),
            }
        }
    });
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 1)]
pub async fn serve(args: &[String]) -> Result<(), Failure> {
    let socket = args.last().ok_or("virtax runs this: init names the socket as the last argument")?;
    let (id, readable) = Virtax::open();
    if let Err(why) = readable {
        eprintln!("the generation id cannot be read, so every line will be marked uncertain: {why}");
    }
    let id: Arc<dyn Generation> = Arc::new(id);
    let queue = Arc::new(Mutex::new(Queue::open(Path::new(QUEUE))?));
    let (orders, ordered) = channel();
    let shared = Arc::new(Shared {
        queue: Arc::clone(&queue),
        id: Arc::clone(&id),
        orders: orders.clone(),
        collector: Mutex::default(),
        news: Notify::new(),
        unheard: AtomicBool::new(true),
    });
    let told = Arc::clone(&shared);
    let taker = Taker::new(queue, id, Box::new(move || told.news.notify_one()))?;
    std::thread::spawn(move || taker.work(&ordered));
    listen(orders)?;
    tokio::spawn(call(Arc::clone(&shared)));

    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    println!("listening on {socket}");
    let ending = Arc::clone(&shared);
    let mut asked = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let service = Service(shared);
    tonic::transport::Server::builder()
        .add_service(GuestServer::new(service.clone()))
        .add_service(AgentServer::new(service))
        .serve_with_incoming_shutdown(UnixListenerStream::new(listener), async move {
            asked.recv().await;
            hand_over(&ending).await;
            std::process::exit(0);
        })
        .await?;
    Ok(())
}
