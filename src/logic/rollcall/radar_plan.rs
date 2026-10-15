//! 雷达签到的候选地点：按可信度排好队，同一场点名里的人分头去试。
//!
//! 学校接口现在只有签在范围内才回 200（带距离），超出范围一律 400、不给距离，
//! 三点推算从此算不出位置。每次应答只能得到「中 / 不中」，所以要尽量少试、别重复试：
//!
//! - 候选按「同课历史位置 → 课表（自己的在前，再按同学课表里出现的次数）→ 校区常用楼」排队，
//!   同名的楼只留一个，每场最多 [`MAX_CANDIDATES`] 个；
//! - 每场点名一份候选队列，谁来签谁就领走下一个还没人试过的，所以同场的人试的是不同的楼，
//!   一个人签上后位置写进本场缓存，其他人直接用缓存一次签上；
//! - 每人每场最多领 [`MAX_CLAIMS_PER_USER`] 个候选（跨轮次累计；用本场缓存不算）。
//!
//! 整场的请求数大约是「候选数 + 人数」，而不是「人数 × 候选数」。

use crate::api::{
    storage::HotTable,
    xmu_service::location::{LOCATIONS, Location, Region},
};
use crate::logic::rollcall::auto_sign_data::RadarType;
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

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

/// 某门课上一次雷达签上（距离在 [`TRUSTED_DISTANCE`] 内）的地点。
/// 只存名字和校区，读出来再去位置库里找坐标——位置库里的 `Location` 没法直接反序列化。
#[derive(Serialize, Deserialize, Clone)]
pub struct CourseRadarSpot {
    pub name: String,
    pub region: Region,
    /// 写入时间（秒级时间戳）。
    pub at: i64,
}

/// 同课历史位置：course_id -> 上一次签上的地点。
pub static RADAR_COURSE_HISTORY: LazyLock<HotTable<i64, CourseRadarSpot>> =
    LazyLock::new(|| HotTable::new("logic_radar_course_history_v1"));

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
    created: Instant,
    candidates: Vec<Candidate>,
    next: usize,
    in_flight: usize,
    last_claim: Instant,
    /// qq -> 这场已经领过几个候选。
    per_user: HashMap<i64, usize>,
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
pub fn claim(rollcall_id: i64, qq: i64, candidates: impl FnOnce() -> Vec<Candidate>) -> Claim {
    let mut plan = PLANS.entry(rollcall_id).or_insert_with(|| Plan {
        created: Instant::now(),
        candidates: candidates(),
        next: 0,
        in_flight: 0,
        last_claim: Instant::now(),
        per_user: HashMap::new(),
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

pub fn prune() {
    PLANS.retain(|_, p| p.created.elapsed() < PLAN_TTL);
}

/// 按位置库里的名字和校区找回坐标。
pub fn resolve(name: &str, region: &Region) -> Option<Arc<Location>> {
    LOCATIONS
        .locations
        .iter()
        .find(|l| l.name == name && &l.region == region)
        .cloned()
}

/// 本校区的常用楼：同课历史里出现次数最多的在前，不够再按位置库顺序补（位置库第一条是学武）。
pub fn campus_fallbacks(region: &Region) -> Vec<Arc<Location>> {
    let mut count: HashMap<String, usize> = HashMap::new();
    for entry in &*RADAR_COURSE_HISTORY {
        let spot = entry.value();
        if &spot.region == region {
            *count.entry(spot.name.clone()).or_default() += 1;
        }
    }
    let mut popular: Vec<(String, usize)> = count.into_iter().collect();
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
    fn claims_hand_out_distinct_candidates_then_wait_then_exhaust() {
        let id = -9_000_001;
        PLANS.remove(&id);
        let build = || build_candidates(vec![(Source::Timetable, vec![loc(1), loc(2)])]);
        let Claim::Try(0, a) = claim(id, 1, build) else {
            panic!("第一个人应领到第 0 个")
        };
        let Claim::Try(1, b) = claim(id, 2, Vec::new) else {
            panic!("第二个人应领到第 1 个")
        };
        assert_ne!(a.loc, b.loc);
        assert!(matches!(claim(id, 3, Vec::new), Claim::Wait));
        assert!(!done_for(id, 1));
        release(id);
        release(id);
        assert!(matches!(claim(id, 3, Vec::new), Claim::Exhausted));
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
            assert!(matches!(claim(id, 1, build), Claim::Try(n, _) if n == i));
            release(id);
        }
        assert!(matches!(claim(id, 1, Vec::new), Claim::Capped));
        // 刚领满：别人随后还会接着领，先不放弃
        assert!(!done_for(id, 1));
        // 别人还能领剩下的
        assert!(matches!(claim(id, 2, Vec::new), Claim::Try(_, _)));
        release(id);
        // 全场安静够久了才放弃
        PLANS.get_mut(&id).unwrap().last_claim = Instant::now() - RADAR_IDLE;
        assert!(done_for(id, 1));
        PLANS.remove(&id);
    }
}
