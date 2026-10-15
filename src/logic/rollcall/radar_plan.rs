//! 雷达签到的候选地点：按可信度排好队，同一场点名里的人分头去试。
//!
//! 学校接口现在只有签在范围内才回 200（带距离），超出范围一律 400、不给距离，
//! 三点推算从此算不出位置。每次应答只能得到「中 / 不中」，所以要尽量少试、别重复试：
//!
//! - 候选按「同课历史位置（按签上次数）→ 课表（自己的在前，再按同学课表里出现的次数）→ 校区常用楼」
//!   排队，同名的楼只留一个，每场最多 [`MAX_CANDIDATES`] 个；
//! - 每场点名一份候选队列，谁来签谁就领走下一个还没人试过的，所以同场的人试的是不同的楼，
//!   一个人签上后位置写进本场缓存，其他人直接用缓存一次签上；
//! - 每人每场最多领 [`MAX_CLAIMS_PER_USER`] 个候选（跨轮次累计；用本场缓存不算）。
//!
//! 整场的请求数大约是「候选数 + 人数」，而不是「人数 × 候选数」。

use crate::api::{
    network::SessionClient,
    storage::HotTable,
    xmu_service::{
        lnt::ProfileWithoutCache,
        location::{LOCATIONS, Location, Region},
        time::{TIME_ZONE, semester_start},
    },
};
use crate::logic::helper::get_client_or_err_for_id;
use crate::logic::rollcall::{
    auto_sign_data::RadarType, course_index::current_index, data::SIGN_LOCATION_DATA,
    query_sign_time,
};
use anyhow::{Result, anyhow};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tracing::{info, warn};

/// 每场点名最多试几个候选（不含本场已经有人签上的缓存位置）。
pub const MAX_CANDIDATES: usize = 6;
/// 每人每场最多领几个候选（跨轮次累计；用本场缓存签不算）。
pub const MAX_CLAIMS_PER_USER: usize = 2;
/// 距离在这以内一定在签到范围里（老师设的范围是 100–500 米不等），才记成这门课的历史位置。
pub const TRUSTED_DISTANCE: f64 = 100.0;
/// 校区常用楼最多补几个。
const CAMPUS_FALLBACKS: usize = 2;
/// 候选都被别人领走时，在本地最多等多久他们的结果（只看内存，不发请求）。
pub const RADAR_WAIT: Duration = Duration::from_secs(15);
/// 领满的人要等全场安静这么久（没人再领候选、也没人在试），才判定签不上、提醒手动指定。
/// 领签的人总是先跑完，其他人随后才接着领后面的候选，不能一领满就放弃。
const RADAR_IDLE: Duration = Duration::from_secs(60);
/// 候选队列留多久；要长过一场点名，免得重试时又重建、把试过的楼再试一遍。
const PLAN_TTL: Duration = Duration::from_secs(30 * 60);

/// 某门课雷达签上过的一个地点。一门课能签上的地点就那么几个（比如周二、周四不同教室），
/// 所以每门课存一组，记签上的次数。只存名字和校区，读出来再去位置库里找坐标——
/// 位置库里的 `Location` 没法直接反序列化。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CourseRadarSpot {
    pub name: String,
    pub region: Region,
    /// 签上的次数。
    pub count: u32,
    /// 最近一次签上的时间（秒级时间戳）。
    pub at: i64,
}

/// 同课历史位置：course_id -> 这门课签上过的地点。
pub static RADAR_COURSE_HISTORY: LazyLock<HotTable<i64, Vec<CourseRadarSpot>>> =
    LazyLock::new(|| HotTable::new("logic_radar_course_history_v2"));

/// 本学期第一天零点（北京时间）的秒级时间戳。
fn semester_start_ts() -> i64 {
    semester_start()
        .and_hms_opt(0, 0, 0)
        .and_then(|t| t.and_local_timezone(TIME_ZONE).single())
        .map(|t| t.timestamp())
        .unwrap_or_default()
}

