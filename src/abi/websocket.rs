use crate::{
    abi::echo::{Echo, EchoPending, fail_generation},
    config::ServerConfig,
};
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, Utf8Bytes},
};
use tracing::{info, warn};

static GENERATION: AtomicU64 = AtomicU64::new(1);
// Enough for a class/user notification burst, while still bounding online buffering.
const QUEUE_CAPACITY: usize = 256;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// Only the current, fully connected pair can accept requests. The lock makes
/// registration + enqueue atomic with respect to disconnect and waiter failure.
#[derive(Clone, Debug, Default)]
pub struct Transport(Arc<Mutex<TransportState>>);
#[derive(Debug, Default)]
struct TransportState {
    stopped: bool,
    session: Option<Session>,
}
#[derive(Debug)]
struct Session {
    generation: u64,
    api: mpsc::Sender<String>,
}
impl Transport {
    pub fn send_api(&self, echo: Echo, message: String) -> Result<EchoPending> {
        let state = self.0.lock().unwrap();
        let session = state
            .session
            .as_ref()
            .ok_or_else(|| anyhow!("NapCat is disconnected"))?;
        let pending = EchoPending::in_generation(echo, session.generation)?;
        session
            .api
            .try_send(message)
            .map_err(|e| anyhow!("NapCat API unavailable: {e}"))?;
        Ok(pending)
    }

    fn offline(&self, generation: Option<u64>) {
        let mut state = self.0.lock().unwrap();
        if generation.is_none() {
            state.stopped = true;
        }
        if state
            .session
            .as_ref()
            .is_some_and(|s| generation.is_none_or(|g| s.generation == g))
        {
            let session = state.session.take().unwrap();
            fail_generation(session.generation);
        }
    }
}

#[async_trait]
pub trait BotHandler: Send + Sync + 'static {
    async fn init(&self, transport: Transport) -> Result<()>;
    async fn handle_api(&self, message: Utf8Bytes);
    async fn handle_event(&self, event: Utf8Bytes);
    async fn on_connect(&self);
    async fn on_disconnect(&self);
}

pub struct BotWebsocketClient<T: BotHandler> {
    config: ServerConfig,
    pub handler: Arc<T>,
    transport: Transport,
    initialized: bool,
    supervisor: Option<tokio::task::JoinHandle<()>>,
    stopping: Option<tokio::task::JoinHandle<()>>,
}

impl<T: BotHandler> BotWebsocketClient<T> {
    pub fn new(config: ServerConfig, handler: T) -> Self {
        Self {
            config,
            handler: Arc::new(handler),
            transport: Transport::default(),
            initialized: false,
            supervisor: None,
            stopping: None,
        }
    }

    /// Initialize once, then start reconnecting in the background. Startup does
    /// not depend on NapCat availability (router/global/background setup is one-shot).
    pub async fn connect(&mut self) -> Result<()> {
        if self.supervisor.is_some() {
            return Ok(());
        }
        // Keep the barrier in self if this connect future is cancelled while
        // awaiting task termination. A later connect must still await it.
        if let Some(task) = self.stopping.as_mut() {
            let _ = task.await;
        }
        self.stopping = None;
        if !self.initialized {
            self.handler.init(self.transport.clone()).await?;
            self.initialized = true;
        }
        self.transport.0.lock().unwrap().stopped = false;
        let event_url = format!("ws://{}:{}/event", self.config.host, self.config.port);
        let api_url = format!("ws://{}:{}/api", self.config.host, self.config.port);
        let base = Duration::from_secs(self.config.reconnect_interval_secs.max(1)).min(MAX_BACKOFF);
        let handler = self.handler.clone();
        let transport = self.transport.clone();
        self.supervisor = Some(tokio::spawn(supervise(
            handler,
            transport,
            event_url,
            api_url,
            base,
            CONNECT_TIMEOUT,
        )));
        Ok(())
    }

    pub fn disconnect(&mut self) {
        // Synchronous invalidation also works outside a Tokio runtime during Drop.
        self.transport.offline(None);
        if let Some(task) = self.supervisor.take() {
            task.abort();
            self.stopping = Some(task);
        }
    }
}
impl<T: BotHandler> Drop for BotWebsocketClient<T> {
    fn drop(&mut self) {
        self.disconnect();
    }
}

struct GenerationGuard {
    transport: Transport,
    generation: u64,
}
impl Drop for GenerationGuard {
    fn drop(&mut self) {
        self.transport.offline(Some(self.generation));
    }
}

async fn supervise<T: BotHandler>(
    handler: Arc<T>,
    transport: Transport,
    event_url: String,
    api_url: String,
    base: Duration,
    connect_timeout: Duration,
) {
    let mut backoff = base;
    loop {
        // Both sockets belong to this future: partial connection failure, timeout,
        // and supervisor abort all drop every socket before another attempt.
        let pair = tokio::time::timeout(connect_timeout, async {
            let (event, _) = connect_async(&event_url).await?;
            let (api, _) = connect_async(&api_url).await?;
            Ok::<_, tokio_tungstenite::tungstenite::Error>((event, api))
        })
        .await;
        match pair {
            Ok(Ok((mut event, mut api))) => {
                let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
                let (tx, mut rx) = mpsc::channel(QUEUE_CAPACITY);
                let guard = GenerationGuard {
                    transport: transport.clone(),
                    generation,
                };
                {
                    let mut state = transport.0.lock().unwrap();
                    if state.stopped {
                        return;
                    }
                    state.session = Some(Session {
                        generation,
                        api: tx,
                    });
                }
                let connected_at = tokio::time::Instant::now();
                info!(generation, "NapCat websocket pair connected");
                handler.on_connect().await;
                loop {
                    tokio::select! {
                        message = event.next() => match message {
                            Some(Ok(Message::Text(text))) => handler.handle_event(text).await,
                            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                            _ => {},
                        },
                        message = api.next() => match message {
                            Some(Ok(Message::Text(text))) => handler.handle_api(text).await,
                            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                            _ => {},
                        },
                        message = rx.recv() => match message {
                            Some(text) => if !matches!(tokio::time::timeout(connect_timeout, api.send(Message::Text(text.into()))).await, Ok(Ok(()))) { break; },
                            None => break,
                        }
                    }
                }
                warn!(
                    generation,
                    "NapCat WebSocket 已断开，关闭旧连接并在进程内重连"
                );
                drop(guard); // fail this generation's waiters before callbacks/retry
                drop(rx); // never replay queued requests
                drop(event);
                drop(api);
                handler.on_disconnect().await;
                // Flapping connections must not defeat exponential backoff.
                if connected_at.elapsed() >= MAX_BACKOFF {
                    backoff = base;
                }
            }
            Ok(Err(error)) => warn!(?error, ?backoff, "NapCat 连接失败，将在进程内重试"),
            Err(error) => warn!(?error, ?backoff, "NapCat 连接超时，将在进程内重试"),
        }
        tokio::time::sleep(backoff).await;
        backoff = backoff.saturating_mul(2).min(MAX_BACKOFF);
    }
}

#[cfg(test)]
#[path = "websocket/tests.rs"]
mod tests;
