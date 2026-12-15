//! JPush 长连接：**此刻处在定时签到蹲守窗口里**（上课前后各十分钟）的课，每门挂一条连接，
//! 订阅这门课的 tag；课出了窗口就断开。
//!
//! 「哪些课在窗口里」直接复用定时签到的判定（[`class_codes_in_session_now`]）。
//! 收到点名推送（二维码除外）就让定时签到对这场签到加速（见 `time_sign::on_rollcall_push`），
//! 常规轮询照旧，推送只是让发现更早，漏推时轮询兜底。
//!
//! 同时记录推送与轮询的对照，用来评估漏推比例。日志统一以「JPush」开头，`grep JPush` 即可。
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
use crate::api::xmu_service::lnt::rollcalls::Rollcall;
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use serde_json::Value;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::sync::Notify;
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
/// 新开 watcher 首次上线时的离线积压排空窗口：JPush 会把设备离线数小时期间积压的旧推送
/// 在登录后 0~300ms 内一次性补发，跳过这段旧积压避免刚开 `/notice on` 就把历史旧通知刷进群；
/// 后续断线重连（watcher 仍在运行）不跳过，以免漏掉重连瞬间的真实新通知。
const INITIAL_BACKLOG_DRAIN: Duration = Duration::from_secs(3);

static WATCHERS: LazyLock<DashMap<i64, JoinHandle<()>>> = LazyLock::new(DashMap::new);
static RESYNC_NOTIFY: LazyLock<Notify> = LazyLock::new(Notify::new);

/// 通知开关或选课索引变更后立刻触发一次连接同步，不必等下一轮 60s 周期。
pub fn request_resync() {
    RESYNC_NOTIFY.notify_one();
}

/// 每门课这条连接订阅成功的时刻，连接一断就移除。
/// 对照时据此判断「签到发起那一刻推送通道在不在线」，分清真漏推和来不及订阅。
static SUBSCRIBED: LazyLock<DashMap<i64, DateTime<Utc>>> = LazyLock::new(DashMap::new);

/// 连接存活期间占着 [`SUBSCRIBED`] 里的一项；连接结束（含被 abort）时自动移除。
struct Subscribed(i64);

impl Drop for Subscribed {
    fn drop(&mut self) {
        SUBSCRIBED.remove(&self.0);
    }
}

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
///
/// - `poll_delay_secs`：签到发起到轮询发现隔了多久；
/// - `push_lead_secs`：推送比轮询早多少（推送没到则为「推送未到」）；
/// - `subscribed_secs`：这门课的连接订阅成功多久了（没有在线连接则为「未订阅」）；
/// - `push_missing`：签到发起时通道已经在线、轮询都看到了推送还没来，记为疑似漏推。
///   推送比轮询还晚到的情况会在「JPush 收到推送」那行的 `poll_lead_secs` 里体现。
pub fn note_polled(rollcall: &Rollcall) {
    if !first_seen(&POLL_SEEN, rollcall.rollcall_id) {
        return;
    }
    let now = Utc::now();
    let created = rollcall
        .rollcall_time
        .as_deref()
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc));
    let subscribed = SUBSCRIBED.get(&rollcall.course_id).map(|at| *at);
    let push_lead = PUSH_SEEN
        .get(&rollcall.rollcall_id)
        .map(|at| at.elapsed().as_secs_f64());
    let push_missing = push_lead.is_none()
        && matches!((subscribed, created), (Some(sub), Some(created)) if sub <= created);
    info!(
        course_id = rollcall.course_id,
        rollcall_id = rollcall.rollcall_id,
        kind = rollcall_kind(rollcall),
        poll_delay_secs = created.map(|c| secs(now - c)).unwrap_or_else(|| "?".into()),
        push_lead_secs = push_lead
            .map(|s| format!("{s:.1}"))
            .unwrap_or_else(|| "推送未到".into()),
        subscribed_secs = subscribed
            .map(|s| secs(now - s))
            .unwrap_or_else(|| "未订阅".into()),
        push_missing,
        "JPush 对照：轮询发现签到"
    );
}

fn secs(d: chrono::TimeDelta) -> String {
    format!("{:.1}", d.num_milliseconds() as f64 / 1000.0)
}

fn rollcall_kind(rollcall: &Rollcall) -> String {
    if rollcall.is_number {
        "number".into()
    } else if rollcall.is_radar {
        "radar".into()
    } else {
        rollcall.r#type.clone().unwrap_or_else(|| "?".into())
    }
}

/// 推送里的点名类型（`extras.title`）。数字、二维码、雷达之外的都归 `Other`，
/// 自主点名目前还没见过推送长什么样，也先落在这里。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushKind {
    Number,
    Qrcode,
    Radar,
    Other,
}

impl PushKind {
    fn from_title(title: &str) -> Self {
        match title {
            "NUMBER_ROLLCALL" => Self::Number,
            "QRCODE_ROLLCALL" => Self::Qrcode,
            "RADAR_ROLLCALL" => Self::Radar,
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Qrcode => "qrcode",
            Self::Radar => "radar",
            Self::Other => "other",
        }
    }
}