/// 这门课本学期签上过的地点，签上次数多的在前、一样多时最近的在前。
/// 只认本学期写入的——一学期生效一次（lnt 的 course_id 本来也是按学期分的）。
pub fn history_spots(course_id: i64) -> Vec<(CourseRadarSpot, Arc<Location>)> {
    let Some(spots) = RADAR_COURSE_HISTORY.get(&course_id) else {
        return Vec::new();
    };
    let since = semester_start_ts();
    let mut out: Vec<(CourseRadarSpot, Arc<Location>)> = spots
        .iter()
        .filter(|s| s.at >= since)
        .filter_map(|s| resolve(&s.name, &s.region).map(|l| (s.clone(), l)))
        .collect();
    out.sort_by(|a, b| b.0.count.cmp(&a.0.count).then(b.0.at.cmp(&a.0.at)));
    out
}

/// 记一次这门课在某地点签上：已有就加次数，没有就新增。
pub fn record_history(course_id: i64, loc: &Location, count: u32, at: i64) -> Result<()> {
    let mut spots: Vec<CourseRadarSpot> = RADAR_COURSE_HISTORY
        .get(&course_id)
        .map(|s| (*s).clone())
        .unwrap_or_default();
    // 上学期留下的不要了。
    let since = semester_start_ts();
    spots.retain(|s| s.at >= since);
    match spots
        .iter_mut()
        .find(|s| s.name == loc.name && s.region == loc.region)
    {
        Some(s) => {
            s.count += count;
            s.at = s.at.max(at);
        }
        None => spots.push(CourseRadarSpot {
            name: loc.name.to_string(),
            region: loc.region.clone(),
            count,
            at,
        }),
    }
    RADAR_COURSE_HISTORY.insert(course_id, Arc::new(spots))
}

/// 候选从哪来。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    History,
    Timetable,
    Classmate,
    Campus,
}

impl Source {
    pub fn radar_type(self) -> RadarType {
        match self {
            Self::History => RadarType::History,
            Self::Timetable => RadarType::Timetable,
            Self::Classmate => RadarType::Classmate,
            Self::Campus => RadarType::Campus,
        }
    }
}

#[derive(Clone)]
pub struct Candidate {
    pub loc: Arc<Location>,
    pub source: Source,
}

struct Plan {
    course_id: i64,
    created: Instant,
    candidates: Vec<Candidate>,
    next: usize,
    in_flight: usize,
    last_claim: Instant,
    /// qq -> 这场已经领过几个候选。
    per_user: HashMap<i64, usize>,
    /// 用本场缓存发的应答数（不占候选名额）。
    cache_answers: usize,
    /// 签上的人和签上的办法。
    signed: Vec<(i64, String)>,
    /// 被提醒手动指定的人。
    manual: Vec<i64>,
}

/// rollcall_id -> 这场的候选队列。
static PLANS: LazyLock<DashMap<i64, Plan>> = LazyLock::new(DashMap::new);

pub enum Claim {
    /// 领到一个还没人试过的候选，第几个、是什么。
    Try(usize, Candidate),
    /// 都被领走了，但还有人在试：等他们的结果（下一轮看缓存）。
    Wait,
    /// 这个人在这场已经领满了。
    Capped,
    /// 全部试过、都没签上。
    Exhausted,
}

/// 这场点名的候选队列建好了没有。没建好时调用方先异步凑齐候选，再交给 [`claim`]。
pub fn has_plan(rollcall_id: i64) -> bool {
    PLANS.contains_key(&rollcall_id)
}

/// 领下一个候选。队列不存在时用 `candidates` 建（并发时先到的为准）。
pub fn claim(
    rollcall_id: i64,
    course_id: i64,
    qq: i64,
    candidates: impl FnOnce() -> Vec<Candidate>,
) -> Claim {
    let mut plan = PLANS.entry(rollcall_id).or_insert_with(|| Plan {
        course_id,
        created: Instant::now(),
        candidates: candidates(),
        next: 0,
        in_flight: 0,
        last_claim: Instant::now(),
        per_user: HashMap::new(),
        cache_answers: 0,
        signed: Vec::new(),
        manual: Vec::new(),
    });
    let mine = plan.per_user.get(&qq).copied().unwrap_or_default();
    if let Some(c) = plan.candidates.get(plan.next).cloned() {
        if mine >= MAX_CLAIMS_PER_USER {
            return Claim::Capped;
        }
        let index = plan.next;
        plan.next += 1;
        plan.in_flight += 1;
        plan.last_claim = Instant::now();
        plan.per_user.insert(qq, mine + 1);
        Claim::Try(index, c)
    } else if plan.in_flight > 0 {
        Claim::Wait
    } else {
        Claim::Exhausted
    }
}

