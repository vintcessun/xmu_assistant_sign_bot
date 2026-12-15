//! LNT 课程通知监听与 QQ 群推送（`/notice on` / `/notice off`）。
//!
//! 通知源复用 JPush 课程 tag 长连接（[`super::jpush_watch`]）：
//! - 用户开启 `/notice on` 后，其当前学期的所有 LNT 课程保持长连接监听（不受上课前后十分钟窗口限制）；
//! - 收到该课程的 LNT 推送后，过滤无正文的静默同步帧、参考资料（`material`）开放、作业发布（`HOMEWORK_OPENED` 等）及随堂测试结束等非重要/嘈杂帧，
//!   对保留的通知（测试/随堂测试开始、其它学习活动开始、作业即将截止/结束/催交/打回、讨论区、公告、点名等）按内容与实体语义原子去重；
//!   其中作业截止/结束类通知会按订阅用户实时查询 LNT 作业提交状态，自动过滤掉已提交该作业的用户，
//!   随后在与 `/signtime` 相同的群聊中 `@` 对应用户推送。

use super::super::BuildHelp;
use super::course_index::{CourseIndexInner, current_index, upsert_user};
use super::data::{LNT_NOTICE_DATA, LOGIN_DATA};
use super::timetable::{query_sign_group, query_sign_time};
use crate::abi::client::get_client;
use crate::abi::echo::Echo;
use crate::abi::logic_import::*;
use crate::abi::message::api::SendGroupMessageParams;
use crate::abi::message::{MessageSend, from_str};
use crate::abi::network::BotClient;
use crate::api::xmu_service::lnt::{
    HomeworkSubmissionStatus, get_session_client,
    homework_submission_status::HomeworkSubmissionStatusResponse,
};
use crate::logic::helper::{get_client_from_cache, get_client_or_err, get_client_or_err_for_id};
use anyhow::{Result, anyhow, bail};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};

/// 同一条通知在双 tag、双帧、蓝本课多活动 ID 或跨小时重推时的去重窗口。
/// 线上实测同一作业/活动存在间隔 50 分钟乃至 3.5 小时的重复推送，取 12 小时覆盖同日重推，
/// 同时不影响点名（按独立 `rollcall_id` 区分）与次日的截止提醒。
const DEDUP_TTL: Duration = Duration::from_secs(12 * 60 * 60);
/// 同一条通知需要发往多个不同 QQ 群时的间隔，降低风控概率。
const GROUP_SEND_GAP: Duration = Duration::from_millis(500);
/// 单用户查询作业提交状态的超时上限，避免学校接口抖动阻塞通知投递。
const HOMEWORK_CHECK_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeCmd {
    Status,
    Set(bool),
}

pub fn parse_notice_cmd(text: &str) -> Result<NoticeCmd> {
    let prefix = crate::config::get_command_prefix();
    let rest = text.trim_start();
    let rest = rest.strip_prefix(prefix).unwrap_or(rest);
    let rest = rest.strip_prefix("notice").unwrap_or(rest);
    // 防止其它以 notice 开头的非空格词误匹配为无参查询
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        bail!("参数错误，用法：/notice on 或 /notice off");
    }
    let arg = rest.trim();
    if arg.is_empty() {
        Ok(NoticeCmd::Status)
    } else if arg.eq_ignore_ascii_case("on") {
        Ok(NoticeCmd::Set(true))
    } else if arg.eq_ignore_ascii_case("off") {
        Ok(NoticeCmd::Set(false))
    } else {
        bail!("参数错误，用法：/notice on 或 /notice off")
    }
}

#[handler(msg_type=Message,command="notice",echo_cmd=true,
help_msg=r#"用法:/notice <on|off>
注:开启前请先在目标群使用 /signtime 绑定课表与通知群（可用 /setgroup 切换群）
功能:开启或关闭 LNT 通知监听，开启后在 /signtime 绑定的群聊 @ 你推送 LNT 通知"#)]
pub async fn notice(ctx: Context) -> Result<()> {
    let sender = ctx.message.get_sender();
    let qq = sender.user_id.ok_or(anyhow!("获取用户ID失败"))?;
    let cmd = parse_notice_cmd(ctx.get_message_text())?;

    match cmd {
        NoticeCmd::Status => {
            let enabled = is_notice_enabled(qq);
            let msg = match (enabled, query_sign_group(qq)) {
                (true, Some(group_id)) => format!(
                    "当前 LNT 通知状态：已开启（推送群：{group_id}）\n用法：/notice on 或 /notice off"
                ),
                (true, None) => "当前 LNT 通知状态：已开启（尚未绑定推送群，请先在目标群使用 /signtime）\n用法：/notice on 或 /notice off".to_string(),
                (false, _) => "当前 LNT 通知状态：已关闭\n用法：/notice on 或 /notice off".to_string(),
            };
            ctx.send_message_async(from_str(msg));
        }
        NoticeCmd::Set(true) => {
            let Some(group_id) = query_sign_group(qq).filter(|_| query_sign_time(qq).is_some())
            else {
                bail!("还没有绑定课表与推送群，请先在目标群聊中使用 /signtime");
            };

            // 确保该用户的当前学期 LNT 选课已进入索引，便于 JPush 立即按课程订阅。
            let has_indexed_courses = current_index()
                .await
                .and_then(|idx| idx.courses_of_qq(qq))
                .is_some_and(|c| !c.is_empty());
            if !has_indexed_courses {
                let _client = get_client_or_err(&mut ctx).await?;
                if let Some(login) = LOGIN_DATA.get(&qq) {
                    upsert_user(qq, &login.lnt).await;
                }
            }

            LNT_NOTICE_DATA.insert(qq, Arc::new(true))?;
            super::jpush_watch::request_resync();
            info!(qq, group_id, "用户开启 LNT 通知推送");

            let in_same_group =
                matches!(&*ctx.message, Message::Group(msg) if msg.group_id == group_id);
            let reply = if in_same_group {
                "LNT 通知监听已开启，收到通知将在本群 @ 你推送".to_string()
            } else {
                format!("LNT 通知监听已开启，收到通知将在 /signtime 绑定的群（{group_id}）@ 你推送")
            };
            ctx.send_message_async(from_str(reply));
        }
        NoticeCmd::Set(false) => {
            LNT_NOTICE_DATA.remove(&qq)?;
            super::jpush_watch::request_resync();
            info!(qq, "用户关闭 LNT 通知推送");
            ctx.send_message_async(from_str("LNT 通知监听已关闭"));
        }
    }

    Ok(())
}