/// 带签到 id 的推送（测验、作业、资料等推送没有这个字段）。
#[derive(Debug, PartialEq, Eq)]
struct RollcallPush {
    kind: PushKind,
    course_id: Option<i64>,
    rollcall_id: i64,
}

/// 推送正文是三行：包名、AppKey、消息 JSON。
fn push_json(content: &str) -> Option<Value> {
    serde_json::from_str(content.lines().last()?).ok()
}

fn rollcall_push(v: &Value) -> Option<RollcallPush> {
    let extras = v.get("extras")?;
    let rollcall_id = extras.get("acme-rollcall-id")?.as_i64()?;
    let title = extras.get("title").and_then(Value::as_str).unwrap_or("");
    Some(RollcallPush {
        kind: PushKind::from_title(title),
        course_id: extras.get("acme-course-id").and_then(Value::as_i64),
        rollcall_id,
    })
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
            tokio::select! {
                _ = tokio::time::sleep(RESYNC_INTERVAL) => {}
                _ = RESYNC_NOTIFY.notified() => {}
            }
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
    wanted.extend(super::lnt_notice::notice_wanted_courses(&index));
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
    let mut first_connect = true;
    loop {
        let began = Instant::now();
        if let Err(e) = run_once(course_id, &mut first_connect).await {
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

async fn run_once(course_id: i64, first_connect: &mut bool) -> anyhow::Result<()> {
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
    let notice_ready_at = if *first_connect {
        *first_connect = false;
        Some(Instant::now() + INITIAL_BACKLOG_DRAIN)
    } else {
        None
    };
    SUBSCRIBED.insert(course_id, Utc::now());
    let _online = Subscribed(course_id);
    for push in early {
        log_push(course_id, &push, notice_ready_at.is_none());
    }

    loop {
        let push = conn.next_push().await?;
        let allow_notice = notice_ready_at.is_none_or(|t| Instant::now() >= t);
        log_push(course_id, &push, allow_notice);
    }
}

fn log_push(course_id: i64, push: &Push, allow_notice: bool) {
    let json = push_json(&push.content);
    let title = json
        .as_ref()
        .and_then(|v| v.get("extras")?.get("title")?.as_str().map(str::to_string));
    let rollcall = json.as_ref().and_then(rollcall_push);
    let first = rollcall
        .as_ref()
        .is_some_and(|r| first_seen(&PUSH_SEEN, r.rollcall_id));
    let poll_lead = rollcall
        .as_ref()
        .filter(|_| first)
        .and_then(|r| POLL_SEEN.get(&r.rollcall_id))
        .map(|at| format!("{:.1}", at.elapsed().as_secs_f64()));
    info!(
        course_id,
        poll_lead_secs = poll_lead.as_deref().unwrap_or("-"),
        msg_type = push.msg_type,
        msg_id = push.msg_id,
        event = title.as_deref().unwrap_or("?"),
        rollcall_id = rollcall.as_ref().map(|r| r.rollcall_id),
        content = %push.content.lines().last().unwrap_or_default(),
        "JPush 收到推送"
    );

    // 同一场签到只触发一次；二维码签到没法自动完成，不加速。
    if let Some(r) = rollcall.filter(|r| first && r.kind != PushKind::Qrcode) {
        super::time_sign::on_rollcall_push(r.course_id.unwrap_or(course_id), r.rollcall_id, r.kind);
    }

    if allow_notice
        && let Some(v) = json.as_ref()
    {
        super::lnt_notice::dispatch_jpush_notice(course_id, v);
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
    fn rollcall_fields_from_real_push() {
        // 线上原样抓到的雷达点名推送（2026-10-12），无关字段略去。
        let content = "com.wisdomgarden.trpc\n15126da3dc13d1cbe847512b\n{\"extras\":{\"acme-course-id\":105968,\"acme-rollcall-id\":447993,\"body\":\"RADAR_ROLLCALL_COURSE\",\"title\":\"RADAR_ROLLCALL\"},\"message\":\"课程 微积分I-1 正在进行雷达点名\",\"title\":\"雷达点名\"}";
        let v = push_json(content).unwrap();
        assert_eq!(
            rollcall_push(&v),
            Some(RollcallPush {
                kind: PushKind::Radar,
                course_id: Some(105968),
                rollcall_id: 447993,
            })
        );
    }

    #[test]
    fn non_rollcall_push_is_ignored() {
        let content = "com.wisdomgarden.trpc\n15126da3dc13d1cbe847512b\n{\"extras\":{\"acme-course-id\":110564,\"acme-homework-id\":1005426,\"title\":\"HOMEWORK_OPENED\"}}";
        assert_eq!(rollcall_push(&push_json(content).unwrap()), None);
    }

    #[test]
    fn unknown_rollcall_titles_fall_into_other() {
        assert_eq!(PushKind::from_title("NUMBER_ROLLCALL"), PushKind::Number);
        assert_eq!(PushKind::from_title("QRCODE_ROLLCALL"), PushKind::Qrcode);
        assert_eq!(
            PushKind::from_title("SELF_REGISTRATION_ROLLCALL"),
            PushKind::Other
        );
    }
}