/// 领走的候选试完了（不管中没中）。
pub fn release(rollcall_id: i64) {
    if let Some(mut plan) = PLANS.get_mut(&rollcall_id) {
        plan.in_flight = plan.in_flight.saturating_sub(1);
    }
}

/// 这个人在这场可以放弃了：没人在试，并且候选全试过了，或者他已领满、全场也安静了一阵。
pub fn done_for(rollcall_id: i64, qq: i64) -> bool {
    PLANS.get(&rollcall_id).is_some_and(|p| {
        let capped = p
            .per_user
            .get(&qq)
            .is_some_and(|&n| n >= MAX_CLAIMS_PER_USER);
        p.in_flight == 0
            && (p.next >= p.candidates.len() || (capped && p.last_claim.elapsed() >= RADAR_IDLE))
    })
}

/// 还有人在试这场的候选。
pub fn busy(rollcall_id: i64) -> bool {
    PLANS.get(&rollcall_id).is_some_and(|p| p.in_flight > 0)
}

/// 记一次用本场缓存发的应答。
pub fn note_cache_answer(rollcall_id: i64) {
    if let Some(mut p) = PLANS.get_mut(&rollcall_id) {
        p.cache_answers += 1;
    }
}

/// 记一个签上的人和办法（缓存 / 候选来源 / 回查）。
pub fn note_signed(rollcall_id: i64, qq: i64, how: &str) {
    if let Some(mut p) = PLANS.get_mut(&rollcall_id) {
        p.signed.push((qq, how.to_string()));
    }
}

/// 记一个被提醒手动指定的人。
pub fn note_manual(rollcall_id: i64, qq: i64) {
    if let Some(mut p) = PLANS.get_mut(&rollcall_id) {
        p.manual.push(qq);
    }
}

