use super::*;
use crate::abi::echo::echo_send_result;
use std::sync::atomic::AtomicUsize;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{OnceCell, mpsc},
    time::timeout,
};
use tokio_tungstenite::{WebSocketStream, accept_async};

type Socket = WebSocketStream<TcpStream>;
// Leave scheduling headroom when QR/FFmpeg tests run in parallel. Production
// timeouts are tested independently of these outer test safety deadlines.
const DEADLINE: Duration = Duration::from_secs(15);

struct Handler {
    transport: OnceCell<Transport>,
    init_count: AtomicUsize,
    connected: mpsc::UnboundedSender<()>,
    disconnected: mpsc::UnboundedSender<()>,
}
#[async_trait]
impl BotHandler for Handler {
    async fn init(&self, transport: Transport) -> Result<()> {
        self.init_count.fetch_add(1, Ordering::SeqCst);
        self.transport.set(transport).unwrap();
        Ok(())
    }
    async fn handle_api(&self, message: Utf8Bytes) {
        let value: serde_json::Value = serde_json::from_str(&message).unwrap();
        echo_send_result(value["echo"].as_str().unwrap(), message);
    }
    async fn handle_event(&self, _: Utf8Bytes) {}
    async fn on_connect(&self) {
        self.connected.send(()).unwrap();
    }
    async fn on_disconnect(&self) {
        self.disconnected.send(()).unwrap();
    }
}
fn client(
    port: u16,
) -> (
    BotWebsocketClient<Handler>,
    mpsc::UnboundedReceiver<()>,
    mpsc::UnboundedReceiver<()>,
) {
    let (connected, rx) = mpsc::unbounded_channel();
    let (disconnected, dx) = mpsc::unbounded_channel();
    (
        BotWebsocketClient::new(
            ServerConfig {
                host: "127.0.0.1",
                port,
                access_token: None,
                reconnect_interval_secs: 1,
            },
            Handler {
                transport: OnceCell::new(),
                init_count: AtomicUsize::new(0),
                connected,
                disconnected,
            },
        ),
        rx,
        dx,
    )
}
async fn fast_start(client: &mut BotWebsocketClient<Handler>) {
    client.handler.init(client.transport.clone()).await.unwrap();
    client.initialized = true;
    let port = client.config.port;
    client.supervisor = Some(tokio::spawn(supervise(
        client.handler.clone(),
        client.transport.clone(),
        format!("ws://127.0.0.1:{port}/event"),
        format!("ws://127.0.0.1:{port}/api"),
        Duration::from_millis(10),
        Duration::from_secs(1),
    )));
}
async fn socket(listener: &TcpListener) -> Socket {
    let (stream, _) = timeout(DEADLINE, listener.accept()).await.unwrap().unwrap();
    timeout(DEADLINE, accept_async(stream))
        .await
        .unwrap()
        .unwrap()
}
async fn pair(listener: &TcpListener) -> (Socket, Socket) {
    (socket(listener).await, socket(listener).await)
}
async fn signal(rx: &mut mpsc::UnboundedReceiver<()>) {
    timeout(DEADLINE, rx.recv()).await.unwrap().unwrap();
}
fn send(client: &BotWebsocketClient<Handler>, text: &str) -> Result<EchoPending> {
    client.transport.send_api(Echo::new(), text.to_owned())
}

#[tokio::test]
async fn initial_server_down_initializes_once_and_recovers() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let (mut client, mut connected, _) = client(address.port());
    fast_start(&mut client).await;
    client.connect().await.unwrap();
    assert_eq!(client.handler.init_count.load(Ordering::SeqCst), 1);
    assert!(send(&client, "offline").is_err());
    // Let the first connection attempt actually encounter the closed port.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(send(&client, "still-offline").is_err());
    let listener = TcpListener::bind(address).await.unwrap();
    let (_event, mut api) = pair(&listener).await;
    signal(&mut connected).await;
    let pending = send(&client, "online").unwrap();
    assert_eq!(
        timeout(DEADLINE, api.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap(),
        "online"
    );
    drop(pending);
    // The offline request was not buffered ahead of the online request.
}

