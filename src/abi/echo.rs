use ahash::RandomState;
use anyhow::Result;
use dashmap::DashMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::fmt;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time;
use tokio_tungstenite::tungstenite::Utf8Bytes;
use tracing::{trace, warn};

static COUNTER: AtomicU64 = AtomicU64::new(1);
static TIMEOUT: Duration = Duration::from_secs(600);

static RESPONSE_REGISTRY: LazyLock<DashMap<u64, Registration, RandomState>> =
    LazyLock::new(|| DashMap::with_hasher(RandomState::default()));

struct Registration {
    generation: u64,
    token: u64,
    sender: oneshot::Sender<Utf8Bytes>,
}
static REGISTRATION: AtomicU64 = AtomicU64::new(1);

/// Dropping the senders wakes outstanding waiters immediately. Called while the
/// transport lock prevents any further registration for this generation.
pub fn fail_generation(generation: u64) {
    RESPONSE_REGISTRY.retain(|_, entry| entry.generation != generation);
}

#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Echo(u64);

impl Default for Echo {
    fn default() -> Self {
        Self::new()
    }
}

impl Echo {
    pub fn new() -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        trace!(echo_id = ?id, "生成新的 Echo ID");
        // 依赖 COUNTER 递增保证唯一性，移除 DashSet 操作和 loop
        Self(id)
    }
}

impl Serialize for Echo {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0.to_string())
    }
}

impl<'de> Deserialize<'de> for Echo {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct EchoVisitor;

        impl<'v> de::Visitor<'v> for EchoVisitor {
            type Value = Echo;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a string representing a u64 echo id")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                v.parse::<u64>().map(Echo).map_err(|e| {
                    warn!(input_str = ?v, error = ?e, "无法解析 Echo ID 字符串");
                    de::Error::custom(format!("invalid echo format: {}", v))
                })
            }
        }

        deserializer.deserialize_str(EchoVisitor)
    }
}

pub fn echo_send_result(echo: &str, response: Utf8Bytes) {
    match echo.parse::<u64>() {
        Ok(echo_id) => {
            if let Some(entry) = RESPONSE_REGISTRY.remove(&echo_id) {
                let sender = entry.1.sender;
                if let Err(_response) = sender.send(response) {
                    warn!(echo_id = ?echo_id, "无法发送 Echo 响应，接收端可能已关闭或超时");
                } else {
                    trace!(echo_id = ?echo_id, "Echo 响应已成功发送");
                }
            } else {
                trace!(echo_id = ?echo_id, "未找到对应的 Echo 注册信息，可能已超时或已处理");
            }
        }
        Err(e) => {
            warn!(echo_str = ?echo, error = ?e, "无法解析 Echo ID 字符串");
        }
    }
}

pub struct EchoPending {
    pub echo: Echo,
    token: u64,
    receiver: oneshot::Receiver<Utf8Bytes>,
}

impl EchoPending {
    pub fn new(echo: Echo) -> Self {
        Self::in_generation(echo, 0).expect("duplicate outstanding echo")
    }

    pub fn in_generation(echo: Echo, generation: u64) -> Result<Self> {
        let (tx, rx) = oneshot::channel();
        let token = REGISTRATION.fetch_add(1, Ordering::Relaxed);
        match RESPONSE_REGISTRY.entry(echo.0) {
            dashmap::mapref::entry::Entry::Occupied(_) => {
                return Err(anyhow::anyhow!("duplicate outstanding echo"));
            }
            dashmap::mapref::entry::Entry::Vacant(entry) => {
                entry.insert(Registration {
                    generation,
                    token,
                    sender: tx,
                });
            }
        }
        Ok(Self {
            echo,
            token,
            receiver: rx,
        })
    }

    pub async fn wait(mut self) -> Result<Utf8Bytes> {
        match time::timeout(TIMEOUT, &mut self.receiver).await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(_)) => Err(anyhow::anyhow!(
                "NapCat response channel closed (disconnected)"
            )),
            Err(_) => Err(anyhow::anyhow!("等待 Echo 响应超时")),
        }
    }
}

impl Drop for EchoPending {
    fn drop(&mut self) {
        // Also runs on unsent requests and cancelled wait futures. Never remove
        // a newer registration that happens to reuse the same echo.
        RESPONSE_REGISTRY.remove_if(&self.echo.0, |_, entry| entry.token == self.token);
    }
}