/// 候选名单写成一行日志：`0:同课历史位置:学武 1:课程表法:...`。
pub fn describe(candidates: &[Candidate]) -> String {
    candidates
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{i}:{}:{}", c.source.radar_type(), c.loc.name))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 清掉过期的候选队列，每场清掉时记一行汇总，供分析命中率和请求数。
pub fn prune() {
    PLANS.retain(|rollcall_id, p| {
        let keep = p.created.elapsed() < PLAN_TTL;
        if !keep {
            let claims: usize = p.per_user.values().sum();
            info!(
                rollcall_id,
                course_id = p.course_id,
                candidates = %describe(&p.candidates),
                tried = p.next,
                claims,
                cache_answers = p.cache_answers,
                answers = claims + p.cache_answers,
                users = p.per_user.len(),
                max_claims_per_user = p.per_user.values().max().copied().unwrap_or_default(),
                signed = ?p.signed,
                manual = ?p.manual,
                "雷达签到：本场汇总"
            );
        }
        keep
    });
}

/// 按位置库里的名字和校区找回坐标。
pub fn resolve(name: &str, region: &Region) -> Option<Arc<Location>> {
    LOCATIONS
        .locations
        .iter()
        .find(|l| l.name == name && &l.region == region)
        .cloned()
}

/// 本校区的常用楼：同课历史里签上次数最多的在前，不够再按位置库顺序补（位置库第一条是学武）。
pub fn campus_fallbacks(region: &Region) -> Vec<Arc<Location>> {
    let since = semester_start_ts();
    let mut count: HashMap<String, u32> = HashMap::new();
    for entry in &*RADAR_COURSE_HISTORY {
        for spot in entry.value().iter() {
            if &spot.region == region && spot.at >= since {
                *count.entry(spot.name.clone()).or_default() += spot.count;
            }
        }
    }
    let mut popular: Vec<(String, u32)> = count.into_iter().collect();
    popular.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut out: Vec<Arc<Location>> = popular
        .iter()
        .filter_map(|(name, _)| resolve(name, region))
        .collect();
    out.extend(
        LOCATIONS
            .locations
            .iter()
            .filter(|l| &l.region == region)
            .cloned(),
    );
    out
}

/// 把各来源的地点排成候选队列：按来源顺序，同一栋楼只留第一次出现的，最多 [`MAX_CANDIDATES`] 个，
/// 其中校区常用楼最多 [`CAMPUS_FALLBACKS`] 个。
pub fn build_candidates(groups: Vec<(Source, Vec<Arc<Location>>)>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for (source, locs) in groups {
        let mut taken = 0;
        for loc in locs {
            if out.len() >= MAX_CANDIDATES {
                return out;
            }
            if source == Source::Campus && taken >= CAMPUS_FALLBACKS {
                break;
            }
            if out.iter().any(|c| c.loc == loc) {
                continue;
            }
            taken += 1;
            out.push(Candidate { loc, source });
        }
    }
    out
}

/// 把一组地点按出现次数排序去重（同学课表里写同一个教室的人越多越靠前）。
pub fn by_frequency(locs: Vec<Arc<Location>>) -> Vec<Arc<Location>> {
    let mut count: Vec<(Arc<Location>, usize)> = Vec::new();
    for loc in locs {
        match count.iter_mut().find(|(l, _)| *l == loc) {
            Some((_, n)) => *n += 1,
            None => count.push((loc, 1)),
        }
    }
    // 稳定排序：次数相同时保持先出现的在前。
    count.sort_by_key(|c| std::cmp::Reverse(c.1));
    count.into_iter().map(|(l, _)| l).collect()
}

/// 回填做过没有：key 固定为 "history"。
static BACKFILL_DONE: LazyLock<HotTable<String, i64>> =
    LazyLock::new(|| HotTable::new("logic_radar_backfill_v1"));
/// 回填时两次请求之间歇多久，别把请求挤在一起。
const BACKFILL_SPACING: Duration = Duration::from_secs(2);
/// 前这么多门课一门都没查成功，就认为接口不对，放弃且不写完成标记（修好后重启会重跑）。
const BACKFILL_PROBE: usize = 10;
/// 一门课最多换几位同学去查（前一位查不了，比如会话坏了或者 403）。
const BACKFILL_TRIES_PER_COURSE: usize = 2;

/// 一次性回填同课历史位置。「本场位置缓存」表里存着以往每场签上的地点（rollcall_id -> 地点），
/// 缺的是 rollcall_id 属于哪门课；点名详情只有选了这门课的人能看（别人 403），
/// 所以反过来按课程查：只查有人用定时签到的课，每门课借一位选了这门课的同学
/// （用得最少的先借），查一次他在这门课的全部点名记录，和位置缓存对上的就计入这门课的历史位置。
/// 只跑一次，做完写标记。
pub fn spawn_backfill() {
    tokio::spawn(async {
        if let Err(e) = backfill().await {
            warn!(error = %e, "回填同课历史位置失败");
        }
    });
}

async fn backfill() -> Result<()> {
    let done_key = "history".to_string();
    if BACKFILL_DONE.get(&done_key).is_some() {
        return Ok(());
    }
    // 等选课索引建好：要靠它知道每门课有谁。
    let index = loop {
        if let Some(index) = current_index().await
            && index.course_count() > 0
        {
            break index;
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    };

    let mut spots: HashMap<i64, String> = HashMap::new();
    for entry in &*SIGN_LOCATION_DATA {
        if let Some(s) = entry.value().location_str.clone()
            && !s.is_empty()
            && s != "未知"
        {
            spots.insert(*entry.key(), s);
        }
    }
    // 只查有人用定时签到的课：位置缓存只会来自这些人签的课。
    let mut courses: Vec<(i64, Vec<i64>)> = index
        .course_ids()
        .into_iter()
        .filter_map(|course_id| {
            let members: Vec<i64> = index
                .qq_of_course(course_id)
                .unwrap_or_default()
                .into_iter()
                .filter(|&qq| query_sign_time(qq).is_some())
                .collect();
            (!members.is_empty()).then_some((course_id, members))
        })
        .collect();
    courses.sort_unstable_by_key(|(id, _)| *id);
    info!(
        spots = spots.len(),
        courses = courses.len(),
        "回填同课历史位置：开始"
    );

    let mut sessions: HashMap<i64, (SessionClient, i64)> = HashMap::new();
    let mut uses: HashMap<i64, usize> = HashMap::new();
    let mut bad: HashSet<i64> = HashSet::new();
    let (mut requests, mut fetched, mut failed, mut matched_total, mut written) =
        (0usize, 0usize, 0usize, 0usize, 0usize);

    for (course_id, mut members) in courses {
        if spots.is_empty() {
            break;
        }
        members.retain(|qq| !bad.contains(qq));
        // 用得最少的先上；一样少时已经拿到会话的优先（省一次恢复登录）。
        members.sort_by_key(|qq| {
            (
                uses.get(qq).copied().unwrap_or_default(),
                !sessions.contains_key(qq),
            )
        });
        let mut got = None;
        for qq in members.into_iter().take(BACKFILL_TRIES_PER_COURSE) {
            match backfill_fetch(qq, course_id, &mut sessions).await {
                Ok(v) => {
                    requests += 1;
                    *uses.entry(qq).or_default() += 1;
                    got = Some((qq, v));
                    break;
                }
                Err((session_bad, e)) => {
                    warn!(qq, course_id, session_bad, error = %e, "回填同课历史位置：这位同学查不了，换人");
                    if session_bad {
                        bad.insert(qq);
                    } else {
                        requests += 1;
                        *uses.entry(qq).or_default() += 1;
                    }
                }
            }
        }
        tokio::time::sleep(BACKFILL_SPACING).await;
        let Some((qq, body)) = got else {
            failed += 1;
            if fetched == 0 && failed >= BACKFILL_PROBE {
                warn!(
                    failed,
                    "回填同课历史位置：前几门课都查不了，放弃（不写完成标记）"
                );
                return Ok(());
            }
            continue;
        };
        fetched += 1;
        let mut ids = Vec::new();
        collect_ids(&body, &mut ids);
        ids.sort_unstable();
        ids.dedup();
        let campus = query_sign_time(qq).and_then(|t| t.campus.clone());
        let mut hits: Vec<(i64, String)> = Vec::new();
        for id in &ids {
            if let Some(raw) = spots.remove(id) {
                hits.push((*id, raw));
            }
        }
        matched_total += hits.len();
        for (rollcall_id, raw) in hits {
            let Some(loc) = LOCATIONS
                .query_in(&raw, campus.as_ref())
                .and_then(|l| resolve(l.name, &l.region))
            else {
                warn!(course_id, rollcall_id, raw = %raw, "回填同课历史位置：地点在位置库里找不到");
                continue;
            };
            record_history(course_id, &loc, 1, chrono::Utc::now().timestamp())?;
            written += 1;
            info!(
                course_id,
                rollcall_id,
                location = loc.name,
                raw = %raw,
                rollcalls = ids.len(),
                "回填同课历史位置"
            );
        }
    }

    BACKFILL_DONE.insert(done_key, Arc::new(chrono::Utc::now().timestamp()))?;
    info!(
        requests,
        fetched,
        failed,
        users = uses.len(),
        max_per_user = uses.values().max().copied().unwrap_or_default(),
        matched = matched_total,
        written,
        unmatched = spots.len(),
        "回填同课历史位置：完成"
    );
    Ok(())
}

/// 用这位同学的会话查他在这门课的全部点名记录（原始 JSON）。
/// 失败时第一项表示会话本身不可用（恢复登录或读个人信息失败），这位同学之后就不再借了；
/// 接口报错（比如 403）只换人，不算会话坏。
async fn backfill_fetch(
    qq: i64,
    course_id: i64,
    sessions: &mut HashMap<i64, (SessionClient, i64)>,
) -> std::result::Result<Value, (bool, anyhow::Error)> {
    let (client, uid) = match sessions.entry(qq) {
        Entry::Occupied(e) => e.into_mut(),
        Entry::Vacant(e) => {
            let client = get_client_or_err_for_id(qq).await.map_err(|e| (true, e))?;
            let uid = ProfileWithoutCache::get_from_client(&client)
                .await
                .map_err(|e| (true, e))?
                .id;
            e.insert((client, uid))
        }
    };
    let fetch = async {
        let res = client
            .get(format!(
                "https://lnt.xmu.edu.cn/api/course/{course_id}/student/{uid}/rollcalls"
            ))
            .await?;
        let status = res.status();
        let text = res.text().await?;
        if !status.is_success() {
            return Err(anyhow!(
                "HTTP {status}: {}",
                text.chars().take(200).collect::<String>()
            ));
        }
        Ok(serde_json::from_str::<Value>(&text)?)
    };
    fetch.await.map_err(|e| (false, e))
}

/// 把 JSON 里所有 `rollcall_id` / `id` 整数收集起来（不依赖具体结构，和位置缓存的键取交集就是点名）。
fn collect_ids(v: &Value, out: &mut Vec<i64>) {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                if (k == "rollcall_id" || k == "id")
                    && let Some(id) = val.as_i64()
                {
                    out.push(id);
                }
                collect_ids(val, out);
            }
        }
        Value::Array(arr) => arr.iter().for_each(|x| collect_ids(x, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(i: usize) -> Arc<Location> {
        LOCATIONS.get(i).unwrap()
    }

    #[test]
    fn candidates_keep_source_order_and_dedupe() {
        let c = build_candidates(vec![
            (Source::History, vec![loc(5)]),
            (Source::Timetable, vec![loc(5), loc(6)]),
            (Source::Classmate, vec![loc(6), loc(7)]),
            (Source::Campus, vec![loc(0), loc(1), loc(2)]),
        ]);
        let got: Vec<(&str, Source)> = c.iter().map(|c| (c.loc.name, c.source)).collect();
        assert_eq!(
            got,
            vec![
                (loc(5).name, Source::History),
                (loc(6).name, Source::Timetable),
                (loc(7).name, Source::Classmate),
                (loc(0).name, Source::Campus),
                (loc(1).name, Source::Campus),
            ]
        );
    }

    #[test]
    fn candidates_are_capped() {
        let many: Vec<Arc<Location>> = (10..30).map(loc).collect();
        let c = build_candidates(vec![(Source::Classmate, many)]);
        assert_eq!(c.len(), MAX_CANDIDATES);
    }

    #[test]
    fn frequency_puts_common_first() {
        let got = by_frequency(vec![loc(1), loc(2), loc(2), loc(3), loc(2), loc(3)]);
        let names: Vec<&str> = got.iter().map(|l| l.name).collect();
        assert_eq!(names, vec![loc(2).name, loc(3).name, loc(1).name]);
    }

    #[test]
    fn collect_ids_walks_any_shape() {
        let v = serde_json::json!({"rollcalls": [
            {"rollcall_id": 450672, "course_id": 1, "student": {"id": 7}},
            {"id": 450471, "nested": [{"id": 3}]}
        ]});
        let mut ids = Vec::new();
        collect_ids(&v, &mut ids);
        ids.sort_unstable();
        assert_eq!(ids, vec![3, 7, 450471, 450672]);
    }

    #[test]
    fn claims_hand_out_distinct_candidates_then_wait_then_exhaust() {
        let id = -9_000_001;
        PLANS.remove(&id);
        let build = || build_candidates(vec![(Source::Timetable, vec![loc(1), loc(2)])]);
        let Claim::Try(0, a) = claim(id, 0, 1, build) else {
            panic!("第一个人应领到第 0 个")
        };
        let Claim::Try(1, b) = claim(id, 0, 2, Vec::new) else {
            panic!("第二个人应领到第 1 个")
        };
        assert_ne!(a.loc, b.loc);
        assert!(matches!(claim(id, 0, 3, Vec::new), Claim::Wait));
        assert!(!done_for(id, 1));
        release(id);
        release(id);
        assert!(matches!(claim(id, 0, 3, Vec::new), Claim::Exhausted));
        assert!(done_for(id, 3));
        PLANS.remove(&id);
    }

    #[test]
    fn one_user_is_capped_and_waits_for_others() {
        let id = -9_000_002;
        PLANS.remove(&id);
        let build = || {
            build_candidates(vec![(
                Source::Classmate,
                vec![loc(1), loc(2), loc(3), loc(4)],
            )])
        };
        for i in 0..MAX_CLAIMS_PER_USER {
            assert!(matches!(claim(id, 0, 1, build), Claim::Try(n, _) if n == i));
            release(id);
        }
        assert!(matches!(claim(id, 0, 1, Vec::new), Claim::Capped));
        // 刚领满：别人随后还会接着领，先不放弃
        assert!(!done_for(id, 1));
        // 别人还能领剩下的
        assert!(matches!(claim(id, 0, 2, Vec::new), Claim::Try(_, _)));
        release(id);
        // 全场安静够久了才放弃
        PLANS.get_mut(&id).unwrap().last_claim = Instant::now() - RADAR_IDLE;
        assert!(done_for(id, 1));
        PLANS.remove(&id);
    }
}
