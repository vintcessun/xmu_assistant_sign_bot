use crate::abi::utils::SmartJsonExt;
use helper::lnt_get_api;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct TimetableRollcall {
    pub id: i64,
    pub number_code: Option<String>,
    //pub course: IgnoredAny,
    //pub rollcall_time: IgnoredAny,
    //pub end_time: IgnoredAny,
    //pub is_number: IgnoredAny,
    //pub status: IgnoredAny,
    //pub student_rollcalls: IgnoredAny,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct TimetableRollcallsResponse {
    pub rollcalls: Vec<TimetableRollcall>,
}

/// 按课程和日期列出签到；`student_rollcalls` 不再返回 `number_code` 后，签到码从这里拿。
/// `rollcall_date` 形如 `2026-09-10`。
#[lnt_get_api(
    TimetableRollcallsResponse,
    "https://lnt.xmu.edu.cn/api/timetable_rollcalls?course_ids={course_id:i64}&rollcall_date={rollcall_date:&str}"
)]
pub struct TimetableRollcalls;

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn parse_number_code() -> Result<()> {
        let data = r#"{"rollcalls":[{"id":143343,"course":{"id":71418,"name":"数据结构"},"rollcall_time":"2025-09-02T23:57:44Z","end_time":"2025-09-03T00:02:44Z","is_number":true,"number_code":"3195","status":"finished","student_rollcalls":[{"id":1,"status":"on_call","student_id":2}]}]}"#;
        let data: TimetableRollcallsResponse = serde_json::from_str(data)?;
        assert_eq!(data.rollcalls[0].id, 143343);
        assert_eq!(data.rollcalls[0].number_code.as_deref(), Some("3195"));
        Ok(())
    }
}
