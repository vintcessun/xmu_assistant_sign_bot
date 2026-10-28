use crate::api::xmu_service::jw::Weekday;
use arc_swap::ArcSwapOption;
use chrono::{Datelike, NaiveDate};
use num_traits::FromPrimitive;
use std::sync::{Arc, LazyLock};
use tracing::{info, warn};

//NOTICE: 学期第一天。它决定"今天是第几周"，错了整天的课都会对不上，是签到功能的命脉。
//
// 优先使用校历的当前学期教学周一，其次使用 LNT 推算值，最后使用此常量。
static FALLBACK_START_DATE: NaiveDate = NaiveDate::from_ymd_opt(2026, 9, 7).unwrap();

/// 运行时推算出来的学期第一天；未推算出来时为空，取值回落到 [`FALLBACK_START_DATE`]。
static SEMESTER_START: LazyLock<ArcSwapOption<NaiveDate>> = LazyLock::new(ArcSwapOption::empty);

/// 当前生效的学期第一天。
pub fn semester_start() -> NaiveDate {
    let inferred = SEMESTER_START.load();
    select_semester_start(
        crate::api::xmu_service::calendar::semester_monday_on(today_date()),
        inferred.as_ref().map(|d| **d),
    )
}

fn select_semester_start(calendar: Option<NaiveDate>, inferred: Option<NaiveDate>) -> NaiveDate {
    calendar.or(inferred).unwrap_or(FALLBACK_START_DATE)
}

/// 用推算出来的学期第一天覆盖兜底值。
///
/// 传进来的日期会被**对齐到所在周的周一**：`get_week_number` 是按"距起点的天数 % 7"
/// 推星期几的，起点不是周一的话整张课表的星期都会错位。
/// 顺带做一次合理性检查，明显离谱的值宁可不用，继续走兜底。
pub fn set_semester_start(date: NaiveDate) -> Option<NaiveDate> {
    let today = chrono::Utc::now().with_timezone(&TIME_ZONE).date_naive();
    let ahead = date.signed_duration_since(today).num_days();
    // 学期第一天不该在未来太远，也不该是半年前的陈年数据。
    if !(-220..=30).contains(&ahead) {
        warn!(
            candidate = %date,
            today = %today,
            "推算出的学期第一天不合理，继续使用兜底值"
        );
        return None;
    }
    let monday = date - chrono::Duration::days(date.weekday().num_days_from_monday() as i64);
    let previous = semester_start();
    SEMESTER_START.store(Some(Arc::new(monday)));
    if previous != monday {
        info!(
            semester_start = %monday,
            previous = %previous,
            "LNT 学期起始候选已更新（校历优先）"
        );
    }
    Some(monday)
}

//NOTICE: 使用北京时间对准
pub static TIME_ZONE: chrono::FixedOffset = chrono::FixedOffset::east_opt(8 * 3600).unwrap();

fn get_week_number(start_date: NaiveDate, target_date: NaiveDate) -> (i32, Weekday) {
    let duration = target_date.signed_duration_since(start_date);
    let days = duration.num_days();
    let ret_week = if days >= 0 {
        (days / 7) as i32 + 1
    } else {
        (days / 7) as i32
    };

    (
        ret_week,
        Weekday::from_i32(((days % 7) as i32 + 7) % 7 + 1).unwrap(),
    )
}

/// 今天是哪一天（北京时间）。
///
/// 周次/星期由 [`get_today`] 给，但校历判定（放假、调休）要的是**日期**本身，
/// 见 [`crate::api::xmu_service::calendar`]。
pub fn today_date() -> NaiveDate {
    chrono::Utc::now().with_timezone(&TIME_ZONE).date_naive()
}

pub fn get_today() -> (i32, Weekday) {
    get_week_number(semester_start(), today_date())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_precedes_lnt_and_fallback() {
        use crate::api::xmu_service::calendar::{Calendar, fallback_calendar};
        let date = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let cal = fallback_calendar();
        let monday = date(2026, 9, 7);
        let lnt = date(2026, 8, 31);
        for day in [date(2026, 9, 6), monday, date(2026, 9, 14)] {
            assert_eq!(
                select_semester_start(cal.semester_monday_on(day), Some(lnt)),
                monday
            );
        }
        assert_eq!(get_week_number(monday, monday), (1, Weekday::Monday));
        assert_eq!(
            get_week_number(monday, date(2026, 9, 14)),
            (2, Weekday::Monday)
        );
        // 周一习概、周二数据结构实验、周三汇编实验的单双周均按第 8 周判断。
        for (day, weekday) in [
            (26, Weekday::Monday),
            (27, Weekday::Tuesday),
            (28, Weekday::Wednesday),
        ] {
            assert_eq!(get_week_number(monday, date(2026, 10, day)), (8, weekday));
        }
        assert_eq!(
            cal.semester_monday_on(date(2027, 2, 15)),
            Some(date(2027, 2, 15))
        );
        assert_eq!(
            cal.semester_monday_on(date(2027, 6, 14)),
            Some(date(2027, 6, 14))
        );
        assert_eq!(cal.semester_monday_on(date(2027, 1, 20)), None);
        assert_eq!(
            select_semester_start(Calendar::default().semester_monday_on(monday), Some(lnt)),
            lnt
        );
        assert_eq!(select_semester_start(None, None), FALLBACK_START_DATE);
    }

    #[test]
    fn test_get_week_number() {
        let start_date = NaiveDate::from_ymd_opt(2026, 9, 7).unwrap();
        let target_date = NaiveDate::from_ymd_opt(2026, 9, 14).unwrap(); // 第一周的下一周
        assert_eq!(
            get_week_number(start_date, target_date),
            (2, Weekday::Monday)
        );
    }

    #[test]
    fn test_get_today() {
        let today = chrono::Utc::now().with_timezone(&TIME_ZONE).date_naive();
        let duration = today.signed_duration_since(semester_start());
        let days = duration.num_days();
        println!("今天是 {} 天后", days);

        let (week_number, day_number) = get_today();
        println!("今天是第 {} 周，{}", week_number, day_number);
    }
}
