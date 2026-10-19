use crate::abi::message::api::{ApiResponse, Data};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug)]
pub struct SendMsgData {
    pub message_id: i64,
}

impl Data for SendMsgData {}

pub type SendMsgResponse = ApiResponse<SendMsgData>;

#[derive(Serialize, Deserialize, Debug)]
pub struct ForwardMsgData {
    pub message_id: i64,
    pub res_id: Option<String>,
}

impl Data for ForwardMsgData {}

pub type ForwardMsgResponse = ApiResponse<ForwardMsgData>;

#[derive(Serialize, Deserialize, Debug)]
pub struct PrivateForwardMsgData {
    // NapCat 实际回的是 {message_id, res_id}，和群转发一样，没有 messages；
    // 写成必填会让发送成功的私聊转发也报「反序列化失败」。
    //#[serde(alias = "message")]
    //pub messages: MessageReceive,
    pub message_id: Option<i64>,
    pub res_id: Option<String>,
}

impl Data for PrivateForwardMsgData {}

pub type PrivateForwardMsgResponse = ApiResponse<PrivateForwardMsgData>;
