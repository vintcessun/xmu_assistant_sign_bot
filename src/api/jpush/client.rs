//! 只收不发的 JPush 设备端：注册（一次，凭证持久化）→ 登录 → 绑 tag → 心跳 + 收推送。

use super::codec::{
    CMD_TAG_ALIAS, CMD_TAGS_V2, Codec, Frame, JCORE_453_REG_VERSION, LoginParams, Push,
    RegisterParams, md5_hex, read_frame, version_code,
};
use super::sis;
use anyhow::{Result, anyhow, bail};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior};
use tracing::{debug, trace};

// 畅课 Android 安装包里的公开 JPush 身份（取自 TronclassJpush）。
pub const APP_KEY: &str = "15126da3dc13d1cbe847512b";
pub const PACKAGE_NAME: &str = "com.wisdomgarden.trpc";
pub const APP_VERSION: &str = "2.16.0";
pub const SDK_VERSION: &str = "5.2.2";
pub const CLIENT_INFO: &str = "14,34$$Redmi K30 Pro Zoom Edition$$\
2.5.c1-50.1a-14515.23-0605_1248_d46c7e8c13,2.5.c1-50.1a-14515.23-0605_1248_d46c7e8c13$$\
lmipro$$developer-default$$5.2.2|||4.5.3$$0$$1080*2400$$Xiaomi$$34&35";
const REG_BUSINESS: u32 = 1;

const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
const IO_TIMEOUT: Duration = Duration::from_secs(20);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
/// 心跳每 15 秒都会有回包，这么久一个字节都没收到就当连接死了。
const READ_IDLE: Duration = Duration::from_secs(90);

/// 注册拿到的设备身份。存下来复用，免得每次重连都注册一台新设备。
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Credentials {
    pub juid: u64,
    pub password: String,
    pub reg_id: String,
    pub udid: String,
    pub android_id: String,
}

impl Credentials {
    pub fn valid(&self) -> bool {
        self.juid != 0 && !self.password.is_empty() && !self.reg_id.is_empty()
    }

    fn ensure_identity(&mut self) {
        let hex = |n: usize| -> String {
            let mut rng = rand::rng();
            (0..n)
                .map(|_| char::from_digit(rng.random_range(0..16u32), 16).unwrap_or('0'))
                .collect()
        };
        if self.udid.is_empty() {
            self.udid = hex(32);
        }
        if self.android_id.is_empty() {
            self.android_id = hex(16);
        }
    }
}

pub struct Connection {
    writer: OwnedWriteHalf,
    frames: mpsc::Receiver<Result<Vec<u8>>>,
    reader: JoinHandle<()>,
    codec: Codec,
    juid: u64,
    sid: u32,
    rid: u64,
    pub server: String,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

async fn round_trip(stream: &mut TcpStream, codec: &Codec, request: &[u8]) -> Result<Frame> {
    stream.write_all(request).await?;
    let frame = tokio::time::timeout(IO_TIMEOUT, read_frame(stream))
        .await
        .map_err(|_| anyhow!("jpush: 等回包超时"))??;
    codec.decode(&frame)
}

impl Connection {
    /// 连上并登录；`creds` 无效时先注册并就地更新（调用方负责落盘）。
    /// 返回值第二项表示这次是否新注册了设备。
    pub async fn open(creds: &mut Credentials) -> Result<(Self, bool)> {
        creds.ensure_identity();
        let servers = sis::resolve(APP_KEY, SDK_VERSION, creds.juid).await;

        let mut stream = None;
        for addr in &servers {
            match tokio::time::timeout(DIAL_TIMEOUT, TcpStream::connect(addr.as_str())).await {
                Ok(Ok(s)) => {
                    stream = Some((s, addr.clone()));
                    break;
                }
                Ok(Err(e)) => debug!(addr, error = ?e, "JPush 连接失败"),
                Err(_) => debug!(addr, "JPush 连接超时"),
            }
        }
        let (mut stream, server) =
            stream.ok_or_else(|| anyhow!("jpush: 候选服务器都连不上: {servers:?}"))?;
        stream.set_nodelay(true).ok();

        let mut codec = Codec::new(rand::rng().random_range(1..0x0100_0000u32));
        let mut rid = 0u64;
        let mut registered = false;

        if !creds.valid() {
            rid += 1;
            let key = format!("{}$$ $${PACKAGE_NAME}$${APP_KEY}", creds.android_id);
            let key_ext = format!("0$${}$$ $${}$$ $$ ", creds.udid, creds.android_id);
            let request = codec.encode_register(
                rid,
                &RegisterParams {
                    key: &key,
                    apk_version: APP_VERSION,
                    client_info: CLIENT_INFO,
                    key_ext: &key_ext,
                    reg_business: REG_BUSINESS,
                },
            );
            let Frame::Register(res) = round_trip(&mut stream, &codec, &request).await? else {
                bail!("jpush: 注册回包类型不对");
            };
            if res.code != 0 {
                bail!("jpush: 注册失败 code={} {}", res.code, res.error);
            }
            if res.reg_id.is_empty() || res.juid == 0 {
                bail!("jpush: 注册回包缺 regId/juid");
            }
            creds.juid = res.juid;
            creds.password = res.password;
            creds.reg_id = res.reg_id;
            registered = true;
        }

        rid += 1;
        let password_md5 = md5_hex(&creds.password).to_uppercase();
        let version_string = format!("{JCORE_453_REG_VERSION}|{}", version_code(SDK_VERSION));
        let request = codec.encode_login(
            rid,
            creds.juid,
            &LoginParams {
                password_md5: &password_md5,
                app_key: APP_KEY,
                version_string: &version_string,
                device_hash: &creds.udid,
            },
        );
        let Frame::Login(res) = round_trip(&mut stream, &codec, &request).await? else {
            bail!("jpush: 登录回包类型不对");
        };
        if res.code != 0 {
            bail!(LoginRejected {
                code: res.code,
                error: res.error,
            });
        }
        trace!(
            sid = res.sid,
            server_time = res.server_time,
            "JPush 登录成功"
        );

        let (mut read_half, writer) = stream.into_split();
        let (tx, frames) = mpsc::channel(32);
        let reader = tokio::spawn(async move {
            loop {
                let frame = read_frame(&mut read_half).await;
                let failed = frame.is_err();
                if tx.send(frame).await.is_err() || failed {
                    return;
                }
            }
        });
        codec.set_juid(creds.juid);

        Ok((
            Self {
                writer,
                frames,
                reader,
                codec,
                juid: creds.juid,
                sid: res.sid,
                rid,
                server,
            },
            registered,
        ))
    }

