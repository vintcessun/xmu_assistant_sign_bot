use crate::abi::utils::SmartJsonExt;
use helper::lnt_get_api;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    OnCall,
    Absent,
    /// 请假（`on_leave`）等其他状态。不收的话名单里有人请假，整个响应都会解析失败。
    #[serde(other)]
    Other,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct StudentDetail {
    pub status: Status,
    /// 雷达签到时离老师的距离（米）。只有签上的人才有，没签上的一律是 null。
    #[serde(default)]
    pub distance: Option<f64>,
    /// 对应 `/api/profile` 的 `id`。
    #[serde(default)]
    pub student_id: Option<i64>,
    //pub comment: Option<Value>,
    //pub department: Option<Value>,
    //pub grade: Option<Value>,
    //pub klass: Option<Value>,
    //pub name: Option<Value>,
    //pub nickname: Option<Value>,
    //pub rollcall_status: Option<Value>,
    //pub status_detail: Option<Value>,
    //pub updated_at: Option<Value>,
    //pub user_no: Option<Value>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct StudentRollcallsResponse {
    pub number_code: Option<String>,
    pub student_rollcalls: Vec<StudentDetail>,
    //pub comment: Option<Value>,
    //pub end_time: Option<Value>,
    //pub external_api_key_id: Option<Value>,
    //pub is_number: Option<Value>,
    //pub is_radar: Option<Value>,
    //pub published_at: Option<Value>,
    //pub scored: Option<Value>,
    //pub section: Option<Value>,
    //pub status: Option<Value>,
    //pub title: Option<Value>,
    //pub r#type: Option<Value>,
}

#[lnt_get_api(
    StudentRollcallsResponse,
    "https://lnt.xmu.edu.cn/api/rollcall/{rollcall_id:i64}/student_rollcalls"
)]
pub struct StudentRollcalls;

#[cfg(test)]
mod parse_tests {
    use super::*;

    #[test]
    fn on_leave_and_distance_parse() {
        let data: StudentRollcallsResponse = serde_json::from_str(
            r#"{"number_code":null,"student_rollcalls":[
                {"status":"on_call","distance":6.17,"student_id":1},
                {"status":"absent","distance":null,"student_id":2},
                {"status":"on_leave","student_id":3}]}"#,
        )
        .unwrap();
        let s = &data.student_rollcalls;
        assert_eq!(s[0].distance, Some(6.17));
        assert_eq!(s[1].distance, None);
        assert_eq!(s[2].status, Status::Other);
    }
}

#[cfg(test)]
mod tests {
    use crate::api::xmu_service::login::castgc_get_session;
    use crate::api::xmu_service::testenv;

    use super::*;
    use anyhow::Result;

    #[tokio::test]
    async fn test() -> Result<()> {
        let Some(castgc) = testenv::castgc() else {
            return testenv::skipped(module_path!());
        };
        let session = castgc_get_session(castgc).await?;
        let data = StudentRollcalls::get(&session, 114054).await?;
        println!("StudentRollcalls: {:?}", data);
        Ok(())
    }
}
