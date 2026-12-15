//! JCore 4.5.3（Android）线上格式：24 字节请求头 / 20 字节响应头 + AES-256-CBC 包体。
//!
//! 逐字节照搬 RinnMoe/TronclassJpush（Python，移植自 thibauddavid/jpush-go）里
//! `JCore453Codec` 的写法，那份实现收到过真实的雷达签到推送。字段顺序别「整理」，
//! 注册包差一个字段服务端就回 1005。测试里的参考字节由那份 Python 代码生成。

use aes::Aes256;
use anyhow::{Result, anyhow, bail};
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
use md5::{Digest, Md5};
use tokio::io::{AsyncRead, AsyncReadExt};

pub const CMD_REGISTER: u8 = 0;
pub const CMD_LOGIN: u8 = 1;
pub const CMD_HEARTBEAT: u8 = 2;
pub const CMD_PUSH_MESSAGE: u8 = 3;
pub const CMD_PUSH_RECEIVED: u8 = 4;
pub const CMD_TAG_ALIAS: u8 = 10;
pub const CMD_ACK: u8 = 19;
pub const CMD_TAGS_V2: u8 = 28;
pub const CMD_TAG_ALIAS_V2: u8 = 29;

const RESPONSE_HEAD_LEN: usize = 20;
const MAX_PACKET_SIZE: usize = 7168;
const JCORE_VERSION_ANDROID: u8 = 24;
const VER_TAGS: u8 = 1;
const VER_TAG_ALIAS: u8 = 2;
const JCORE_ALGO_AES: u8 = 1;
const JCORE_ENC_FLAG: u8 = 0x80;

/// JCore 4.5.3 的版本号（`4<<16 | 5<<8 | 3`）。
pub const JCORE_453_REG_VERSION: u32 = (4 << 16) | (5 << 8) | 3;