    fn next_rid(&mut self) -> u64 {
        self.rid += 1;
        self.rid
    }

    async fn recv(&mut self, deadline: Duration) -> Result<Frame> {
        let frame = tokio::time::timeout(deadline, self.frames.recv())
            .await
            .map_err(|_| anyhow!("jpush: {}s 没收到任何数据", deadline.as_secs()))?
            .ok_or_else(|| anyhow!("jpush: 读循环已退出"))??;
        self.codec.decode(&frame)
    }

    async fn ack(&mut self, push: &Push) -> Result<()> {
        let rid = self.next_rid();
        let ack = self
            .codec
            .encode_push_ack(rid, self.juid, push.msg_type, push.msg_id);
        self.writer.write_all(&ack).await?;
        Ok(())
    }

    /// 绑定 tag，返回服务端回执状态（0 为成功）。等回执期间到达的推送照常确认并返回。
    pub async fn add_tags(&mut self, tags: &[String]) -> Result<(i32, Vec<Push>)> {
        let action = serde_json::json!({"op": "add", "platform": "a", "tags": tags}).to_string();
        let rid = self.next_rid();
        let request = self
            .codec
            .encode_set_tags(rid, self.juid, self.sid, &action);
        self.writer.write_all(&request).await?;

        let deadline = Instant::now() + IO_TIMEOUT;
        let mut pushes = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                bail!("jpush: 等 tag 回执超时");
            }
            match self.recv(left).await? {
                Frame::Ack(ack)
                    if ack.request_command == CMD_TAGS_V2
                        || ack.request_command == CMD_TAG_ALIAS =>
                {
                    return Ok((ack.status, pushes));
                }
                Frame::Push(push) => {
                    self.ack(&push).await?;
                    pushes.push(push);
                }
                other => trace!(frame = ?other, "等 tag 回执时收到其它帧"),
            }
        }
    }

    /// 维持心跳，直到收到下一条推送（已回确认）。连接出问题时返回错误，调用方重连。
    pub async fn next_push(&mut self) -> Result<Push> {
        let mut heartbeat =
            tokio::time::interval_at(Instant::now() + HEARTBEAT_INTERVAL, HEARTBEAT_INTERVAL);
        heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut idle = Box::pin(tokio::time::sleep(READ_IDLE));
        loop {
            tokio::select! {
                _ = heartbeat.tick() => {
                    let rid = self.next_rid();
                    let beat = self.codec.encode_heartbeat(rid, self.juid);
                    self.writer.write_all(&beat).await?;
                }
                _ = &mut idle => bail!("jpush: {}s 没收到任何数据", READ_IDLE.as_secs()),
                frame = self.frames.recv() => {
                    let frame = frame.ok_or_else(|| anyhow!("jpush: 读循环已退出"))??;
                    idle.as_mut().reset(Instant::now() + READ_IDLE);
                    match self.codec.decode(&frame) {
                        Ok(Frame::Push(push)) => {
                            self.ack(&push).await?;
                            return Ok(push);
                        }
                        Ok(other) => trace!(frame = ?other, "JPush 非推送帧"),
                        Err(e) => debug!(error = ?e, "JPush 帧解码失败"),
                    }
                }
            }
        }
    }
}

/// 登录被拒：多半是存下来的设备凭证失效了，调用方应清掉凭证重新注册。
#[derive(Debug)]
pub struct LoginRejected {
    pub code: i16,
    pub error: String,
}

impl std::fmt::Display for LoginRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "jpush: 登录被拒 code={} {}", self.code, self.error)
    }
}

impl std::error::Error for LoginRejected {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::xmu_service::testenv;

    /// 真连 JPush：注册（凭证存在 target 下复用）→ 登录 → 绑一个不存在的课程 tag。
    /// 不碰厦大任何接口；需要 `XMU_TEST_NETWORK=1`。
    #[tokio::test]
    async fn live_register_login_tags() -> Result<()> {
        if !testenv::network_enabled() {
            return testenv::skipped(module_path!());
        }
        let path = std::path::Path::new("target/jpush_test_credentials.json");
        let mut creds: Credentials = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let (mut conn, registered) = Connection::open(&mut creds).await?;
        std::fs::write(path, serde_json::to_vec(&creds)?)?;
        println!(
            "server={} registered={registered} reg_id={}",
            conn.server, creds.reg_id
        );
        let (status, _) = conn
            .add_tags(&["XMU_o_1_c_0_s_l_zh_hans".to_string()])
            .await?;
        println!("tag status={status}");
        assert_eq!(status, 0);
        Ok(())
    }
}
