//! 畅课 App 用的 JPush 长连接（极光推送设备端协议），用来代替轮询签到列表。
//! 目前只是试验：收到什么记什么，不触发签到。

pub mod client;
pub mod codec;
pub mod sis;