pub fn md5_hex(value: &str) -> String {
    let digest = Md5::digest(value.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// `"1.2.3"` -> `1<<16 | 2<<8 | 3`。
pub fn version_code(value: &str) -> u32 {
    let mut parts = value.split('.');
    let mut next = || {
        parts
            .next()
            .and_then(|p| p.trim().parse::<u32>().ok())
            .unwrap_or(0)
    };
    let (a, b, c) = (next(), next(), next());
    (a << 16) | (b << 8) | c
}

fn jckp_transform(value: u64) -> u64 {
    let (multiplier, offset) = match value % 10 {
        1 => (5, 88),
        2 => (23, 15),
        3 => (3, 73),
        4 => (13, 96),
        5 => (17, 49),
        6 => (7, 68),
        7 => (31, 39),
        8 => (29, 41),
        9 => (37, 91),
        _ => (8, 74),
    };
    multiplier * value + value % offset
}

/// 包体密钥：`md5("JCKP" + transform(seed))` 的 32 个十六进制字符本身就是 AES-256 密钥，
/// IV 取这串字符的前 16 个（不是摘要的原始字节）。
pub fn derive_key(seed: u64) -> String {
    md5_hex(&format!("JCKP{}", jckp_transform(seed)))
}

fn aes_encrypt(key: &str, body: &[u8]) -> Vec<u8> {
    let key = key.as_bytes();
    cbc::Encryptor::<Aes256>::new_from_slices(key, &key[..16])
        .expect("jpush AES-256 key/iv length")
        .encrypt_padded_vec::<Pkcs7>(body)
}

fn aes_decrypt(key: &str, encrypted: &[u8]) -> Result<Vec<u8>> {
    if encrypted.is_empty() || !encrypted.len().is_multiple_of(16) {
        bail!("jpush: 密文长度 {} 不是 16 的倍数", encrypted.len());
    }
    let key = key.as_bytes();
    cbc::Decryptor::<Aes256>::new_from_slices(key, &key[..16])
        .map_err(|e| anyhow!("jpush: 密钥长度无效: {e}"))?
        .decrypt_padded_vec::<Pkcs7>(encrypted)
        .map_err(|e| anyhow!("jpush: 解密失败: {e}"))
}

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn int1(&mut self, v: u8) {
        self.0.push(v);
    }
    fn int2(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn int4(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn long8(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    /// 2 字节长度前缀的 UTF-8 串；空串写成长度 0。
    fn tlv2(&mut self, v: &str) {
        let bytes = v.as_bytes();
        if bytes.is_empty() || bytes.len() > 0xFFFF {
            self.int2(0);
            return;
        }
        self.int2(bytes.len() as u16);
        self.0.extend_from_slice(bytes);
    }
    fn fixed_string(&mut self, v: &str, len: usize) {
        let bytes = &v.as_bytes()[..v.len().min(len)];
        self.0.extend_from_slice(bytes);
        self.0.resize(self.0.len() + len - bytes.len(), 0);
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }
    fn take(&mut self, n: usize, what: &str) -> Result<&'a [u8]> {
        if self.pos + n > self.buf.len() {
            bail!(
                "jpush: 读 {what} 时包体截断（{}/{}）",
                self.pos,
                self.buf.len()
            );
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn int1(&mut self) -> Result<u8> {
        Ok(self.take(1, "int1")?[0])
    }
    fn int2(&mut self) -> Result<i16> {
        Ok(i16::from_be_bytes(self.take(2, "int2")?.try_into()?))
    }
    fn int4(&mut self) -> Result<i32> {
        Ok(i32::from_be_bytes(self.take(4, "int4")?.try_into()?))
    }
    fn long8(&mut self) -> Result<i64> {
        Ok(i64::from_be_bytes(self.take(8, "long8")?.try_into()?))
    }
    fn tlv2(&mut self) -> Result<String> {
        let len = u16::from_be_bytes(self.take(2, "tlv2 长度")?.try_into()?) as usize;
        let bytes = self.take(len, "tlv2 内容")?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

pub struct RegisterParams<'a> {
    pub key: &'a str,
    pub apk_version: &'a str,
    pub client_info: &'a str,
    pub key_ext: &'a str,
    pub reg_business: u32,
}

pub struct LoginParams<'a> {
    /// 大写的 md5(password)。
    pub password_md5: &'a str,
    pub app_key: &'a str,
    /// `"{JCore 版本}|{SDK 版本}"`。
    pub version_string: &'a str,
    pub device_hash: &'a str,
}

#[derive(Debug)]
pub struct RegisterResult {
    pub code: i16,
    pub error: String,
    pub juid: u64,
    pub password: String,
    pub reg_id: String,
    pub device_id: String,
}

#[derive(Debug)]
pub struct LoginResult {
    pub code: i16,
    pub error: String,
    pub sid: u32,
    pub server_time: i32,
}

#[derive(Debug)]
pub struct Push {
    pub msg_type: u8,
    pub msg_id: u64,
    /// 原样的 msgContent JSON 字符串。
    pub content: String,
}

#[derive(Debug)]
pub struct Ack {
    pub request_command: u8,
    pub status: i32,
}

#[derive(Debug)]
pub enum Frame {
    Register(RegisterResult),
    Login(LoginResult),
    Push(Push),
    Ack(Ack),
    /// 心跳回包等不关心内容的帧。
    Other(u8),
}

/// 编解码器。注册阶段用随机种子派生密钥，拿到 juid 之后改用 juid。
pub struct Codec {
    reg_seed: u32,
    juid: u64,
}

impl Codec {
    pub fn new(reg_seed: u32) -> Self {
        Self { reg_seed, juid: 0 }
    }

    pub fn set_juid(&mut self, juid: u64) {
        self.juid = juid;
    }

    fn key_seed(&self) -> u64 {
        if self.juid > 0 {
            self.juid
        } else {
            self.reg_seed as u64
        }
    }

    fn head_version(command: u8) -> u8 {
        match command {
            CMD_TAGS_V2 => VER_TAGS,
            CMD_TAG_ALIAS_V2 => VER_TAG_ALIAS,
            _ => JCORE_VERSION_ANDROID,
        }
    }

    /// 24 字节头：`len(2) ver(1) cmd(1) rid(8) seed(4) juid(8)`，长度最高位是加密标志，
    /// 第 5 个字节（rid 的最高字节）被算法号覆盖。
    fn frame(
        command: u8,
        rid: u64,
        juid: u64,
        head_seed: u32,
        key_seed: u64,
        body: &[u8],
    ) -> Vec<u8> {
        let mut w = Writer::default();
        w.int2(0);
        w.int1(Self::head_version(command));
        w.int1(command);
        w.long8(rid);
        w.int4(head_seed);
        w.long8(juid);
        let mut full = w.0;
        full.extend_from_slice(&aes_encrypt(&derive_key(key_seed), body));
        let total = full.len();
        full[0] = ((total >> 8) as u8) | JCORE_ENC_FLAG;
        full[1] = total as u8;
        full[4] = JCORE_ALGO_AES;
        full
    }

    pub fn encode_register(&self, rid: u64, p: &RegisterParams) -> Vec<u8> {
        let mut w = Writer::default();
        w.tlv2(p.key);
        w.tlv2(p.apk_version);
        w.tlv2(p.client_info);
        w.int1(0);
        w.tlv2(p.key_ext);
        w.int4(p.reg_business);
        w.tlv2(""); // account_id
        let seed = self.reg_seed;
        Self::frame(CMD_REGISTER, rid, 0, seed, seed as u64, &w.0)
    }

    pub fn encode_login(&mut self, rid: u64, juid: u64, p: &LoginParams) -> Vec<u8> {
        self.set_juid(juid);
        let mut w = Writer::default();
        w.fixed_string("a", 4);
        w.tlv2(&p.password_md5.to_uppercase());
        w.tlv2(p.version_string);
        w.tlv2(p.app_key);
        w.int4(0);
        w.int1(1);
        w.int1(0x81);
        w.int1(1);
        w.tlv2(p.device_hash);
        w.int4(2);
        w.fixed_string("CN", 2);
        w.int1(0);
        w.int1(0);
        w.int1(1);
        Self::frame(CMD_LOGIN, rid, juid, 0, juid, &w.0)
    }

    /// tag 包的头部种子位放的是登录返回的 sid（心跳和推送确认放 0）。
    pub fn encode_set_tags(&self, rid: u64, juid: u64, sid: u32, action: &str) -> Vec<u8> {
        let mut w = Writer::default();
        w.tlv2(action);
        Self::frame(CMD_TAGS_V2, rid, juid, sid, juid, &w.0)
    }

    pub fn encode_heartbeat(&self, rid: u64, juid: u64) -> Vec<u8> {
        Self::frame(CMD_HEARTBEAT, rid, juid, 0, juid, &[])
    }

    pub fn encode_push_ack(&self, rid: u64, juid: u64, msg_type: u8, msg_id: u64) -> Vec<u8> {
        let mut w = Writer::default();
        w.int2(0);
        w.int1(msg_type);
        w.long8(msg_id);
        Self::frame(CMD_PUSH_RECEIVED, rid, juid, 0, juid, &w.0)
    }

    pub fn decode(&self, data: &[u8]) -> Result<Frame> {
        if data.len() < RESPONSE_HEAD_LEN {
            bail!("jpush: 帧太短: {} 字节", data.len());
        }
        let wire_length = u16::from_be_bytes([data[0], data[1]]);
        let total = (wire_length & 0x7FFF) as usize;
        let command = data[3];
        let body_end = if (RESPONSE_HEAD_LEN..=data.len()).contains(&total) {
            total
        } else {
            data.len()
        };
        let encrypted = wire_length & ((JCORE_ENC_FLAG as u16) << 8) != 0;
        let raw = &data[RESPONSE_HEAD_LEN..body_end];
        let body = if encrypted && !raw.is_empty() {
            aes_decrypt(&derive_key(self.key_seed()), raw)?
        } else {
            raw.to_vec()
        };
        let mut r = Reader::new(&body);

        Ok(match command {
            CMD_REGISTER => {
                let code = r.int2()?;
                let mut res = RegisterResult {
                    code,
                    error: String::new(),
                    juid: 0,
                    password: String::new(),
                    reg_id: String::new(),
                    device_id: String::new(),
                };
                if code == 0 {
                    res.juid = r.long8()? as u64;
                    res.password = r.tlv2()?;
                    res.reg_id = r.tlv2()?;
                    if r.remaining() >= 2 {
                        res.device_id = r.tlv2()?;
                    }
                } else if code > 0 && r.remaining() >= 2 {
                    res.error = r.tlv2()?;
                }
                Frame::Register(res)
            }
            CMD_LOGIN => {
                let code = r.int2()?;
                let mut res = LoginResult {
                    code,
                    error: String::new(),
                    sid: 0,
                    server_time: 0,
                };
                if code == 0 {
                    res.sid = r.int4()? as u32;
                    let _server_version = r.int2()?;
                    let _session_key = r.tlv2()?;
                    res.server_time = r.int4()?;
                } else if code > 0 && r.remaining() >= 2 {
                    res.error = r.tlv2()?;
                }
                Frame::Login(res)
            }
            CMD_PUSH_MESSAGE => Frame::Push(Push {
                msg_type: r.int1()?,
                msg_id: r.long8()? as u64,
                content: r.tlv2()?,
            }),
            CMD_ACK => {
                let request_command = r.int1()?;
                let _step = r.int1()?;
                let status = r.int1()? as i32;
                Frame::Ack(Ack {
                    request_command,
                    status,
                })
            }
            CMD_TAGS_V2 | CMD_TAG_ALIAS_V2 => {
                let payload = r.tlv2()?;
                let status = serde_json::from_str::<serde_json::Value>(&payload)
                    .ok()
                    .and_then(|v| v.get("code").and_then(|c| c.as_i64()))
                    .unwrap_or(0) as i32;
                Frame::Ack(Ack {
                    request_command: command,
                    status,
                })
            }
            CMD_TAG_ALIAS => Frame::Ack(Ack {
                request_command: CMD_TAG_ALIAS,
                status: r.int2()? as i32,
            }),
            other => Frame::Other(other),
        })
    }
}

/// 读一整帧（含 2 字节长度前缀）。
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Vec<u8>> {
    let mut prefix = [0u8; 2];
    reader.read_exact(&mut prefix).await?;
    let total = (u16::from_be_bytes(prefix) & 0x7FFF) as usize;
    if total < RESPONSE_HEAD_LEN {
        bail!("jpush: 帧长度 {total} 小于响应头");
    }
    if total > MAX_PACKET_SIZE {
        bail!("jpush: 帧长度 {total} 超过上限 {MAX_PACKET_SIZE}");
    }
    let mut frame = vec![0u8; total];
    frame[..2].copy_from_slice(&prefix);
    reader.read_exact(&mut frame[2..]).await?;
    Ok(frame)
}

#[cfg(test)]
mod tests {
    //! 参考字节来自 TronclassJpush 的 Python 实现（固定种子 / juid / 设备标识）。
    use super::*;

    const APP_KEY: &str = "15126da3dc13d1cbe847512b";
    const PKG: &str = "com.wisdomgarden.trpc";
    const UDID: &str = "0123456789abcdef0123456789abcdef";
    const AID: &str = "0011223344556677";
    const JUID: u64 = 12345678901;
    const SEED: u32 = 0x123456;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn key_derivation_matches_reference() {
        assert_eq!(derive_key(SEED as u64), "f32046c83ac1fdf6cc482262fc390808");
        assert_eq!(derive_key(JUID), "152bde16c196dafd95da46e6d71ae9f7");
        assert_eq!(
            format!(
                "{JCORE_453_REG_VERSION}|{}",
                version_code(super::super::client::SDK_VERSION)
            ),
            "263427|328194"
        );
    }

    #[test]
    fn requests_match_reference_bytes() {
        let mut codec = Codec::new(SEED);
        let key = format!("{AID}$$ $${PKG}$${APP_KEY}");
        let key_ext = format!("0$${UDID}$$ $${AID}$$ $$ ");
        let register = codec.encode_register(
            1,
            &RegisterParams {
                key: &key,
                apk_version: super::super::client::APP_VERSION,
                client_info: super::super::client::CLIENT_INFO,
                key_ext: &key_ext,
                reg_business: 1,
            },
        );
        assert_eq!(hex(&register), REF_REGISTER);

        let password_md5 = md5_hex("pw-abc").to_uppercase();
        let login = codec.encode_login(
            2,
            JUID,
            &LoginParams {
                password_md5: &password_md5,
                app_key: APP_KEY,
                version_string: "263427|328194",
                device_hash: UDID,
            },
        );
        assert_eq!(hex(&login), REF_LOGIN);
        assert_eq!(hex(&codec.encode_heartbeat(3, JUID)), REF_HEARTBEAT);
        let action = r#"{"op":"add","platform":"a","tags":["XMU_o_1_c_1_l_zh_hans","XMU_o_1_c_1_s_l_zh_hans"]}"#;
        assert_eq!(
            hex(&codec.encode_set_tags(4, JUID, 987654, action)),
            REF_TAGS
        );
        assert_eq!(
            hex(&codec.encode_push_ack(5, JUID, 7, 1122334455667788)),
            REF_PUSH_ACK
        );
    }

    #[test]
    fn responses_decode() -> Result<()> {
        let codec = Codec::new(SEED);
        let Frame::Register(reg) = codec.decode(&unhex(REF_REGISTER_RESP))? else {
            panic!("应为注册回包");
        };
        assert_eq!((reg.code, reg.juid), (0, JUID));
        assert_eq!(
            (reg.password.as_str(), reg.reg_id.as_str()),
            ("pw-abc", "regid-x")
        );

        let mut codec = Codec::new(SEED);
        codec.set_juid(JUID);
        let Frame::Login(login) = codec.decode(&unhex(REF_LOGIN_RESP))? else {
            panic!("应为登录回包");
        };
        assert_eq!(
            (login.code, login.sid, login.server_time),
            (0, 987654, 1700000000)
        );
        let Frame::Push(push) = codec.decode(&unhex(REF_PUSH_FRAME))? else {
            panic!("应为推送");
        };
        assert_eq!((push.msg_type, push.msg_id), (7, 1122334455667788));
        assert!(push.content.contains("RADAR_ROLLCALL"));
        let Frame::Ack(ack) = codec.decode(&unhex(REF_TAGS_RESP))? else {
            panic!("应为 tag 回执");
        };
        assert_eq!((ack.request_command, ack.status), (CMD_TAGS_V2, 0));
        Ok(())
    }

    #[tokio::test]
    async fn read_frame_splits_stream() -> Result<()> {
        let mut stream = unhex(REF_PUSH_FRAME);
        stream.extend(unhex(REF_TAGS_RESP));
        let mut cursor = std::io::Cursor::new(stream);
        assert_eq!(hex(&read_frame(&mut cursor).await?), REF_PUSH_FRAME);
        assert_eq!(hex(&read_frame(&mut cursor).await?), REF_TAGS_RESP);
        Ok(())
    }

    const REF_REGISTER: &str = "817818000100000000000001001234560000000000000000d4349c3baa18554e085075b0c77187ed55e5c12ec7d5dfac92ea316ee4d772c8f1db9fccecf64c82d24a956eb5d3a2ec6f324e7d867248d58ca6442d8f2665c5c084c5ff36ca22973c34f81ea45b61f3fa59373fd8320c0916f300704bf4f2a14b59f3b2f1eefa0a964c58f47087252b12c9e186f904a446c3cff657e14675fae1b75e4e0bbe3e408c333af507f27f07a4fc046b94677aa6cb50b279531b62d81f026956e7a25a477d264e4a77712f77624cc524d2ecf3ce3ae342a0efb930563a4a229fcc83efa3cc0e1d7b6960e3f5cb71fdd5ca0fdd5711728e03f3f7d283155ad356e0b6843efbe6d976f674835269cbdfc02f81cf2d87f96dc6e525d68c4e15f816fc5195ecdd66319d6fbe7df930f0e0a85be70c0bc0352ae53d54751a62ac2f1973bbf1d42de3c2f63739a101f974b3264427fdc7f04f1566b4038ac3f4f95bf6916da39061eb95f915f55ce2360e9ff851f40fcec9865ea40a47ad38";
    const REF_LOGIN: &str = "80a8180101000000000000020000000000000002dfdc1c35d8b6e6415dc1cf88a889a4f161986042b1dfa20e2e9c558b27fcaa2ed7ecdc181bb1279180da068c085df7a62c887ba2fce4d13ffec1ed9b87f35e2d87709ec24f7bd5270a6661f9d3e417a324faa6c2e92607c81f6901227708b2df80153f81122d6b077314760b733060db88bc407ec05e8b840b9eb309a283a63f7fceec3e3de9d814e0a61070c55c313fc2297a3c";
    const REF_HEARTBEAT: &str =
        "8028180201000000000000030000000000000002dfdc1c356707d9e2ad00cdc8d62c8400e6cef160";
    const REF_TAGS: &str = "8078011c0100000000000004000f120600000002dfdc1c350c5b1d45d0b8cd55b98bd17aac43ac02a7265e393c9decb49f24aa247f6d9d55e93c06e5bb372790b36b6a89360ac65fe7d4896d3e6655f7091828ac23fff0801d3165e211130cdf12c139ebc9b5b15a827000f68938f462021f62d3740c63fe";
    const REF_PUSH_ACK: &str =
        "8028180401000000000000050000000000000002dfdc1c3584671831d97db58334e03ccefab61ec2";
    const REF_PUSH_FRAME: &str = "80641803000000000000004d00000002dfdc1c35322f95253ba0a2eb972f6560599ed4698c135d3f93f0e2f0ef91b9b1c7de0f537d110280aa6d4fb7ab53fb2e1cd56adf49bc09b129ba0647b0c77b2fa49e86f5becbec921cc973210e69ba5d23a7be65";
    const REF_LOGIN_RESP: &str = "80341801000000000000004d00000002dfdc1c35ae9739834c418a5e0e807f09e3e8011d0fd7594b08ad7fb144e08111a5637f64";
    const REF_REGISTER_RESP: &str = "80441800000000000000000100000000000000003ef41cd66e3b54aea8c52bc8f6988f06c8c3570baf3ac44e42a6ecd9f5dbcd664807c8b24a53f672a9bb95acedb3c42a";
    const REF_TAGS_RESP: &str =
        "8024181c000000000000004d00000002dfdc1c35a2df21f3c14d5b491978d142c47a48ce";
}
