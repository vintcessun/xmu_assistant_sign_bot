use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::fmt;
use tokio::sync::{OnceCell, mpsc};
use tokio_tungstenite::tungstenite::Utf8Bytes;
use tracing::{debug, error, info, trace};

use crate::abi::{
    echo::{Echo, echo_send_result},
    message::{Event, Params, api},
    network::BotClient,
    websocket::{BotHandler, Transport},
};

#[derive(Debug)]
pub struct NapcatAdapter {
    transport: OnceCell<Transport>,
    handler: mpsc::UnboundedSender<Event>,
}

impl NapcatAdapter {
    pub fn new() -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (tx, rx) = mpsc::unbounded_channel::<Event>();
        (
            NapcatAdapter {
                transport: OnceCell::new(),
                handler: tx,
            },
            rx,
        )
    }
}

#[async_trait]
impl BotClient for NapcatAdapter {
    async fn call_api<'a, T: Params + Serialize + fmt::Debug>(
        &'a self,
        params: &'a T,
        echo: Echo,
    ) -> Result<api::ApiResponsePending<T::Response>> {
        let action = T::ACTION;

        let api_send = api::ApiSend {
            action,
            params,
            echo,
        };
        let msg = serde_json::to_string(&api_send)?;
        debug!(action = %action, "正在调用 API");
        trace!(api_send = ?api_send, "发送的 API 请求详情");

        let transport = self
            .transport
            .get()
            .ok_or_else(|| anyhow::anyhow!("NapCat is not initialized"))?;
        let pending = transport.send_api(echo, msg)?;
        Ok(api::ApiResponsePending::from_pending(pending))
    }
}

#[derive(Deserialize, Debug)]
struct EchoOnly {
    echo: String,
}

#[async_trait]
impl BotHandler for NapcatAdapter {
    async fn init(&self, transport: Transport) -> Result<()> {
        self.transport
            .set(transport)
            .map_err(|_| anyhow::anyhow!("NapCat already initialized"))?;

        info!("Napcat 适配器初始化成功");

        Ok(())
    }

    async fn handle_api(&self, message: Utf8Bytes) {
        debug!(message = %message, "收到 API 返回");
        trace!(message = ?message, "原始 API 返回消息");

        let echo_only = serde_json::from_slice::<EchoOnly>(message.as_bytes()).ok();

        let echo = match echo_only {
            None => {
                error!("解析 API 返回的 Echo 字段失败，无法匹配响应");
                return;
            }
            Some(e) => e.echo,
        };

        echo_send_result(&echo, message);
    }

    async fn handle_event(&self, event: Utf8Bytes) {
        debug!(event = %event, "收到事件");
        trace!(event = ?event, "原始事件消息");

        let data = serde_json::from_slice::<Event>(event.as_bytes());

        match data {
            Ok(evt) => {
                debug!(event = ?evt, "事件解析成功");
                trace!(event = ?evt, "已解析的事件对象");

                if let Err(e) = self.handler.send(evt) {
                    error!(error = ?e, "分发事件失败");
                } else {
                    trace!("事件已成功分发到内部处理通道");
                }
            }
            Err(e) => {
                error!(error = ?e, "事件解析失败");
            }
        }
    }

    async fn on_connect(&self) {
        info!("成功连接到服务器");
    }

    async fn on_disconnect(&self) {
        info!("已断开与服务器的连接");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::message::api::GetGroupList;

    #[tokio::test]
    async fn offline_api_fails_before_and_after_initialization() {
        let (adapter, _events) = NapcatAdapter::new();
        let params = GetGroupList::new(false);
        assert!(adapter.call_api(&params, Echo::new()).await.is_err());
        adapter.init(Transport::default()).await.unwrap();
        assert!(adapter.call_api(&params, Echo::new()).await.is_err());
    }
}
