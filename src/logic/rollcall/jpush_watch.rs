//! JPush 长连接试验：**此刻处在定时签到蹲守窗口里**（上课前后各十分钟）的课，每门挂一条连接，
//! 订阅这门课的 tag，收到什么记什么；课出了窗口就断开。
//!
//! 「哪些课在窗口里」直接复用定时签到的判定（[`class_codes_in_session_now`]），只读，
//! 不参与定时签到的任何决策。
//!
//! 只记日志、不触发签到，用来确认推送是否真的比轮询更早、更可靠。确认可行后再接进定时签到。
//! 日志统一以「JPush」开头，`grep JPush` 即可。
//!
//! 厦大的 tag 可以由课程 id 直接拼出来（`/api/user/tags` 实测）：
//! `XMU_o_1_c_{course_id}_l_zh_hans` 和学生专用的 `XMU_o_1_c_{course_id}_s_l_zh_hans`。
//! 不绑 alias：alias 是按用户的，绑上可能和本人手机抢推送。

use super::course_index::current_index;
use super::data::JPUSH_CREDENTIALS;
use super::time::class_codes_in_session_now;
use super::timetable::all_timetable_users;
use crate::api::jpush::client::{Connection, LoginRejected};
use crate::api::jpush::codec::Push;
use dashmap::DashMap;
use serde_json::Value;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{debug, info, warn};

/// 每隔多久按蹲守窗口增减连接。窗口本身提前十分钟打开，一分钟的粒度足够。
const RESYNC_INTERVAL: Duration = Duration::from_secs(60);
/// 新开连接之间的间隔：每门课第一次连要注册一台设备，别一下子全打过去。
const SPAWN_GAP: Duration = Duration::from_secs(3);
const BACKOFF_MIN: Duration = Duration::from_secs(5);
const BACKOFF_MAX: Duration = Duration::from_secs(10 * 60);
/// 连接撑过这么久才算稳定，退避时间归零。
const STABLE_AFTER: Duration = Duration::from_secs(5 * 60);

static WATCHERS: LazyLock<DashMap<i64, JoinHandle<()>>> = LazyLock::new(DashMap::new);

/// 对照用：每场签到分别第一次被推送 / 轮询看到的时刻。
static PUSH_SEEN: LazyLock<DashMap<i64, Instant>> = LazyLock::new(DashMap::new);
static POLL_SEEN: LazyLock<DashMap<i64, Instant>> = LazyLock::new(DashMap::new);
const SEEN_KEEP: Duration = Duration::from_secs(24 * 60 * 60);

fn first_seen(table: &DashMap<i64, Instant>, rollcall_id: i64) -> bool {
    if table.len() > 2000 {
        table.retain(|_, at| at.elapsed() < SEEN_KEEP);
    }
    let mut first = false;
    table.entry(rollcall_id).or_insert_with(|| {
        first = true;
        Instant::now()
    });
    first
}

/// 定时签到的轮询第一次看到某场签到时调用。只记日志，不影响签到。
pub fn note_polled(course_id: i64, rollcall_id: i64) {
    if !first_seen(&POLL_SEEN, rollcall_id) {
        return;
    }
    let push_lead = PUSH_SEEN
        .get(&rollcall_id)
        .map(|at| format!("{:.1}", at.elapsed().as_secs_f64()));
    info!(
        course_id,
        rollcall_id,
        jpush_watched = WATCHERS.contains_key(&course_id),
        push_lead_secs = push_lead.as_deref().unwrap_or("推送未到"),
        "JPush 对照：轮询发现签到"
    );
}

pub fn course_tags(course_id: i64) -> Vec<String> {
    vec![
        format!("XMU_o_1_c_{course_id}_l_zh_hans"),
        format!("XMU_o_1_c_{course_id}_s_l_zh_hans"),
    ]
}

pub fn spawn_jpush_watch() {
    tokio::spawn(async {
        loop {
            sync_watchers().await;
            tokio::time::sleep(RESYNC_INTERVAL).await;
        }
    });
}

async fn sync_watchers() {
    let Some(index) = current_index().await else {
        debug!("JPush 试验：选课索引未就绪，稍后再同步");
        return;
    };
    let mut wanted: Vec<i64> = all_timetable_users()
        .into_iter()
        .flat_map(class_codes_in_session_now)
        .filter_map(|code| index.id_of_class_code(&code))
        .collect();
    wanted.sort_unstable();
    wanted.dedup();

    let stale: Vec<i64> = WATCHERS
        .iter()
        .map(|e| *e.key())
        .filter(|id| !wanted.contains(id))
        .collect();
    for course_id in &stale {
        if let Some((_, handle)) = WATCHERS.remove(course_id) {
            handle.abort();
        }
    }

    let mut started = 0usize;
    for course_id in wanted {
        if WATCHERS.contains_key(&course_id) {
            continue;
        }
        WATCHERS.insert(course_id, tokio::spawn(watch_course(course_id)));
        started += 1;
        tokio::time::sleep(SPAWN_GAP).await;
    }
    if started > 0 || !stale.is_empty() {
        info!(
            started,
            stopped = stale.len(),
            total = WATCHERS.len(),
            "JPush 试验：按蹲守窗口增减连接"
        );
    }
}