#[tokio::test]
async fn partial_pair_failure_drops_event_before_retry_and_never_goes_online() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (mut client, mut connected, _) = client(listener.local_addr().unwrap().port());
    fast_start(&mut client).await;
    let mut event = socket(&listener).await;
    let (api, _) = timeout(DEADLINE, listener.accept()).await.unwrap().unwrap();
    assert!(send(&client, "partial").is_err());
    drop(api); // fail the second handshake
    assert!(
        timeout(DEADLINE, event.next())
            .await
            .unwrap()
            .is_none_or(|r| r.is_err())
    );
    assert!(connected.try_recv().is_err());
    let (_event, _api) = pair(&listener).await;
    signal(&mut connected).await;
    assert_eq!(client.handler.init_count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn handshake_timeout_drops_partial_pair() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (mut client, mut connected, _) = client(listener.local_addr().unwrap().port());
    fast_start(&mut client).await;
    let mut event = socket(&listener).await;
    let (_stalled_api, _) = timeout(DEADLINE, listener.accept()).await.unwrap().unwrap();
    assert!(
        timeout(DEADLINE, event.next())
            .await
            .unwrap()
            .is_none_or(|r| r.is_err())
    );
    assert!(connected.try_recv().is_err());
    assert!(send(&client, "timed-out-pair-is-offline").is_err());
    // This server deliberately never responds to the API handshake. Do not
    // mistake a queued timed-out TCP attempt for a recovered websocket pair.
    // Recovery is exercised by the partial-failure and repeated-disconnect tests.
}