pub fn is_notice_enabled(qq: i64) -> bool {
    LNT_NOTICE_DATA.get(&qq).is_some_and(|v| *v)
}

/// 已开启 `/notice on` 且绑定了 `/signtime` 推送群的用户：`(qq, group_id)`。
fn active_notice_subscribers() -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    for entry in &*LNT_NOTICE_DATA {
        if !**entry.value() {
            continue;
        }
        let qq = *entry.key();
        if let Some(group_id) = query_sign_group(qq).filter(|_| query_sign_time(qq).is_some()) {
            out.push((qq, group_id));
        }
    }
    out
}

/// 计算某用户在索引下需要监听的课程集合：优先取 LNT 选课索引；
/// 仅当索引尚未收录该用户时才用课表 `class_code` 兜底，防止多教学班/子课程共用同一 `course_code` 时串入他人课程。
fn resolve_user_courses<'a>(
    index: &CourseIndexInner,
    qq: i64,
    fallback_codes: impl IntoIterator<Item = &'a str>,
) -> Vec<i64> {
    let mut ids = index.courses_of_qq(qq).unwrap_or_default();
    if ids.is_empty() {
        for code in fallback_codes {
            if let Some(id) = index.id_of_class_code(code) {
                ids.push(id);
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

static INITIAL_DIAG_DONE: AtomicBool = AtomicBool::new(false);

/// 供 [`super::jpush_watch`] 调用：所有开启了 `/notice on` 的用户需要常驻监听的 `course_id` 列表。
pub fn notice_wanted_courses(index: &CourseIndexInner) -> Vec<i64> {
    let subscribers = active_notice_subscribers();
    let do_diag = index.user_count() > 0
        && !subscribers.is_empty()
        && !INITIAL_DIAG_DONE.swap(true, Ordering::Relaxed);

    let mut wanted = Vec::new();
    let mut diag_items: Vec<(i64, i64, Vec<(i64, String)>)> = Vec::new();

    for (qq, group_id) in subscribers {
        let timetable = query_sign_time(qq);
        let codes = timetable
            .iter()
            .flat_map(|t| t.times.iter().map(|c| c.class_code.as_str()));
        let user_courses = resolve_user_courses(index, qq, codes);
        if do_diag {
            let named: Vec<(i64, String)> = user_courses
                .iter()
                .map(|&cid| {
                    let name = index
                        .course_name(cid)
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    (cid, name)
                })
                .collect();
            diag_items.push((qq, group_id, named));
        }
        wanted.extend(user_courses);
    }

    if !diag_items.is_empty() {
        tokio::spawn(async move {
            let mut probed = 0usize;
            for (qq, group_id, courses) in diag_items {
                info!(qq, group_id, ?courses, "LNT 通知监听：用户订阅课程快照");
                for (course_id, course_name) in courses {
                    if probed >= 15 {
                        break;
                    }
                    probed += 1;
                    match tokio::time::timeout(
                        HOMEWORK_CHECK_TIMEOUT,
                        fetch_homework_status_for_user(qq, course_id),
                    )
                    .await
                    {
                        Ok(Ok(resp)) => {
                            let total = resp.homework_activities.len();
                            let submitted_ids: Vec<i64> = resp
                                .homework_activities
                                .iter()
                                .filter(|h| h.is_submitted())
                                .map(|h| h.id)
                                .collect();
                            let unsubmitted: Vec<(i64, String)> = resp
                                .homework_activities
                                .iter()
                                .filter(|h| !h.is_submitted())
                                .map(|h| (h.id, h.status_code.clone()))
                                .collect();
                            info!(
                                qq,
                                course_id,
                                %course_name,
                                total,
                                submitted_count = submitted_ids.len(),
                                ?submitted_ids,
                                ?unsubmitted,
                                "LNT 通知监听：启动作业提交状态自检"
                            );
                        }
                        Ok(Err(e)) => warn!(
                            qq,
                            course_id,
                            %course_name,
                            error = ?e,
                            "LNT 通知监听：启动作业提交状态自检失败"
                        ),
                        Err(_) => warn!(
                            qq,
                            course_id,
                            %course_name,
                            "LNT 通知监听：启动作业提交状态自检超时"
                        ),
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        });
    }

    wanted.sort_unstable();
    wanted.dedup();
    wanted
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedNotice {
    pub course_id: i64,
    pub event: String,
    pub rollcall_id: Option<i64>,
    pub classroom_id: Option<i64>,
    pub entity_id: Option<i64>,
    /// 若该通知属于“作业即将截止 / 作业结束 / 作业催交”，记录对应的作业活动 ID，
    /// 供投递阶段按用户过滤已提交作业的订阅者。
    pub homework_deadline_id: Option<i64>,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SemanticBucket {
    /// 同一份作业的截止提醒（合并 `HOMEWORK_EXPIRING*` 与 `ACTIVITY_EXPIRING`）。
    HomeworkExpiring,
    /// 同一场随堂测试（合并 `CLASSROOM_STARTED`、`QUIZ_OPENED` 与逐题 `QUIZ_SUBJECT_OPENED`）。
    ClassroomQuiz,
    /// 其它同一事件 + 同一实体 ID 的重复推送。
    Event(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NoticeDedupKey {
    /// 点名文案不含场次标题，按 `(course_id, rollcall_id)` 去重：拦截同场重帧，放行同课后续新点名。
    Rollcall { course_id: i64, rollcall_id: i64 },
    /// 非点名通知按展示文本去重：即便 LNT 生成了多个不同 `activity_id`（如蓝本课/多章节同步），
    /// 同一门课相同标题与正文在去重窗口内只推一次。
    Content {
        course_id: i64,
        title: String,
        body: String,
    },
    /// 跨事件同实体语义去重：拦截文案略有差异但指代同一事项的成对冗余推送。
    Semantic {
        course_id: i64,
        bucket: SemanticBucket,
        entity_id: i64,
    },
}

impl ParsedNotice {
    pub fn dedup_keys(&self) -> Vec<NoticeDedupKey> {
        if let Some(rollcall_id) = self.rollcall_id.filter(|&id| id > 0) {
            return vec![NoticeDedupKey::Rollcall {
                course_id: self.course_id,
                rollcall_id,
            }];
        }

        let mut keys = vec![NoticeDedupKey::Content {
            course_id: self.course_id,
            title: self.title.clone(),
            body: self.body.clone(),
        }];

        match self.event.as_str() {
            "CLASSROOM_STARTED" | "QUIZ_OPENED" | "QUIZ_SUBJECT_OPENED" => {
                if let Some(cid) = self.classroom_id.or(self.entity_id).filter(|&id| id > 0) {
                    keys.push(NoticeDedupKey::Semantic {
                        course_id: self.course_id,
                        bucket: SemanticBucket::ClassroomQuiz,
                        entity_id: cid,
                    });
                }
            }
            "HOMEWORK_EXPIRING"
            | "HOMEWORK_EXPIRING_TODAY"
            | "HOMEWORK_EXPIRING_WEEK"
            | "ACTIVITY_EXPIRING" => {
                if let Some(id) = self.entity_id.filter(|&id| id > 0) {
                    keys.push(NoticeDedupKey::Semantic {
                        course_id: self.course_id,
                        bucket: SemanticBucket::HomeworkExpiring,
                        entity_id: id,
                    });
                }
            }
            // 公告更新若修改了标题/正文允许重新提示（完全相同文案仍由 Content 键拦截）
            "BULLETIN_UPDATED" | "" => {}
            other => {
                if let Some(id) = self.entity_id.filter(|&id| id > 0) {
                    keys.push(NoticeDedupKey::Semantic {
                        course_id: self.course_id,
                        bucket: SemanticBucket::Event(other.to_string()),
                        entity_id: id,
                    });
                }
            }
        }

        keys
    }
}

const ENTITY_ID_KEYS: &[&str] = &[
    "acme-rollcall-id",
    "acme-homework-id",
    "acme-exam-id",
    "acme-bulletin-id",
    "acme-activity-id",
    "acme-classroom-id",
    "acme-subject-id",
];

fn non_empty_str<'a>(v: Option<&'a Value>) -> Option<&'a str> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn json_i64(v: Option<&Value>) -> Option<i64> {
    v.and_then(|val| {
        val.as_i64()
            .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    })
}

/// 判断一条通知是否属于需要按个人提交状态过滤的“作业截止/结束/催交”通知。
///
/// 注意：不包含 `INTER_SCORE_EXPIRING` / `INTER_SCORE_ENDED` / `HOMEWORK_REVIEW_STARTED`（互评提醒，
/// 已提交本人作业的学生仍需参与互评），也不包含 `HOMEWORK_REDO`（打回重做）。
fn is_homework_deadline_notice(
    event: &str,
    extras_body: &str,
    activity_type: &str,
    title: &str,
    body: &str,
) -> bool {
    matches!(
        event,
        "HOMEWORK_EXPIRING"
            | "HOMEWORK_EXPIRING_TODAY"
            | "HOMEWORK_EXPIRING_WEEK"
            | "HOMEWORK_ENDED"
            | "COURSE_HOMEWORK_REMIND"
    ) || (event == "ACTIVITY_EXPIRING"
        && (activity_type == "homework"
            || extras_body.starts_with("ACTIVITY_EXPIRING_HOMEWORK")
            || body.contains("的作业 ")))
        || matches!(
            title,
            "作业提交即将截止" | "作业即将截止" | "作业已截止" | "作业截止"
        )
}

/// 判断一条有正文的 LNT 推送是否需要 `@` 提醒用户。
///
/// 保留所有测试开始（随堂测试/在线测试）、非材料与非作业发布类的学习活动开始（课堂互动、问卷、实验、讨论、直播、外链任务等）、
/// 作业即将截止/催交/打回重做、公告与点名；仅精准过滤：
/// - 参考资料/材料开放（`acme-activity-type == "material"` / `ACTIVITY_OPENED_MATERIAL` / `"参考资料 ... 已开始"`）；
/// - 作业发布/开始（`HOMEWORK_OPENED`、`HOMEWORK_OPENING`、`ACTIVITY_OPENED` + `homework`、`title == "作业发布"`，老师批量开作业时极易刷屏，仅保留截止提醒等关键节点）；
/// - 随堂测试/课堂反馈的事后关闭帧（`QUIZ_SUBJECT_CLOSED` 逐题结束刷屏、`QUIZ_CLOSED`、`CLASSROOM_FINISHED`、`FEEDBACK_FINISHED`）；
/// - 讨论区普通点赞/回帖与教师侧提交回执（`TOPIC_LIKE`、`TOPIC_REPLIED*`、`HOMEWORK_SUBMITTED`、`EXAM_SUBMISSION_INFO`）。
fn should_notify(
    event: &str,
    extras_body: &str,
    activity_type: &str,
    title: &str,
    body: &str,
) -> bool {
    // 精准过滤“参考资料/材料开始”类推送
    if activity_type == "material" || extras_body == "ACTIVITY_OPENED_MATERIAL" {
        return false;
    }
    if title == "学习活动发布" && body.contains("参考资料 ") {
        return false;
    }

    // 过滤“作业发布/作业开始”推送（保留 HOMEWORK_EXPIRING* / 催交 / 打回重做 / 互评等）
    if matches!(event, "HOMEWORK_OPENED" | "HOMEWORK_OPENING")
        || (event == "ACTIVITY_OPENED" && activity_type == "homework")
        || title == "作业发布"
    {
        return false;
    }

    if matches!(
        event,
        "QUIZ_SUBJECT_CLOSED"
            | "QUIZ_CLOSED"
            | "CLASSROOM_FINISHED"
            | "FEEDBACK_FINISHED"
            | "TOPIC_LIKE"
            | "TOPIC_REPLIED"
            | "TOPIC_REPLIED_COMMENT"
            | "HOMEWORK_SUBMITTED"
            | "EXAM_SUBMISSION_INFO"
    ) {
        return false;
    }

    true
}

/// 从 JPush 推送 JSON 解析出需要展示给用户的 LNT 通知。
/// 若正文为空（如静默角标同步帧）或属于参考资料开始等无需打扰的推送，返回 `None`。
pub fn parse_lnt_notice(fallback_course_id: i64, v: &Value) -> Option<ParsedNotice> {
    let extras = v.get("extras");
    let m_content = v.get("m_content");

    let body = non_empty_str(v.get("message"))
        .or_else(|| non_empty_str(m_content.and_then(|m| m.get("n_content"))))?
        .to_string();

    let title = non_empty_str(v.get("title"))
        .or_else(|| non_empty_str(m_content.and_then(|m| m.get("n_title"))))
        .unwrap_or("课程通知")
        .to_string();

    let event = extras
        .and_then(|e| non_empty_str(e.get("title")))
        .unwrap_or("")
        .to_string();

    let extras_body = extras
        .and_then(|e| non_empty_str(e.get("body")))
        .unwrap_or("");

    let activity_type = extras
        .and_then(|e| non_empty_str(e.get("acme-activity-type")))
        .unwrap_or("");

    let course_id = extras
        .and_then(|e| json_i64(e.get("acme-course-id")))
        .unwrap_or(fallback_course_id);

    if !should_notify(&event, extras_body, activity_type, &title, &body) {
        debug!(
            course_id,
            event,
            activity_type,
            title,
            "跳过参考资料或非重要 LNT 通知"
        );
        return None;
    }

    let rollcall_id = extras.and_then(|e| json_i64(e.get("acme-rollcall-id")));
    let classroom_id = extras.and_then(|e| json_i64(e.get("acme-classroom-id")));
    let entity_id = extras.and_then(|e| {
        ENTITY_ID_KEYS
            .iter()
            .find_map(|k| json_i64(e.get(*k)).filter(|&id| id > 0))
    });
    let homework_deadline_id =
        is_homework_deadline_notice(&event, extras_body, activity_type, &title, &body)
            .then(|| {
                extras.and_then(|e| {
                    json_i64(e.get("acme-homework-id"))
                        .filter(|&id| id > 0)
                        .or_else(|| json_i64(e.get("acme-activity-id")).filter(|&id| id > 0))
                })
            })
            .flatten();

    Some(ParsedNotice {
        course_id,
        event,
        rollcall_id,
        classroom_id,
        entity_id,
        homework_deadline_id,
        title,
        body,
    })
}

/// 组装发到群里的文本正文（不含前导 `@` 段）。
/// 当正文未包含课程名（例如随堂测试单题推送）且索引已知课程名时，自动在标题旁补上课程名。
pub fn format_notice_text(parsed: &ParsedNotice, course_name: Option<&str>) -> String {
    match course_name
        .map(str::trim)
        .filter(|name| !name.is_empty() && !parsed.body.contains(*name))
    {
        Some(name) => format!("LNT通知【{}】（{}）\n{}", parsed.title, name, parsed.body),
        None => format!("LNT通知【{}】\n{}", parsed.title, parsed.body),
    }
}

pub struct NoticeDeduplicator {
    seen: Mutex<HashMap<NoticeDedupKey, Instant>>,
    ttl: Duration,
}

impl NoticeDeduplicator {
    pub fn new(ttl: Duration) -> Self {
        Self {
            seen: Mutex::new(HashMap::new()),
            ttl,
        }
    }

    /// 原子检查并写入一组去重键：任一去重键仍在窗口内即判定为重复并返回 `false`；
    /// 全部未命中（或均已过期）时一次性标记所有键并返回 `true`。
    pub fn check_and_mark(&self, keys: &[NoticeDedupKey], now: Instant) -> bool {
        if keys.is_empty() {
            return true;
        }
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if seen.len() > 4096 {
            seen.retain(|_, at| now.saturating_duration_since(*at) < self.ttl);
        }
        if keys.iter().any(|k| {
            seen.get(k)
                .is_some_and(|at| now.saturating_duration_since(*at) < self.ttl)
        }) {
            return false;
        }
        for k in keys {
            seen.insert(k.clone(), now);
        }
        true
    }
}

static NOTICE_DEDUP: LazyLock<NoticeDeduplicator> =
    LazyLock::new(|| NoticeDeduplicator::new(DEDUP_TTL));

/// 按 `group_id -> [qq]` 聚合本门课需要通知的订阅用户。
fn group_recipients_for_course<'a>(
    course_id: i64,
    index: &CourseIndexInner,
    subscribers: impl IntoIterator<Item = (i64, i64, Vec<&'a str>)>,
) -> BTreeMap<i64, Vec<i64>> {
    let mut by_group: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    for (qq, group_id, fallback_codes) in subscribers {
        let courses = resolve_user_courses(index, qq, fallback_codes);
        if courses.binary_search(&course_id).is_ok() {
            by_group.entry(group_id).or_default().push(qq);
        }
    }
    for qqs in by_group.values_mut() {
        qqs.sort_unstable();
        qqs.dedup();
    }
    by_group
}

/// 按“用户是否已提交”过滤群推送名单，剔除已提交用户并移除过滤后为空的群。
fn filter_submitted_recipients(
    mut by_group: BTreeMap<i64, Vec<i64>>,
    mut is_submitted: impl FnMut(i64) -> bool,
) -> BTreeMap<i64, Vec<i64>> {
    for qqs in by_group.values_mut() {
        qqs.retain(|&qq| !is_submitted(qq));
    }
    by_group.retain(|_, qqs| !qqs.is_empty());
    by_group
}

async fn fetch_homework_status_for_user(
    qq: i64,
    course_id: i64,
) -> Result<HomeworkSubmissionStatusResponse> {
    let fast_client = get_client_from_cache(qq).or_else(|| {
        LOGIN_DATA
            .get(&qq)
            .map(|entry| get_session_client(&entry.lnt))
    });
    if let Some(client) = fast_client {
        match HomeworkSubmissionStatus::get_from_client(&client, course_id).await {
            Ok(resp) => return Ok(resp),
            Err(e) => {
                if crate::api::network::api_status_of(&e).is_some_and(|st| {
                    matches!(
                        st.status,
                        reqwest::StatusCode::FORBIDDEN
                            | reqwest::StatusCode::NOT_FOUND
                            | reqwest::StatusCode::GONE
                    )
                }) {
                    return Err(e);
                }
                debug!(
                    qq,
                    course_id,
                    error = ?e,
                    "缓存会话查询作业提交状态失败，尝试恢复会话后重试"
                );
            }
        }
    }

    let client = get_client_or_err_for_id(qq).await?;
    HomeworkSubmissionStatus::get_from_client(&client, course_id).await
}

/// 判断用户是否已提交指定作业；查询超时或接口异常时按“未提交”（`false`，fail-open）处理，避免误吞真正的截止提醒。
async fn has_user_submitted_homework(qq: i64, course_id: i64, homework_id: i64) -> bool {
    match tokio::time::timeout(
        HOMEWORK_CHECK_TIMEOUT,
        fetch_homework_status_for_user(qq, course_id),
    )
    .await
    {
        Ok(Ok(resp)) => {
            let submitted = resp.is_homework_submitted(homework_id);
            if submitted {
                info!(
                    qq,
                    course_id,
                    homework_id,
                    "用户已提交该作业，跳过作业截止/结束通知"
                );
            }
            submitted
        }
        Ok(Err(e)) => {
            warn!(
                qq,
                course_id,
                homework_id,
                error = ?e,
                "查询用户作业提交状态失败，降级保留截止通知"
            );
            false
        }
        Err(_) => {
            warn!(
                qq,
                course_id,
                homework_id,
                "查询用户作业提交状态超时，降级保留截止通知"
            );
            false
        }
    }
}

/// 由 [`super::jpush_watch`] 在收到推送时调用：若本课有开启 `/notice on` 的用户则异步推送到对应群。
pub fn dispatch_jpush_notice(course_id: i64, json: &Value) {
    let Some(parsed) = parse_lnt_notice(course_id, json) else {
        return;
    };
    tokio::spawn(async move {
        deliver_notice(parsed).await;
    });
}

async fn deliver_notice(parsed: ParsedNotice) {
    let subscribers = active_notice_subscribers();
    if subscribers.is_empty() {
        return;
    }
    let Some(index) = current_index().await else {
        return;
    };

    let timetables: Vec<(i64, i64, Option<Arc<crate::api::xmu_service::jw::ScheduleCourseTime>>)> =
        subscribers
            .into_iter()
            .map(|(qq, group_id)| (qq, group_id, query_sign_time(qq)))
            .collect();
    let sub_refs = timetables.iter().map(|(qq, group_id, tt)| {
        let codes: Vec<&str> = tt
            .iter()
            .flat_map(|t| t.times.iter().map(|c| c.class_code.as_str()))
            .collect();
        (*qq, *group_id, codes)
    });

    let mut by_group = group_recipients_for_course(parsed.course_id, &index, sub_refs);
    if by_group.is_empty() {
        return;
    }

    if !NOTICE_DEDUP.check_and_mark(&parsed.dedup_keys(), Instant::now()) {
        debug!(
            course_id = parsed.course_id,
            event = %parsed.event,
            title = %parsed.title,
            "拦截重复 LNT 通知"
        );
        return;
    }

    if let Some(homework_id) = parsed.homework_deadline_id {
        let mut unique_qqs: Vec<i64> = by_group.values().flatten().copied().collect();
        unique_qqs.sort_unstable();
        unique_qqs.dedup();

        let checks = unique_qqs.into_iter().map(|qq| async move {
            let submitted = has_user_submitted_homework(qq, parsed.course_id, homework_id).await;
            (qq, submitted)
        });
        let submitted_map: HashMap<i64, bool> =
            futures::future::join_all(checks).await.into_iter().collect();

        by_group = filter_submitted_recipients(by_group, |qq| {
            submitted_map.get(&qq).copied().unwrap_or(false)
        });
        if by_group.is_empty() {
            info!(
                course_id = parsed.course_id,
                homework_id,
                event = %parsed.event,
                title = %parsed.title,
                "本课所有订阅用户均已提交该作业，跳过作业截止/结束通知"
            );
            return;
        }
    }

    let course_name = index.course_name(parsed.course_id);
    let text = format_notice_text(&parsed, course_name.as_deref());
    let client = get_client();
    let total_groups = by_group.len();

    for (idx, (group_id, qqs)) in by_group.into_iter().enumerate() {
        let mut builder = MessageSend::new_message();
        for &qq in &qqs {
            builder = builder.at(qq.to_string());
        }
        let message = Arc::new(builder.text(text.clone()).build());
        let params = SendGroupMessageParams { group_id, message };

        match client.call_api(&params, Echo::new()).await {
            Ok(echo) => match echo.wait_echo().await {
                Ok(_) => info!(
                    course_id = parsed.course_id,
                    group_id,
                    ?qqs,
                    event = %parsed.event,
                    title = %parsed.title,
                    "LNT 通知已推送到 QQ 群"
                ),
                Err(e) => error!(
                    course_id = parsed.course_id,
                    group_id,
                    ?qqs,
                    error = ?e,
                    "LNT 通知推送等待回执失败"
                ),
            },
            Err(e) => error!(
                course_id = parsed.course_id,
                group_id,
                ?qqs,
                error = ?e,
                "LNT 通知推送调用失败"
            ),
        }

        if idx + 1 < total_groups {
            tokio::time::sleep(GROUP_SEND_GAP).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_notice_command_variants() {
        let p = crate::config::get_command_prefix();
        assert_eq!(parse_notice_cmd(&format!("{p}notice")).unwrap(), NoticeCmd::Status);
        assert_eq!(parse_notice_cmd(&format!("{p}notice   ")).unwrap(), NoticeCmd::Status);
        assert_eq!(
            parse_notice_cmd(&format!("{p}notice on")).unwrap(),
            NoticeCmd::Set(true)
        );
        assert_eq!(
            parse_notice_cmd(&format!("{p}notice ON")).unwrap(),
            NoticeCmd::Set(true)
        );
        assert_eq!(
            parse_notice_cmd(&format!("{p}notice off")).unwrap(),
            NoticeCmd::Set(false)
        );
        assert_eq!(
            parse_notice_cmd(&format!("{p}notice Off")).unwrap(),
            NoticeCmd::Set(false)
        );
        assert!(parse_notice_cmd(&format!("{p}notice toggle")).is_err());
        assert!(parse_notice_cmd(&format!("{p}noticeboard")).is_err());
    }

    #[test]
    fn parses_homework_expiring_and_skips_homework_opened_and_silent_push() {
        // 作业即将截止（HOMEWORK_EXPIRING_TODAY）仍正常推送
        let hw_expiring_today: Value = serde_json::from_str(
            r#"{"extras":{"acme-course-id":111794,"acme-homework-id":1052058,"body":"HOMEWORK_EXPIRING_TODAY_WITH_TITLE","title":"HOMEWORK_EXPIRING_TODAY"},"message":"课程 软件工程导论 的作业 等价类划分方法作业 提交即将于 2026-12-10 23:59 截止","title":"作业提交即将截止"}"#,
        )
        .unwrap();
        let parsed = parse_lnt_notice(0, &hw_expiring_today).unwrap();
        assert_eq!(parsed.course_id, 111794);
        assert_eq!(parsed.event, "HOMEWORK_EXPIRING_TODAY");
        assert_eq!(parsed.entity_id, Some(1052058));
        assert_eq!(parsed.title, "作业提交即将截止");
        assert_eq!(
            format_notice_text(&parsed, Some("软件工程导论")),
            "LNT通知【作业提交即将截止】\n课程 软件工程导论 的作业 等价类划分方法作业 提交即将于 2026-12-10 23:59 截止"
        );

        // 作业发布/开始（HOMEWORK_OPENED / HOMEWORK_OPENING / ACTIVITY_OPENED+homework）过滤不推
        let hw_opened: Value = serde_json::from_str(
            r#"{"extras":{"acme-course-id":111794,"acme-homework-id":1010799,"body":"HOMEWORK_OPENED_WITH_TITLE","title":"HOMEWORK_OPENED"},"message":"课程 软件工程导论 的作业 需求建模2 已开始","title":"作业发布"}"#,
        )
        .unwrap();
        assert_eq!(parse_lnt_notice(111794, &hw_opened), None);

        let hw_activity_opened: Value = serde_json::json!({
            "extras": {
                "acme-activity-id": 2001,
                "acme-activity-type": "homework",
                "acme-course-id": 111788,
                "title": "ACTIVITY_OPENED"
            },
            "message": "课程 面向对象分析与设计 的作业 课堂作业 已开始",
            "title": "学习活动发布"
        });
        assert_eq!(parse_lnt_notice(111788, &hw_activity_opened), None);

        // 线上抓到的静默同步帧：message 为空串且无 m_content，应跳过不推群。
        let silent_expiring: Value = serde_json::from_str(
            r#"{"extras":{"acme-activity-id":1052025,"acme-activity-type":"homework","acme-course-id":113252,"title":"HOMEWORK_EXPIRING"},"message":"","title":"作业提交即将截止"}"#,
        )
        .unwrap();
        assert_eq!(parse_lnt_notice(113252, &silent_expiring), None);
    }

    #[test]
    fn filters_only_material_and_homework_opened_while_keeping_quizzes_exams_and_activities() {
        // 线上实测：参考资料开始（ACTIVITY_OPENED + material，如 OOAD「5. 面向对象设计」、嵌入式系统「实验PPT」）过滤不推
        let material_opened: Value = serde_json::from_str(
            r#"{"extras":{"acme-activity-id":1015290,"acme-activity-type":"material","acme-course-id":111788,"body":"ACTIVITY_OPENED_MATERIAL","title":"ACTIVITY_OPENED"},"message":"课程 面向对象分析与设计 参考资料 5. 面向对象设计 已开始","title":"学习活动发布"}"#,
        )
        .unwrap();
        assert_eq!(parse_lnt_notice(111788, &material_opened), None);

        // OOAD 随堂测试开始（classroom 活动 -> QUIZ_OPENED）必须正常推送，并自动补上课程名
        let ooad_quiz_opened: Value = serde_json::from_str(
            r#"{"extras":{"acme-classroom-id":21702,"acme-course-id":111788,"acme-subject-id":0,"acme-subject-sort":1,"body":"QUIZ_OPENED_WITH_TITLE","title":"QUIZ_OPENED"},"message":"随堂测试 2026-12-8随堂测试 答题开始","title":"随堂测试答题开始"}"#,
        )
        .unwrap();
        let parsed_quiz = parse_lnt_notice(111788, &ooad_quiz_opened).unwrap();
        assert_eq!(
            format_notice_text(&parsed_quiz, Some("面向对象分析与设计")),
            "LNT通知【随堂测试答题开始】（面向对象分析与设计）\n随堂测试 2026-12-8随堂测试 答题开始"
        );

        // 在线测试即将开放与正式开始（EXAM_WILL_START / EXAM_SUBMIT_STARTED）必须正常推送
        let exam_started: Value = serde_json::from_str(
            r#"{"extras":{"acme-course-id":103832,"acme-exam-id":48084,"body":"EXAM_SUBMIT_STARTED_BODY","title":"EXAM_SUBMIT_STARTED"},"message":"课程 大学物理A（下） 的测试 小测2 已于 2026-12-08 10:10 开始","title":"测试开放答题"}"#,
        )
        .unwrap();
        assert!(parse_lnt_notice(103832, &exam_started).is_some());

        // 非材料、非作业发布类的其它学习活动开始（ACTIVITY_OPENED：问卷、虚拟实验、课堂互动、直播、外链实验、讨论等）必须正常推送
        for act_type in [
            "questionnaire",
            "virtual_experiment",
            "interaction",
            "classroom",
            "forum",
            "web_link",
            "online_video",
            "tencent_meeting",
        ] {
            let v: Value = serde_json::json!({
                "extras": {
                    "acme-activity-id": 2001,
                    "acme-activity-type": act_type,
                    "acme-course-id": 111788,
                    "title": "ACTIVITY_OPENED"
                },
                "message": format!("课程 面向对象分析与设计 活动 {act_type} 已开始"),
                "title": "学习活动发布"
            });
            assert!(
                parse_lnt_notice(111788, &v).is_some(),
                "activity_type={act_type} 应当推送"
            );
        }

        // 随堂测试单题答题结束 / 整场答题结束 过滤不刷屏
        let quiz_subject_closed: Value = serde_json::from_str(
            r#"{"extras":{"acme-classroom-id":21771,"acme-course-id":105143,"acme-subject-id":2346588,"acme-subject-sort":1,"title":"QUIZ_SUBJECT_CLOSED"},"message":"随堂测试 第13讲随堂测试 第1题答题结束","title":"随堂测试答题结束"}"#,
        )
        .unwrap();
        assert_eq!(parse_lnt_notice(105143, &quiz_subject_closed), None);

        let quiz_closed: Value = serde_json::from_str(
            r#"{"extras":{"acme-classroom-id":21702,"acme-course-id":111788,"acme-subject-id":0,"acme-subject-sort":1,"title":"QUIZ_CLOSED"},"message":"随堂测试 2026-12-8随堂测试 答题结束","title":"随堂测试答题结束"}"#,
        )
        .unwrap();
        assert_eq!(parse_lnt_notice(111788, &quiz_closed), None);

        // 老师新建讨论区活动（DISCUSSION_CREATE）保留推送
        let discussion_create: Value = serde_json::from_str(
            r#"{"extras":{"acme-activity-id":1055286,"acme-activity-type":"forum","acme-course-id":112499,"body":"DISCUSSION_CREATE_BODY","title":"DISCUSSION_CREATE"},"message":"课程 习近平新时代中国特色社会主义思想概论 的讨论区 绿色转型 已开始","title":"讨论区发布"}"#,
        )
        .unwrap();
        assert!(parse_lnt_notice(112499, &discussion_create).is_some());
    }

    #[test]
    fn enriches_course_name_when_missing_from_body() {
        let quiz_push: Value = serde_json::from_str(
            r#"{"extras":{"acme-classroom-id":21771,"acme-course-id":105143,"acme-subject-id":2346591,"title":"QUIZ_SUBJECT_OPENED"},"message":"随堂测试 第13讲随堂测试 第2题答题开始","title":"随堂测试答题开始"}"#,
        )
        .unwrap();
        let parsed = parse_lnt_notice(105143, &quiz_push).unwrap();
        assert_eq!(parsed.classroom_id, Some(21771));
        assert_eq!(
            format_notice_text(&parsed, Some("数据结构")),
            "LNT通知【随堂测试答题开始】（数据结构）\n随堂测试 第13讲随堂测试 第2题答题开始"
        );
    }

    #[test]
    fn deduplicates_dual_tag_frames_but_allows_distinct_rollcalls() {
        let dedup = NoticeDeduplicator::new(Duration::from_secs(600));
        let t0 = Instant::now();

        let rc1: Value = serde_json::from_str(
            r#"{"extras":{"acme-course-id":106988,"acme-rollcall-id":532533,"title":"NUMBER_ROLLCALL"},"message":"课程 微积分I-1 正在进行数字点名","title":"数字点名"}"#,
        )
        .unwrap();
        let rc2: Value = serde_json::from_str(
            r#"{"extras":{"acme-course-id":106988,"acme-rollcall-id":532623,"title":"NUMBER_ROLLCALL"},"message":"课程 微积分I-1 正在进行数字点名","title":"数字点名"}"#,
        )
        .unwrap();

        let p1 = parse_lnt_notice(106988, &rc1).unwrap();
        let p2 = parse_lnt_notice(106988, &rc2).unwrap();

        assert!(dedup.check_and_mark(&p1.dedup_keys(), t0));
        // 同一场点名的重复推送帧被拦截
        assert!(!dedup.check_and_mark(&p1.dedup_keys(), t0 + Duration::from_secs(1)));
        // 同一门课几分钟后的下一场点名（rollcall_id 不同）正常放行
        assert!(dedup.check_and_mark(&p2.dedup_keys(), t0 + Duration::from_secs(120)));
        // 超过 TTL 后允许再次通过
        assert!(dedup.check_and_mark(&p1.dedup_keys(), t0 + Duration::from_secs(601)));
    }

    #[test]
    fn deduplicates_same_text_with_distinct_ids_and_paired_semantic_events() {
        let dedup = NoticeDeduplicator::new(DEDUP_TTL);
        let t0 = Instant::now();

        // 场景 1：蓝本课/多章节同步产生不同 entity_id，但标题与正文完全一致，只推一次
        let exam_a: Value = serde_json::from_str(
            r#"{"extras":{"acme-course-id":112832,"acme-exam-id":48001,"title":"EXAM_WILL_START"},"message":"课程 嵌入式系统 的测试 期中测试 即将开放答题","title":"测试即将开放答题"}"#,
        )
        .unwrap();
        let exam_b: Value = serde_json::from_str(
            r#"{"extras":{"acme-course-id":112832,"acme-exam-id":48002,"title":"EXAM_WILL_START"},"message":"课程 嵌入式系统 的测试 期中测试 即将开放答题","title":"测试即将开放答题"}"#,
        )
        .unwrap();
        let pa = parse_lnt_notice(112832, &exam_a).unwrap();
        let pb = parse_lnt_notice(112832, &exam_b).unwrap();
        assert!(dedup.check_and_mark(&pa.dedup_keys(), t0));
        assert!(!dedup.check_and_mark(&pb.dedup_keys(), t0 + Duration::from_millis(80)));
        // 3.5 小时后的重推同样在 12 小时窗口内被拦截
        assert!(!dedup.check_and_mark(&pa.dedup_keys(), t0 + Duration::from_secs(3 * 3600 + 37 * 60)));

        // 场景 2：同一份作业同时收到 HOMEWORK_EXPIRING_TODAY 与 ACTIVITY_EXPIRING（文案略不同，ID 相同）
        let exp_today: Value = serde_json::from_str(
            r#"{"extras":{"acme-course-id":104450,"acme-homework-id":1057596,"title":"HOMEWORK_EXPIRING_TODAY"},"message":"课程 离散数学 的作业 课堂练习 提交即将于 2026-12-08 11:52 截止","title":"作业提交即将截止"}"#,
        )
        .unwrap();
        let exp_act: Value = serde_json::from_str(
            r#"{"extras":{"acme-activity-id":1057596,"acme-activity-type":"homework","acme-course-id":104450,"title":"ACTIVITY_EXPIRING"},"message":"课程 离散数学 的作业 课堂练习 即将截止","title":"学习活动即将截止"}"#,
        )
        .unwrap();
        let pe1 = parse_lnt_notice(104450, &exp_today).unwrap();
        let pe2 = parse_lnt_notice(104450, &exp_act).unwrap();
        assert!(dedup.check_and_mark(&pe1.dedup_keys(), t0));
        assert!(!dedup.check_and_mark(&pe2.dedup_keys(), t0 + Duration::from_millis(300)));

        // 场景 3：同一场随堂测试连续触发 CLASSROOM_STARTED -> QUIZ_OPENED -> 多道题 QUIZ_SUBJECT_OPENED，只提醒一次
        let cls_started: Value = serde_json::from_str(
            r#"{"extras":{"acme-classroom-id":21771,"acme-course-id":105143,"title":"CLASSROOM_STARTED"},"message":"课程 数据结构 的随堂测试已经开启","title":"随堂测试已开启"}"#,
        )
        .unwrap();
        let quiz_opened: Value = serde_json::from_str(
            r#"{"extras":{"acme-classroom-id":21771,"acme-course-id":105143,"acme-subject-id":2346588,"acme-subject-sort":1,"title":"QUIZ_OPENED"},"message":"随堂测试 第13讲随堂测试 答题开始","title":"随堂测试答题开始"}"#,
        )
        .unwrap();
        let quiz_q2: Value = serde_json::from_str(
            r#"{"extras":{"acme-classroom-id":21771,"acme-course-id":105143,"acme-subject-id":2346591,"acme-subject-sort":2,"title":"QUIZ_SUBJECT_OPENED"},"message":"随堂测试 第13讲随堂测试 第2题答题开始","title":"随堂测试答题开始"}"#,
        )
        .unwrap();
        let pc = parse_lnt_notice(105143, &cls_started).unwrap();
        let pq1 = parse_lnt_notice(105143, &quiz_opened).unwrap();
        let pq2 = parse_lnt_notice(105143, &quiz_q2).unwrap();
        assert!(dedup.check_and_mark(&pc.dedup_keys(), t0));
        assert!(!dedup.check_and_mark(&pq1.dedup_keys(), t0 + Duration::from_millis(170)));
        assert!(!dedup.check_and_mark(&pq2.dedup_keys(), t0 + Duration::from_secs(120)));
    }

    #[test]
    fn groups_classmates_into_their_signtime_groups() {
        let index = CourseIndexInner::new();
        index.set_user(1001, vec![(111797, Arc::from("CODE-SE"))]);
        index.set_user(1002, vec![(111797, Arc::from("CODE-SE"))]);
        index.set_user(1003, vec![(999999, Arc::from("CODE-OTHER"))]);

        // 1004 尚未进选课索引，但课表里有同班级的 class_code
        let subs = vec![
            (1002, 50001, vec![]),
            (1001, 50001, vec![]),
            (1003, 50001, vec![]),
            (1004, 50002, vec!["CODE-SE"]),
        ];

        let grouped = group_recipients_for_course(111797, &index, subs);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped.get(&50001), Some(&vec![1001, 1002]));
        assert_eq!(grouped.get(&50002), Some(&vec![1004]));
    }

    #[test]
    fn identifies_homework_deadline_notices_and_preserves_peer_review_and_exams() {
        // 1. HOMEWORK_EXPIRING_TODAY（带 acme-homework-id）
        let hw_expiring_today: Value = serde_json::from_str(
            r#"{"extras":{"acme-course-id":111794,"acme-homework-id":1052058,"body":"HOMEWORK_EXPIRING_TODAY_WITH_TITLE","title":"HOMEWORK_EXPIRING_TODAY"},"message":"课程 软件工程导论 的作业 等价类划分方法作业 提交即将于 2026-12-10 23:59 截止","title":"作业提交即将截止"}"#,
        )
        .unwrap();
        assert_eq!(
            parse_lnt_notice(111794, &hw_expiring_today)
                .unwrap()
                .homework_deadline_id,
            Some(1052058)
        );

        // 2. 线上实抓：ACTIVITY_EXPIRING + acme-activity-type="homework"（ID 在 acme-activity-id）
        let act_expiring_hw: Value = serde_json::from_str(
            r#"{"extras":{"acme-activity-id":1052532,"acme-activity-type":"homework","acme-course-id":112826,"body":"ACTIVITY_EXPIRING_HOMEWORK","title":"ACTIVITY_EXPIRING"},"message":"课程 实用操作系统 的作业 20261203 即将截止","title":"学习活动即将截止"}"#,
        )
        .unwrap();
        assert_eq!(
            parse_lnt_notice(112826, &act_expiring_hw)
                .unwrap()
                .homework_deadline_id,
            Some(1052532)
        );

        // 3. HOMEWORK_ENDED / COURSE_HOMEWORK_REMIND 也提取作业 ID 以过滤已交用户
        let hw_ended: Value = serde_json::json!({
            "extras": {
                "acme-course-id": 111794,
                "acme-homework-id": "1052058",
                "title": "HOMEWORK_ENDED"
            },
            "message": "课程 软件工程导论 的作业 等价类划分方法作业 已截止",
            "title": "作业已截止"
        });
        assert_eq!(
            parse_lnt_notice(111794, &hw_ended)
                .unwrap()
                .homework_deadline_id,
            Some(1052058)
        );

        // 4. 作业互评截止（INTER_SCORE_EXPIRING）与打回重做（HOMEWORK_REDO）不能因为交过本人作业而过滤
        let peer_review_expiring: Value = serde_json::json!({
            "extras": {
                "acme-course-id": 111794,
                "acme-homework-id": 1052058,
                "title": "INTER_SCORE_EXPIRING"
            },
            "message": "课程 软件工程导论 的作业互评即将截止",
            "title": "作业互评即将截止"
        });
        assert_eq!(
            parse_lnt_notice(111794, &peer_review_expiring)
                .unwrap()
                .homework_deadline_id,
            None
        );

        let hw_redo: Value = serde_json::json!({
            "extras": {
                "acme-course-id": 111794,
                "acme-homework-id": 1052058,
                "title": "HOMEWORK_REDO"
            },
            "message": "课程 软件工程导论 的作业被要求打回重做",
            "title": "作业打回重做"
        });
        assert_eq!(
            parse_lnt_notice(111794, &hw_redo)
                .unwrap()
                .homework_deadline_id,
            None
        );

        // 5. 在线测试截止（EXAM_EXPIRING）或问卷活动截止（ACTIVITY_EXPIRING + questionnaire）不走作业过滤
        let exam_expiring: Value = serde_json::json!({
            "extras": {
                "acme-course-id": 103832,
                "acme-exam-id": 48084,
                "title": "EXAM_EXPIRING"
            },
            "message": "课程 大学物理A（下） 的测试 小测2 即将截止",
            "title": "测试即将截止"
        });
        assert_eq!(
            parse_lnt_notice(103832, &exam_expiring)
                .unwrap()
                .homework_deadline_id,
            None
        );

        let questionnaire_expiring: Value = serde_json::json!({
            "extras": {
                "acme-activity-id": 9001,
                "acme-activity-type": "questionnaire",
                "acme-course-id": 111788,
                "title": "ACTIVITY_EXPIRING"
            },
            "message": "课程 面向对象分析与设计 的问卷 课程反馈 即将截止",
            "title": "学习活动即将截止"
        });
        assert_eq!(
            parse_lnt_notice(111788, &questionnaire_expiring)
                .unwrap()
                .homework_deadline_id,
            None
        );
    }

    #[test]
    fn filters_out_submitted_users_and_drops_empty_groups() {
        let mut by_group = BTreeMap::new();
        // 群 50001 里 1001 已交、1002 未交 -> 只保留 @1002
        by_group.insert(50001, vec![1001, 1002]);
        // 群 50002 里 1003 已交 -> 整群跳过不发
        by_group.insert(50002, vec![1003]);

        let filtered = filter_submitted_recipients(by_group, |qq| matches!(qq, 1001 | 1003));
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered.get(&50001), Some(&vec![1002]));
        assert!(!filtered.contains_key(&50002));
    }

    #[test]
    fn does_not_pollute_indexed_user_with_colliding_class_code() {
        let index = CourseIndexInner::new();
        // 两个不同 LNT 课程共用了同一教务 class_code，后写入的 112826 覆盖了 by_code
        index.set_user(2001, vec![(112823, Arc::from("SHARED-OS"))]);
        index.set_user(2002, vec![(112826, Arc::from("SHARED-OS"))]);

        let subs = vec![
            (2001, 60001, vec!["SHARED-OS"]),
            (2002, 60002, vec!["SHARED-OS"]),
        ];
        // 112826 的通知只推给真正选了 112826 的 2002，不会因 fallback_codes 串给 2001
        let grouped = group_recipients_for_course(112826, &index, subs);
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped.get(&60002), Some(&vec![2002]));
    }
}
