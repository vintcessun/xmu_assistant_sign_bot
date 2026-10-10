use crate::api::xmu_service::{
    jw::{Schedule, ScheduleResponse, ScheduleTime, ScheduleTimeResponse},
    location::{LOCATIONS, Location, Region},
};
use anyhow::{Result, anyhow};
use chrono::Timelike;
use num_derive::FromPrimitive;
use num_traits::FromPrimitive;
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};
use std::{ops::Index, sync::Arc};

#[cfg(test)]
#[derive(Debug, Deserialize, Serialize)]
pub struct Partial<T> {
    pub value: T, // 已经解析成功的部分（或默认值）
    #[serde(skip)]
    pub errors: Vec<anyhow::Error>, // 收集到的所有错误
}

#[cfg(test)]
impl Clone for Partial<ScheduleTable> {
    fn clone(&self) -> Self {
        Self {
            value: self.value.clone(),
            errors: Vec::new(), // 克隆时不复制错误
        }
    }
}

#[cfg(test)]
pub trait CollectResults<T> {
    fn collect_partial(self) -> Partial<Vec<T>>;
}

#[cfg(test)]
impl<T, I> CollectResults<T> for I
where
    I: Iterator<Item = anyhow::Result<T>>,
{
    fn collect_partial(self) -> Partial<Vec<T>> {
        let mut value = Vec::new();
        let mut errors = Vec::new();

        for res in self {
            match res {
                Ok(v) => value.push(v),
                Err(e) => errors.push(e),
            }
        }

        Partial { value, errors }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TimeBitMap {
    // 23 * 64 = 1472 bits, 足够 1440 分钟
    bits: [u64; 23],
}

impl TimeBitMap {
    pub fn new() -> Self {
        Self { bits: [0u64; 23] }
    }

    pub fn from_range(start: ClockTime, end: ClockTime) -> Self {
        let mut bitmap = Self::new();
        bitmap.add_range(start, end);
        bitmap
    }

    /// 核心：添加由 ClockTime 定义的区间 [start, end)
    pub fn add_range(&mut self, start: ClockTime, end: ClockTime) {
        // 由于你确定没有跨天，直接迭代
        // 如果 start < end，正常填充；如果用户误填，这里也不会崩溃
        for m in start.0..end.0 {
            let idx = (m / 64) as usize;
            let bit = (m % 64) as u64;
            self.bits[idx] |= 1 << bit;
        }
    }

    /// 极致查询：传入当前的 ClockTime
    #[inline(always)]
    pub fn is_active(&self, time: ClockTime) -> bool {
        let m = time.0 as usize;
        let idx = m / 64;
        let bit = m % 64;
        (self.bits[idx] & (1 << bit)) != 0
    }

    /// 批量合并：将另一个计划合并进来
    pub fn merge(&mut self, other: &Self) {
        for i in 0..23 {
            self.bits[i] |= other.bits[i];
        }
    }

    /// extend(-10): 开始提前10min，结束不动 (向低位扩展)
    /// extend(10):  结束延后10min，开始不动 (向高位扩展)
    pub fn extend(&mut self, mins: i32) {
        if mins == 0 {
            return;
        }

        let abs_mins = mins.unsigned_abs();

        for _ in 0..abs_mins {
            if mins < 0 {
                // 开始提前：向低索引/低位方向“生长”
                // 原理：self |= (self >> 1)
                let mut carry = 0u64;
                for i in (0..23).rev() {
                    let next_carry = self.bits[i] & 1; // 捕获即将移入低块的位
                    let shifted = (self.bits[i] >> 1) | (carry << 63);
                    self.bits[i] |= shifted;
                    carry = next_carry;
                }
            } else {
                // 结束延后：向高索引/高位方向“生长”
                // 原理：self |= (self << 1)
                let mut carry = 0u64;
                for i in 0..23 {
                    let next_carry = self.bits[i] >> 63; // 捕获即将移入高块的位
                    let shifted = (self.bits[i] << 1) | carry;
                    self.bits[i] |= shifted;
                    carry = next_carry;
                }
                // 保持清洁：超过 1440 分钟的部分重置为 0
                self.bits[22] &= 0x00000000FFFFFFFF;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ClockTime(u16); // 内部存储从 00:00 开始的分钟数

impl ClockTime {
    /// 从时分创建
    pub const fn new(hour: u8, min: u8) -> Self {
        Self((hour as u16) * 60 + (min as u16))
    }

    /// 从军事时间整数创建（如 1345 表示 13:45）
    pub const fn from_military(s: u16) -> Option<Self> {
        let hour = (s / 100) as u8;
        let min = (s % 100) as u8;
        if hour >= 24 || min >= 60 {
            return None;
        }
        Some(Self::new(hour, min))
    }

    /// 核心操作：加减分钟（处理跨天循环）
    pub const fn add_mins(&self, mins: i32) -> Self {
        // 使用 1440 取模确保时间在 00:00-23:59 之间
        let new_val = (self.0 as i32 + mins).rem_euclid(1440);
        Self(new_val as u16)
    }

    /// 转换为人类可读
    pub const fn to_hm(&self) -> (u8, u8) {
        ((self.0 / 60) as u8, (self.0 % 60) as u8)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TimeShape {
    pub name: String,
    pub id: i64,
    pub start: ClockTime,
    pub end: ClockTime,
    pub time_bitmap: TimeBitMap,
}

impl TimeShape {
    pub fn new(data: ScheduleTimeResponse) -> Result<Self> {
        let start = ClockTime::from_military(data.kssj)
            .ok_or(anyhow!("开始时间(kssj)解析错误; 原始结构体: {:?}", data))?;
        let end = ClockTime::from_military(data.jssj)
            .ok_or(anyhow!("结束时间(jssj)解析错误; 原始结构体: {:?}", data))?;
        let time_bitmap = TimeBitMap::from_range(start, end);
        Ok(TimeShape {
            name: data.mc,
            id: data.px,
            start,
            end,
            time_bitmap,
        })
    }
}

/// 索引从1开始的课表类
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ScheduleTimeShape {
    pub times: Vec<TimeShape>,
}

impl ScheduleTimeShape {
    pub fn new(data: ScheduleTime) -> Result<Self> {
        let mut times = Vec::with_capacity(data.data.len());
        for item in data.data {
            times.push(TimeShape::new(item)?);
        }
        times.sort_by_key(|t| t.id);
        Ok(Self { times })
    }

    #[cfg(test)]
    pub fn new_partial(data: ScheduleTime) -> Partial<Self> {
        let mut errors = Vec::with_capacity(data.data.len());
        let mut times = Vec::with_capacity(data.data.len());
        for item in data.data {
            match TimeShape::new(item) {
                Ok(shape) => times.push(shape),
                Err(e) => errors.push(e),
            }
        }
        times.sort_by_key(|t| t.id);

        Partial {
            value: Self { times },
            errors,
        }
    }

    pub fn get(&self, id: i64) -> Option<&TimeShape> {
        if id <= 0 {
            return None;
        }
        self.times.get((id - 1) as usize)
    }
}

impl Index<i64> for ScheduleTimeShape {
    type Output = TimeShape;

    #[inline]
    fn index(&self, id: i64) -> &Self::Output {
        &self.times[(id - 1) as usize]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(from = "Option<String>", into = "Option<String>")]
pub struct LocationStore {
    #[serde(skip_deserializing)]
    pub pos: Option<Location>,
    pub location_str: Option<String>,
}

impl From<LocationStore> for Option<String> {
    fn from(ls: LocationStore) -> Self {
        ls.location_str
    }
}

impl From<Option<String>> for LocationStore {
    fn from(s: Option<String>) -> Self {
        let pos = s.as_ref().and_then(|name| LOCATIONS.query(name));
        Self {
            pos,
            location_str: s,
        }
    }
}

impl LocationStore {
    /// 按教室名找坐标，知道校区时优先本校区（跨校区同名的楼才不会对错）。
    pub fn resolve(location_str: Option<String>, campus: Option<&Region>) -> Self {
        let pos = location_str
            .as_ref()
            .and_then(|name| LOCATIONS.query_in(name, campus));
        Self { pos, location_str }
    }
}

impl From<&Location> for LocationStore {
    fn from(loc: &Location) -> Self {
        Self {
            location_str: Some(loc.name.to_string()),
            pos: Some(loc.clone()),
        }
    }
}

impl From<Location> for LocationStore {
    fn from(loc: Location) -> Self {
        Self {
            location_str: Some(loc.name.to_string()),
            pos: Some(loc),
        }
    }
}

impl From<Arc<Location>> for LocationStore {
    fn from(loc: Arc<Location>) -> Self {
        Self {
            location_str: Some(loc.name.to_string()),
            pos: Some((*loc).clone()),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, FromPrimitive, PartialEq, Eq, Hash)]
pub enum Weekday {
    Monday = 1,
    Tuesday = 2,
    Wednesday = 3,
    Thursday = 4,
    Friday = 5,
    Saturday = 6,
    Sunday = 7,
}

impl Display for Weekday {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Weekday::Monday => "周一",
            Weekday::Tuesday => "周二",
            Weekday::Wednesday => "周三",
            Weekday::Thursday => "周四",
            Weekday::Friday => "周五",
            Weekday::Saturday => "周六",
            Weekday::Sunday => "周日",
        };
        write!(f, "{}", s)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CourseTime {
    pub name: String,
    /// 教务的班级代码（`BJDM`），等于 lnt 的 `course_code`，用来把这节课精确对到
    /// lnt 的某个教学班。空串表示「未知」（教务没给），定时签到会让这个人自己蹲守自己的课。
    pub class_code: String,
    pub location: Arc<LocationStore>,
    pub start: ClockTime,
    pub end: ClockTime,
    pub time_bitmap: TimeBitMap,
    pub week_mask: BitField32,
    pub day: Weekday,
}

impl CourseTime {
    /// 这节课的蹲守窗口：上课时间前后各十分钟（14:30-16:10 的课 => 14:20-16:20）。
    pub fn watch_window(&self) -> TimeBitMap {
        let mut bitmap = self.time_bitmap;
        bitmap.extend(-10);
        bitmap.extend(10);
        bitmap
    }

    /// 这节课在给定周次/星期/时刻是否处在蹲守窗口内。
    pub fn is_watching(&self, week_number: i32, day: &Weekday, now: ClockTime) -> bool {
        self.day == *day
            && week_number > 0
            && self.week_mask.get_bit((week_number - 1) as u8)
            && self.watch_window().is_active(now)
    }
}

fn parse_weeks(src: &str) -> BitField32 {
    let mut mask = 0u32;
    for (i, byte) in src.bytes().enumerate() {
        if byte == b'1' && i < 32 {
            mask |= 1 << i;
        }
    }
    BitField32::new(mask)
}

impl CourseTime {
    pub fn new(data: ScheduleResponse, campus: Option<&Region>) -> Result<Self> {
        let start = ClockTime::from_military(data.kssj)
            .ok_or(anyhow!("开始时间(kssj)解析错误; 原始结构体: {:?}", data))?;
        let end = ClockTime::from_military(data.jssj)
            .ok_or(anyhow!("结束时间(jssj)解析错误; 原始结构体: {:?}", data))?;
        let location_str = data.jasmc.as_ref();
        if let Some(location_str) = location_str {
            LOCATIONS
                .query_in(location_str, campus)
                .ok_or(anyhow!("地点(jasmc)解析错误; 原始结构体: {:?}", data))?;
        };
        let day = Weekday::from_i64(data.xq)
            .ok_or(anyhow!("星期(xq)解析错误; 原始结构体: {:?}", data))?;
        let time_bitmap = TimeBitMap::from_range(start, end);
        Ok(Self {
            name: data.kcmc,
            class_code: data.bjdm,
            location: Arc::new(LocationStore::resolve(location_str.cloned(), campus)),
            start,
            end,
            time_bitmap,
            week_mask: parse_weeks(&data.zcbh),
            day,
        })
    }
}

/// 课表（v5，存在 `logic_command_sign_time_v5`）。比 v4 多了校区。
///
/// 反序列化时按校区重新给每节课找一次坐标：[`LocationStore`] 只存教室名，
/// 自己解码时不知道校区，跨校区同名的楼会对错。
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(from = "ScheduleCourseTimeRaw")]
pub struct ScheduleCourseTime {
    pub times: Vec<CourseTime>,
    /// 用户所在校区。来自教务学籍；拿不到时由课表里教室所在的校区投票得出。
    pub campus: Option<Region>,
    /// `campus` 是不是教务给的（不是投票推的）。
    pub campus_from_jw: bool,
}

/// 和 [`ScheduleCourseTime`] 字段一一对应，只用来解码，解完再按校区重算坐标。
#[derive(Deserialize)]
struct ScheduleCourseTimeRaw {
    times: Vec<CourseTime>,
    campus: Option<Region>,
    campus_from_jw: bool,
}

impl From<ScheduleCourseTimeRaw> for ScheduleCourseTime {
    fn from(raw: ScheduleCourseTimeRaw) -> Self {
        Self::with_campus(raw.times, raw.campus, raw.campus_from_jw)
    }
}

impl ScheduleCourseTime {
    /// 教务拿不到校区（`campus` 为 `None`）时，用课表里教室所在的校区投票补上。
    pub fn new(data: Schedule, campus: Option<Region>) -> Result<Self> {
        let campus_from_jw = campus.is_some();
        let mut times = Vec::with_capacity(data.pkjgList.len());
        for item in data.pkjgList {
            times.push(CourseTime::new(item, campus.as_ref())?);
        }
        let campus = campus.or_else(|| {
            vote_campus(
                times
                    .iter()
                    .filter_map(|t| t.location.pos.as_ref().map(|p| p.region.clone())),
            )
            .0
        });
        Ok(Self::with_campus(times, campus, campus_from_jw))
    }

    /// 换校区后按新校区重算每节课的坐标。
    pub fn with_campus(
        times: Vec<CourseTime>,
        campus: Option<Region>,
        campus_from_jw: bool,
    ) -> Self {
        let times = times
            .into_iter()
            .map(|mut t| {
                t.location = Arc::new(LocationStore::resolve(
                    t.location.location_str.clone(),
                    campus.as_ref(),
                ));
                t
            })
            .collect();
        Self {
            times,
            campus,
            campus_from_jw,
        }
    }

    #[cfg(test)]
    pub fn new_partial(data: Schedule) -> Partial<Self> {
        let mut errors = Vec::with_capacity(data.pkjgList.len());
        let mut times = Vec::with_capacity(data.pkjgList.len());
        for item in data.pkjgList {
            match CourseTime::new(item, None) {
                Ok(course) => times.push(course),
                Err(e) => errors.push(e),
            }
        }
        Partial {
            value: Self::with_campus(times, None, false),
            errors,
        }
    }
}

/// 校区投票：少数服从多数，平票或一票都没有就是 `None`。
/// 返回值第二项是 [思明, 翔安, 漳州] 各自的票数，用于日志核对。
pub fn vote_campus(regions: impl Iterator<Item = Region>) -> (Option<Region>, [usize; 3]) {
    let mut counts = [0usize; 3];
    for region in regions {
        counts[match region {
            Region::SiMing => 0,
            Region::XiangAn => 1,
            Region::ZhangZhou => 2,
        }] += 1;
    }
    let max = *counts.iter().max().unwrap_or(&0);
    if max == 0 || counts.iter().filter(|&&c| c == max).count() > 1 {
        return (None, counts);
    }
    let winner = match counts.iter().position(|&c| c == max) {
        Some(0) => Region::SiMing,
        Some(1) => Region::XiangAn,
        _ => Region::ZhangZhou,
    };
    (Some(winner), counts)
}

/// v4 课表的存储结构，**只用于把 `logic_command_sign_time_v4` 里的存量数据读出来迁到 v5**。
///
/// bincode 不是自描述格式：给 [`ScheduleCourseTime`] 加了校区之后，旧行就解不出来了，
/// 所以新数据写到 v5，旧表原样保留只读，启动时把还没迁的行迁过去。
/// 等日志里「未迁移」一直是 0、确认没人停在 v4，**这个模块连同 v4 表一起删掉**。
///
/// 删除清单：
/// - 本模块 `legacy` 和 `legacy_tests`
/// - `logic::rollcall::data::TIMETABLE_DATA_V4`
/// - `logic::rollcall::timetable` 里的 `migrate_v4_to_v5` 与 v4 的 `remove`
pub mod legacy {
    use super::*;
    use crate::api::xmu_service::location::LOCATIONS;

    #[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
    pub struct ScheduleCourseTimeV4 {
        pub times: Vec<CourseTime>,
    }

    impl ScheduleCourseTimeV4 {
        /// v4 的课表都是只有原有 35 个点时存的，教室名当时对上的一定是这 35 个之一，
        /// 所以只拿这 35 个点反查校区再投票（新加的点不参与，免得改变旧数据的含义）。
        pub fn vote_campus(&self) -> (Option<Region>, [usize; 3]) {
            vote_campus(self.times.iter().filter_map(|t| {
                t.location
                    .location_str
                    .as_deref()
                    .and_then(|name| LOCATIONS.query_legacy(name))
                    .map(|loc| loc.region)
            }))
        }

        /// 迁到 v5：课程原样保留，补上投票得出的校区。
        pub fn into_v5(self) -> ScheduleCourseTime {
            let (campus, _) = self.vote_campus();
            ScheduleCourseTime::with_campus(self.times, campus, false)
        }
    }
}

#[cfg(test)]
mod legacy_tests {
    use super::legacy::*;
    use super::*;

    const CFG: bincode::config::Configuration<
        bincode::config::LittleEndian,
        bincode::config::Fixint,
    > = bincode::config::standard().with_fixed_int_encoding();

    fn course(name: &str, room: Option<&str>) -> CourseTime {
        let start = ClockTime::new(14, 30);
        let end = ClockTime::new(16, 10);
        CourseTime {
            name: name.into(),
            class_code: "B1".into(),
            location: Arc::new(LocationStore::from(room.map(str::to_string))),
            start,
            end,
            time_bitmap: TimeBitMap::from_range(start, end),
            week_mask: BitField32::new(0b1111),
            day: Weekday::Wednesday,
        }
    }

    /// v4 存量数据必须还能原样读出来、迁到 v5 不丢课。
    #[test]
    fn v4_rows_decode_and_migrate() {
        let old = ScheduleCourseTimeV4 {
            times: vec![
                course("复变函数", Some("学武楼C201")),
                course("数据结构", Some("黄朝阳楼105")),
                course("体育", None),
            ],
        };
        let bytes = bincode::serde::encode_to_vec(&old, CFG).unwrap();
        let (decoded, _): (ScheduleCourseTimeV4, usize) =
            bincode::serde::decode_from_slice(&bytes, CFG).unwrap();
        assert_eq!(decoded, old);

        let v5 = decoded.into_v5();
        assert_eq!(v5.campus, Some(Region::XiangAn));
        assert!(!v5.campus_from_jw);
        assert_eq!(v5.times.len(), 3);
        assert_eq!(v5.times[0].name, "复变函数");
        assert_eq!(v5.times[0].class_code, "B1");
        assert_eq!(
            v5.times[0].location.location_str.as_deref(),
            Some("学武楼C201")
        );
        assert_eq!(v5.times[0].location.pos.as_ref().unwrap().name, "学武");
        assert_eq!(v5.times[2].location.location_str, None);
    }

    /// v5 写进去再读出来要一样（含校区）。
    #[test]
    fn v5_round_trip() {
        let v5 = ScheduleCourseTime::with_campus(
            vec![course("马原", Some("成智楼101"))],
            Some(Region::SiMing),
            true,
        );
        let bytes = bincode::serde::encode_to_vec(&v5, CFG).unwrap();
        let (decoded, _): (ScheduleCourseTime, usize) =
            bincode::serde::decode_from_slice(&bytes, CFG).unwrap();
        assert_eq!(decoded, v5);
        // 解码时按校区重算坐标：思明的成智楼，不是翔安的。
        assert_eq!(
            decoded.times[0].location.pos.as_ref().unwrap().region,
            Region::SiMing
        );
    }

    /// 新结构体解不了 v4 字节——这正是必须分表的原因。
    #[test]
    fn v5_cannot_decode_v4_bytes() {
        let old = ScheduleCourseTimeV4 {
            times: vec![course("线性代数", Some("学武楼C201"))],
        };
        let bytes = bincode::serde::encode_to_vec(&old, CFG).unwrap();
        let res: Result<(ScheduleCourseTime, usize), _> =
            bincode::serde::decode_from_slice(&bytes, CFG);
        assert!(res.is_err());
    }

    #[test]
    fn vote_majority_tie_and_empty() {
        use Region::*;
        assert_eq!(
            vote_campus([XiangAn, XiangAn, SiMing].into_iter()),
            (Some(XiangAn), [1, 2, 0])
        );
        assert_eq!(vote_campus([XiangAn, SiMing].into_iter()).0, None);
        assert_eq!(vote_campus(std::iter::empty()).0, None);
    }

    /// 只看原有 35 个点：思明的课排在海韵，投出来是思明。
    #[test]
    fn v4_vote_uses_legacy_points_only() {
        let old = ScheduleCourseTimeV4 {
            times: vec![
                course("a", Some("海韵教学楼101")),
                course("b", Some("庄汉水楼201")),
                // 新加的点（芙蓉10）不参与投票
                course("c", Some("芙蓉10")),
            ],
        };
        assert_eq!(old.vote_campus(), (Some(Region::SiMing), [2, 0, 0]));
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ScheduleTable {
    pub shape: ScheduleTimeShape,
    pub course: ScheduleCourseTime,
}

impl ScheduleTable {
    pub fn new(time_data: ScheduleTime, course_data: Schedule) -> Result<Self> {
        Ok(Self {
            shape: ScheduleTimeShape::new(time_data)?,
            course: ScheduleCourseTime::new(course_data, None)?,
        })
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
pub struct BitField32(pub u32);

impl BitField32 {
    /// 获取第 i 位是否为真 (i 从 0 开始)
    ///
    /// # 安全性
    /// 如果 i >= 32，在 Debug 模式下会 panic，在 Release 模式下会触发位移溢出（通常结果为 false）
    #[inline(always)]
    pub fn get_bit(&self, i: u8) -> bool {
        // 将 1 左移 i 位，然后与原值进行“位与”运算
        // 如果结果不为 0，说明该位为 1
        (self.0 & (1 << i)) != 0
    }

    #[inline(always)]
    pub fn new(val: u32) -> Self {
        Self(val)
    }

    /// 设置第 i 位为真
    #[inline(always)]
    pub fn set_bit(&mut self, i: u8) {
        self.0 |= 1 << i;
    }

    /// 清除第 i 位
    #[inline(always)]
    pub fn clear_bit(&mut self, i: u8) {
        self.0 &= !(1 << i);
    }
}

static TIME_ZONE: chrono::FixedOffset = chrono::FixedOffset::east_opt(8 * 3600).unwrap();

impl ClockTime {
    pub fn now() -> Self {
        let now = chrono::Utc::now().with_timezone(&TIME_ZONE);
        Self::new(now.hour() as u8, now.minute() as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::xmu_service::testenv;
    use crate::api::{
        storage::ColdTable,
        xmu_service::jw::{ScheduleList, ScheduleListRequest},
    };

    #[tokio::test(flavor = "multi_thread")]
    async fn test_schedule_course_time_save() {
        let Some(castgc) = testenv::castgc() else {
            testenv::note_skipped(module_path!(), testenv::CASTGC_ENV);
            return;
        };
        let data = ScheduleListRequest {};
        let schedule_list = ScheduleList::call(castgc, &data).await.unwrap();
        let schedule = Schedule::get(castgc, &schedule_list.datas.kfdxnxqcx.rows[0])
            .await
            .unwrap();

        let data = ScheduleCourseTime::new(schedule, None).unwrap();
        println!("ScheduleCourseTime created successfully: {:?}", data);

        let json_str = serde_json::to_string(&data).unwrap();
        println!("Serialized ScheduleCourseTime to JSON: {}", json_str);
        let deserialized: ScheduleCourseTime = serde_json::from_str(&json_str).unwrap();
        println!(
            "Deserialized ScheduleCourseTime from JSON: {:?}",
            deserialized
        );
        assert_eq!(data, deserialized);

        println!("Testing ScheduleCourseTime creation...");
        let table = ColdTable::<i64, ScheduleCourseTime>::new("logic_command_sign_time_v2");
        println!("Inserting schedule course time data into cold table...");
        table.insert(&2218870695, &data).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn test_schedule_course_time_load() {
        let table = ColdTable::<i64, ScheduleCourseTime>::new("logic_command_sign_time_v2");
        println!("Loading schedule course time data from cold table...");
        // 这条数据由上面的 save 测试写入（需要 CASTGC），没有就跳过。
        // 这里原先调用 process::exit(0) —— 那会直接干掉整个测试进程，
        // 后面的用例一个都不会执行，cargo test 还会显示成功。
        match table.get(&2218870695) {
            Ok(Some(data)) => println!("ScheduleCourseTime loaded successfully: {data:?}"),
            Ok(None) => {
                println!("[skip] 冷存储里没有课表数据，请先跑 test_schedule_course_time_save")
            }
            Err(e) => println!("[skip] 读取冷存储失败: {e}"),
        }
    }
}

#[cfg(test)]
mod watch_window_tests {
    use super::*;

    fn course(start: (u8, u8), end: (u8, u8)) -> CourseTime {
        let start = ClockTime::new(start.0, start.1);
        let end = ClockTime::new(end.0, end.1);
        CourseTime {
            name: "测试课".into(),
            class_code: "202620271U1030480002202".into(),
            location: Arc::new(LocationStore::from(None)),
            start,
            end,
            time_bitmap: TimeBitMap::from_range(start, end),
            week_mask: BitField32::new(0b1),
            day: Weekday::Monday,
        }
    }

    /// 蹲守窗口＝这门课自己的上课时间前后各十分钟。
    /// 14:30-16:10 的课 => 14:20-16:20。
    #[test]
    fn watch_window_is_course_time_plus_ten_minutes_each_side() {
        let c = course((14, 30), (16, 10));
        let w = c.watch_window();

        assert!(!w.is_active(ClockTime::new(14, 19)), "14:19 还没到");
        assert!(w.is_active(ClockTime::new(14, 20)), "14:20 应当开始蹲守");
        assert!(w.is_active(ClockTime::new(14, 30)), "上课中");
        assert!(w.is_active(ClockTime::new(16, 9)), "下课前");
        assert!(w.is_active(ClockTime::new(16, 19)), "16:19 还在窗口内");
        assert!(!w.is_active(ClockTime::new(16, 21)), "16:21 已经结束");
    }

    /// 窗口是**每门课各自**的，不是把一天的课并成一张表：
    /// 两节课中间的空档不该被算成在上课。
    #[test]
    fn gap_between_two_courses_is_not_watched() {
        let morning = course((8, 0), (9, 40));
        let afternoon = course((14, 30), (16, 10));

        assert!(!morning.watch_window().is_active(ClockTime::new(12, 0)));
        assert!(!afternoon.watch_window().is_active(ClockTime::new(12, 0)));
    }

    #[test]
    fn is_watching_respects_day_and_week_mask() {
        let mut c = course((14, 30), (16, 10));
        c.week_mask = BitField32::new(0b101); // 第 1、3 周
        let now = ClockTime::new(15, 0);

        assert!(c.is_watching(1, &Weekday::Monday, now));
        assert!(!c.is_watching(2, &Weekday::Monday, now), "第 2 周没这门课");
        assert!(c.is_watching(3, &Weekday::Monday, now));
        assert!(!c.is_watching(1, &Weekday::Tuesday, now), "星期对不上");
        assert!(
            !c.is_watching(0, &Weekday::Monday, now),
            "周次为 0 视为未知"
        );
    }
}