#[tokio::test]
async fn repeated_disconnect_fails_pending_no_replay_and_drop_stops_retries() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (mut client, mut connected, mut disconnected) =
        client(listener.local_addr().unwrap().port());
    fast_start(&mut client).await;
    let (mut event, mut api) = pair(&listener).await;
    signal(&mut connected).await;
    for round in 0..3 {
        let pending = send(&client, "old-generation").unwrap();
        // Enqueue more than one request. None may leak into a subsequent pair.
        let queued = send(&client, "also-old").unwrap();
        if round % 2 == 0 {
            event.close(None).await.unwrap();
        } else {
            api.close(None).await.unwrap();
        }
        signal(&mut disconnected).await;
        assert!(timeout(DEADLINE, pending.wait()).await.unwrap().is_err());
        assert!(timeout(DEADLINE, queued.wait()).await.unwrap().is_err());
        assert!(send(&client, "offline-not-queued").is_err());
        (event, api) = pair(&listener).await;
        signal(&mut connected).await;
        let echo = Echo::new();
        let pending = client
            .transport
            .send_api(echo, "new-generation".to_owned())
            .unwrap();
        let message = timeout(DEADLINE, api.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(message.into_text().unwrap(), "new-generation");
        // Immediate response, before pending.wait(), exercises registration-before-send.
        let response = serde_json::json!({"echo": echo});
        api.send(Message::Text(response.to_string().into()))
            .await
            .unwrap();
        timeout(DEADLINE, pending.wait()).await.unwrap().unwrap();
    }
    assert_eq!(client.handler.init_count.load(Ordering::SeqCst), 1);
    let pending = send(&client, "drop-pending").unwrap();
    let transport = client.transport.clone();
    drop(client);
    assert!(
        transport
            .send_api(Echo::new(), "after-drop".into())
            .is_err()
    );
    assert!(timeout(DEADLINE, pending.wait()).await.unwrap().is_err());
    drop(event);
    drop(api);
    assert!(
        timeout(Duration::from_millis(250), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn bounded_queue_cancellation_and_old_generation_cleanup() {
    let transport = Transport::default();
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = mpsc::channel(1);
    transport.0.lock().unwrap().session = Some(Session {
        generation,
        api: tx,
    });
    let echo = Echo::new();
    let pending = transport.send_api(echo, "first".into()).unwrap();
    assert!(transport.send_api(Echo::new(), "full".into()).is_err());
    drop(pending); // cancellation must free registration
    rx.recv().await.unwrap();
    let pending = transport.send_api(echo, "reused".into()).unwrap();
    transport.offline(Some(generation.wrapping_sub(1))); // stale callback
    echo_send_result(
        serde_json::to_value(echo).unwrap().as_str().unwrap(),
        "response".into(),
    );
    assert_eq!(pending.wait().await.unwrap(), "response");
    // Aborting a polled wait must free the registry as well.
    rx.recv().await.unwrap();
    let pending = transport.send_api(echo, "cancel".into()).unwrap();
    let wait = tokio::spawn(pending.wait());
    tokio::task::yield_now().await;
    wait.abort();
    let _ = wait.await;
    rx.recv().await.unwrap();
    assert!(transport.send_api(echo, "after-cancel".into()).is_ok());
}

#[tokio::test]
async fn drop_during_partial_handshake_stops_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (mut client, _, _) = client(listener.local_addr().unwrap().port());
    fast_start(&mut client).await;
    let mut event = socket(&listener).await;
    let (_stalled_api, _) = timeout(DEADLINE, listener.accept()).await.unwrap().unwrap();
    drop(client);
    assert!(
        timeout(DEADLINE, event.next())
            .await
            .unwrap()
            .is_none_or(|r| r.is_err())
    );
    assert!(
        timeout(Duration::from_millis(250), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn connected_manual_restart_fails_old_pending_and_accepts_fresh_traffic() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (mut client, mut connected, _) = client(listener.local_addr().unwrap().port());
    client.connect().await.unwrap();
    let (mut event, mut api) = pair(&listener).await;
    signal(&mut connected).await;
    let pending = send(&client, "before-manual-disconnect").unwrap();
    client.disconnect();
    assert!(timeout(DEADLINE, pending.wait()).await.unwrap().is_err());
    client.connect().await.unwrap();
    // connect() waits for the aborted old supervisor to drop both sockets.
    assert!(
        timeout(DEADLINE, event.next())
            .await
            .unwrap()
            .is_none_or(|r| r.is_err())
    );
    // The API socket may contain a request already dispatched before disconnect;
    // consume it, but require teardown rather than an old live connection.
    while let Some(Ok(message)) = timeout(DEADLINE, api.next()).await.unwrap() {
        if message.is_close() {
            break;
        }
    }
    let (_event, mut api) = pair(&listener).await;
    signal(&mut connected).await;
    let echo = Echo::new();
    let pending = client
        .transport
        .send_api(echo, "fresh-request".into())
        .unwrap();
    assert_eq!(
        timeout(DEADLINE, api.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap(),
        "fresh-request"
    );
    api.send(Message::Text(
        serde_json::json!({"echo": echo}).to_string().into(),
    ))
    .await
    .unwrap();
    timeout(DEADLINE, pending.wait()).await.unwrap().unwrap();
    assert_eq!(client.handler.init_count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancelled_connect_retains_the_old_supervisor_termination_barrier() {
    let (mut client, _, _) = client(0);
    let (release, wait) = tokio::sync::oneshot::channel::<()>();
    client.stopping = Some(tokio::spawn(async {
        let _ = wait.await;
    }));
    assert!(
        timeout(Duration::from_millis(20), client.connect())
            .await
            .is_err()
    );
    assert!(client.stopping.is_some());
    assert_eq!(client.handler.init_count.load(Ordering::SeqCst), 0);
    release.send(()).unwrap();
    client.connect().await.unwrap();
    assert_eq!(client.handler.init_count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn startup_and_explicit_restart_never_reinitialize_handler() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let (mut client, _, _) = client(port);
    timeout(Duration::from_millis(200), client.connect())
        .await
        .unwrap()
        .unwrap();
    client.connect().await.unwrap();
    assert_eq!(client.handler.init_count.load(Ordering::SeqCst), 1);
    assert!(send(&client, "offline").is_err());
    client.disconnect();
    timeout(Duration::from_millis(200), client.connect())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(client.handler.init_count.load(Ordering::SeqCst), 1);
}
