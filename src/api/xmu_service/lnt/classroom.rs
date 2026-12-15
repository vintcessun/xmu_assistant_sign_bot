use crate::abi::utils::SmartJsonExt;
use crate::api::xmu_service::lnt::exams::Exams;
use anyhow::Ok;
use helper::lnt_get_api;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Classroom {
    #[serde(default)]
    pub finish_at: Option<String>,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub id: i64,
    #[serde(default)]
    pub start_at: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub status: String,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub r#type: String,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub is_in_progress: bool,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub is_answer_announced: bool,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub subjects_count: i64,
}

impl Classroom {
    pub fn is_quiz(&self) -> bool {
        self.r#type.is_empty() || self.r#type == "classroom"
    }

    pub fn type_label(&self) -> &'static str {
        match self.r#type.as_str() {
            "" | "classroom" => "随堂测试(课堂互动)",
            "feedback" => "课堂反馈(课堂互动)",
            _ => "课堂互动",
        }
    }

    pub fn status_label(&self) -> &str {
        if self.is_in_progress || self.status == "start" {
            "进行中"
        } else {
            match self.status.as_str() {
                "finish" => "已结束",
                "none" | "" => "未开始",
                other => other,
            }
        }
    }

    pub fn format_start_at(&self) -> String {
        self.start_at
            .as_deref()
            .and_then(Exams::format_rfc3339_beijing)
            .or_else(|| {
                self.created_at
                    .as_deref()
                    .and_then(Exams::format_rfc3339_beijing)
            })
            .unwrap_or_else(|| "未设置".to_string())
    }

    pub fn format_finish_at(&self) -> String {
        if let Some(formatted) = self
            .finish_at
            .as_deref()
            .and_then(Exams::format_rfc3339_beijing)
        {
            return formatted;
        }
        if self.is_in_progress || self.status == "start" {
            "进行中（未结束）".to_string()
        } else {
            "未设置".to_string()
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct ClassroomListResponse {
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub classrooms: Vec<Classroom>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct CourseInteraction {
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub id: i64,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub r#type: String,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub status: String,
    #[serde(default)]
    pub start_at: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub end_time: Option<String>,
}

impl CourseInteraction {
    pub fn type_label(&self) -> &'static str {
        match self.r#type.as_str() {
            "select_student" => "课堂选人",
            "select_group" => "小组提问",
            "race_answer" => "课堂抢答",
            "vote" => "课堂投票",
            "danmu" => "课堂弹幕",
            _ => "课堂互动",
        }
    }

    pub fn format_start_at(&self) -> String {
        self.start_at
            .as_deref()
            .and_then(Exams::format_rfc3339_beijing)
            .or_else(|| {
                self.created_at
                    .as_deref()
                    .and_then(Exams::format_rfc3339_beijing)
            })
            .unwrap_or_else(|| "未设置".to_string())
    }

    pub fn format_end_time(&self) -> String {
        self.end_time
            .as_deref()
            .and_then(Exams::format_rfc3339_beijing)
            .unwrap_or_else(|| "未设置".to_string())
    }

    pub fn status_label(&self) -> &str {
        match self.status.as_str() {
            "start" => "进行中",
            "finish" => "已结束",
            "none" => "未开始",
            "" => {
                if self.end_time.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                    "已结束"
                } else {
                    "已发起"
                }
            }
            other => other,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct CourseInteractionsResponse {
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub interactions: Vec<CourseInteraction>,
}

#[lnt_get_api(
    ClassroomListResponse,
    "https://lnt.xmu.edu.cn/api/courses/{id:i64}/classroom-list"
)]
pub struct ClassroomList;

#[lnt_get_api(
    Classroom,
    "https://lnt.xmu.edu.cn/api/classroom-exams/{classroom_id:i64}"
)]
pub struct ClassroomExams;

#[lnt_get_api(
    CourseInteractionsResponse,
    "https://lnt.xmu.edu.cn/api/courses/{course_id:i64}/interactions"
)]
pub struct CourseInteractions;

#[cfg(test)]
mod tests {
    use crate::api::xmu_service::login::castgc_get_session;
    use crate::api::xmu_service::testenv;

    use super::*;
    use anyhow::Result;

    #[tokio::test(flavor = "multi_thread")]
    async fn test() -> Result<()> {
        let Some(castgc) = testenv::castgc() else {
            return testenv::skipped(module_path!());
        };
        let session = castgc_get_session(castgc).await?;
        let data = ClassroomList::get(&session, 53785).await?;
        println!("ClassroomList: {:?}", data);
        let data = ClassroomExams::get(&session, 2776).await?;
        println!("ClassroomExams: {:?}", data);
        Ok(())
    }

    #[test]
    fn test_deserialize_in_progress_and_unstarted_classrooms() {
        let raw = r#"{
            "classrooms": [
                {
                    "id": 21924,
                    "title": "2026-12-15随堂测试",
                    "status": "start",
                    "type": "classroom",
                    "is_in_progress": true,
                    "is_answer_announced": false,
                    "start_at": "2026-12-15T07:10:51Z",
                    "finish_at": null,
                    "subjects_count": 5
                },
                {
                    "id": 21925,
                    "title": "课前未开始测试",
                    "status": "none",
                    "type": "classroom",
                    "start_at": null,
                    "finish_at": null
                },
                {
                    "id": 21702,
                    "title": "2026-12-8随堂测试",
                    "status": "finish",
                    "type": "classroom",
                    "start_at": "2026-12-08T06:30:00Z",
                    "finish_at": "2026-12-08T06:45:00Z"
                }
            ]
        }"#;
        let parsed: ClassroomListResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.classrooms.len(), 3);

        let active = &parsed.classrooms[0];
        assert!(active.is_quiz());
        assert_eq!(active.status_label(), "进行中");
        assert_eq!(active.format_start_at(), "2026-12-15 15:10:51");
        assert_eq!(active.format_finish_at(), "进行中（未结束）");

        let unstarted = &parsed.classrooms[1];
        assert_eq!(unstarted.status_label(), "未开始");
        assert_eq!(unstarted.format_start_at(), "未设置");
        assert_eq!(unstarted.format_finish_at(), "未设置");

        let finished = &parsed.classrooms[2];
        assert_eq!(finished.status_label(), "已结束");
        assert_eq!(finished.format_start_at(), "2026-12-08 14:30:00");
        assert_eq!(finished.format_finish_at(), "2026-12-08 14:45:00");
    }

    #[test]
    fn test_deserialize_course_interactions() {
        let raw = r#"{
            "interactions": [
                {
                    "id": 901,
                    "title": "关于设计模式的课堂投票",
                    "type": "vote",
                    "created_at": "2026-12-15T06:05:00Z",
                    "end_time": null
                }
            ]
        }"#;
        let parsed: CourseInteractionsResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.interactions.len(), 1);
        assert_eq!(parsed.interactions[0].type_label(), "课堂投票");
        assert_eq!(parsed.interactions[0].format_start_at(), "2026-12-15 14:05:00");
    }
}