async fn watch_course(course_id: i64) {
    let mut backoff = BACKOFF_MIN;
    loop {
        let began = Instant::now();
        if let Err(e) = run_once(course_id).await {
            if e.downcast_ref::<LoginRejected>().is_some() {
                // 存下来的设备凭证失效了，清掉，下一轮重新注册。
                let _ = JPUSH_CREDENTIALS.remove(&course_id);
            }
            if began.elapsed() >= STABLE_AFTER {
                backoff = BACKOFF_MIN;
            }
            warn!(course_id, error = %e, retry_in = backoff.as_secs(), "JPush 连接断开");
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(BACKOFF_MAX);
    }
}

async fn run_once(course_id: i64) -> anyhow::Result<()> {
    let mut creds = JPUSH_CREDENTIALS
        .get(&course_id)
        .map(|c| (*c).clone())
        .unwrap_or_default();
    let (mut conn, registered) = Connection::open(&mut creds).await?;
    if registered {
        JPUSH_CREDENTIALS.insert(course_id, Arc::new(creds.clone()))?;
    }

    let (status, early) = conn.add_tags(&course_tags(course_id)).await?;
    if status != 0 {
        anyhow::bail!("绑定 tag 被拒 status={status}");
    }
    info!(
        course_id,
        server = %conn.server,
        reg_id = %creds.reg_id,
        registered,
        "JPush 已连上并订阅课程"
    );
    for push in early {
        log_push(course_id, &push);
    }

    loop {
        let push = conn.next_push().await?;
        log_push(course_id, &push);
    }
}

/// 推送内容的形状正是这次试验要摸清的，原文整段记下来。
fn log_push(course_id: i64, push: &Push) {
    let parsed: Option<Value> = serde_json::from_str(&push.content).ok();
    let event = parsed.as_ref().and_then(event_title);
    let rollcall_id = parsed
        .as_ref()
        .and_then(|v| find_field(v, &["acme-rollcall-id", "rollcallId", "rollcall_id"], 0));
    let poll_lead = rollcall_id
        .as_deref()
        .and_then(|id| id.parse::<i64>().ok())
        .filter(|id| first_seen(&PUSH_SEEN, *id))
        .and_then(|id| {
            POLL_SEEN
                .get(&id)
                .map(|at| format!("{:.1}", at.elapsed().as_secs_f64()))
        });
    info!(
        course_id,
        poll_lead_secs = poll_lead.as_deref().unwrap_or("-"),
        msg_type = push.msg_type,
        msg_id = push.msg_id,
        event = event.as_deref().unwrap_or("?"),
        rollcall_id = rollcall_id.as_deref().unwrap_or("?"),
        content = %push.content,
        "JPush 收到推送"
    );
}

/// 签到事件的类型在 `extras.title` / `n_extras.title` 里（NUMBER_ROLLCALL 等）。
fn event_title(v: &Value) -> Option<String> {
    for key in ["extras", "n_extras"] {
        if let Some(title) = v
            .get(key)
            .and_then(|e| e.get("title"))
            .and_then(Value::as_str)
        {
            return Some(title.to_string());
        }
    }
    find_field(v, &["title", "event", "type"], 0)
}

/// 在嵌套 JSON（包括字符串里再套的 JSON）里找第一个出现的字段。
fn find_field(v: &Value, names: &[&str], depth: usize) -> Option<String> {
    if depth > 6 {
        return None;
    }
    match v {
        Value::Object(map) => {
            for name in names {
                match map.get(*name) {
                    Some(Value::String(s)) if !s.is_empty() => return Some(s.clone()),
                    Some(Value::Number(n)) => return Some(n.to_string()),
                    _ => {}
                }
            }
            map.values().find_map(|c| find_field(c, names, depth + 1))
        }
        Value::Array(items) => items.iter().find_map(|c| find_field(c, names, depth + 1)),
        Value::String(s) if s.trim_start().starts_with(['{', '[']) => {
            let inner: Value = serde_json::from_str(s).ok()?;
            find_field(&inner, names, depth + 1)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_follow_xmu_format() {
        assert_eq!(
            course_tags(51442),
            ["XMU_o_1_c_51442_l_zh_hans", "XMU_o_1_c_51442_s_l_zh_hans"]
        );
    }

    #[test]
    fn summary_fields_from_nested_payload() {
        let v: Value = serde_json::from_str(
            r#"{"n_content":"签到","n_extras":{"title":"RADAR_ROLLCALL","payload":"{\"rollcallId\":407067}"}}"#,
        )
        .unwrap();
        assert_eq!(event_title(&v).as_deref(), Some("RADAR_ROLLCALL"));
        assert_eq!(
            find_field(&v, &["rollcallId"], 0).as_deref(),
            Some("407067")
        );
    }
}
