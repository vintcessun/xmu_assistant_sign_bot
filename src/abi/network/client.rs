use anyhow::Result;
use async_trait::async_trait;
use serde::Serialize;
use std::fmt;

use crate::abi::{
    echo::Echo,
    message::{Params, api},
};

#[async_trait]
pub trait BotClient {
    /// Submit once; use a fresh `Echo::new()` for every submission/retry.
    /// Success means locally queued, not confirmed by QQ. Dropping the returned
    /// pending handle cancels waiting only, not a queued or transmitted action.
    /// On disconnect the outcome may be unknown: do not automatically replay
    /// side-effecting requests such as sending messages.
    async fn call_api<'a, T: Params + Serialize + fmt::Debug>(
        &'a self,
        params: &'a T,
        echo: Echo,
    ) -> Result<api::ApiResponsePending<T::Response>>;
}
