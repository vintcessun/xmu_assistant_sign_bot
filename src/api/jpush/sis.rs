//! JPush SIS（Server IP Service）：UDP 问一下该连哪台长连接服务器。

use anyhow::{Result, anyhow};
use serde::Deserialize;
use std::time::Duration;
use tokio::net::UdpSocket;
use tracing::debug;

const SIS_PORT: u16 = 19000;
const SIS_SEND_LEN: usize = 128;
const SIS_TIMEOUT: Duration = Duration::from_secs(6);
const SIS_HOSTS: [&str; 4] = [
    "s.jpush.cn",
    "sis.jpush.io",
    "easytomessage.com",
    "113.31.17.108",
];
/// SIS 全部失败时的兜底（TCP，不依赖 UDP 出网）。
pub const FALLBACK_CONN: &str = "im64.jpush.cn:3000";

#[derive(Deserialize, Default, Debug)]
struct SisResponse {
    #[serde(default)]
    ips: Vec<String>,
    #[serde(default)]
    op_conns: Vec<String>,
}

/// Android SDK 用的 128 字节定长请求。
pub fn build_request(app_key: &str, sdk_version: &str, juid: u64) -> [u8; SIS_SEND_LEN] {
    fn copy_into(buf: &mut [u8], offset: usize, value: &[u8]) {
        let end = buf.len().min(offset + value.len());
        buf[offset..end].copy_from_slice(&value[..end - offset]);
    }
    let mut buf = [0u8; SIS_SEND_LEN];
    buf[0..2].copy_from_slice(&(SIS_SEND_LEN as u16).to_be_bytes());
    copy_into(&mut buf, 2, b"UFwifi");
    buf[38..42].copy_from_slice(&((juid & 0x7FFF_FFFF) as u32).to_be_bytes());
    let app_key = if app_key.len() > 50 {
        &app_key[..49]
    } else {
        app_key
    };
    copy_into(&mut buf, 42, app_key.as_bytes());
    copy_into(&mut buf, 92, sdk_version.as_bytes());
    buf
}

async fn query(host: &str, payload: &[u8]) -> Result<SisResponse> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    socket.send_to(payload, (host, SIS_PORT)).await?;
    let mut buf = vec![0u8; 4096];
    let (n, _) = tokio::time::timeout(SIS_TIMEOUT, socket.recv_from(&mut buf))
        .await
        .map_err(|_| anyhow!("SIS {host} 超时"))??;
    Ok(serde_json::from_slice(&buf[..n])?)
}

/// 候选长连接地址：第一个有结果的 SIS 返回的 ips + op_conns，最后总是追加兜底地址。
pub async fn resolve(app_key: &str, sdk_version: &str, juid: u64) -> Vec<String> {
    let payload = build_request(app_key, sdk_version, juid);
    let mut conns = Vec::new();
    for host in SIS_HOSTS {
        match query(host, &payload).await {
            Ok(resp) => {
                debug!(host, ips = ?resp.ips, op_conns = ?resp.op_conns, "JPush SIS 结果");
                conns.extend(resp.ips);
                conns.extend(resp.op_conns);
                if !conns.is_empty() {
                    break;
                }
            }
            Err(e) => debug!(host, error = ?e, "JPush SIS 查询失败"),
        }
    }
    conns.push(FALLBACK_CONN.to_string());
    conns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_matches_reference_bytes() {
        let req = build_request(super::super::client::APP_KEY, "5.2.2", 0);
        let hex: String = req.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "0080554677696669000000000000000000000000000000000000000000000000000000000000000000003135313236646133646331336431636265383437353132620000000000000000000000000000000000000000000000000000352e322e3200000000000000000000000000000000000000000000000000000000000000"
        );
    }
}
