use crate::abi::utils::SmartJsonExt;
use helper::lnt_get_api;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct HomeworkActivityStatus {
    pub id: i64,
    #[serde(default)]
    pub status_code: String,
    #[serde(default)]
    pub status: String,
}

impl HomeworkActivityStatus {
    /// 学生是否已完成该作业提交（含正常提交 `submitted` 与已完成补交 `makeUp`；
    /// 未交 `unsubmit`、要求补交 `askedMakeUp`/`needMakeup`、打回重做 `redo` 均视为未提交）。
    pub fn is_submitted(&self) -> bool {
        matches!(
            self.status_code.trim(),
            "submitted" | "makeUp" | "scored" | "resubmitted"
        ) || matches!(self.status.trim(), "已交" | "已提交" | "补交" | "已批改")
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct HomeworkSubmissionStatusResponse {
    #[serde(default)]
    pub homework_activities: Vec<HomeworkActivityStatus>,
}

impl HomeworkSubmissionStatusResponse {
    pub fn is_homework_submitted(&self, homework_id: i64) -> bool {
        self.homework_activities
            .iter()
            .any(|item| item.id == homework_id && item.is_submitted())
    }
}

#[lnt_get_api(
    HomeworkSubmissionStatusResponse,
    "https://lnt.xmu.edu.cn/api/course/{course_id:i64}/homework/submission-status"
)]
pub struct HomeworkSubmissionStatus;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_homework_submission_statuses() {
        let json = r#"{
            "homework_activities": [
                {
                    "id": 1052058,
                    "homework_type": "normal",
                    "is_announce_score_time_passed": false,
                    "score": null,
                    "status": "已交",
                    "status_code": "submitted"
                },
                {
                    "id": 1052532,
                    "homework_type": "normal",
                    "is_announce_score_time_passed": false,
                    "score": null,
                    "status": "未交",
                    "status_code": "unsubmit"
                },
                {
                    "id": 1052600,
                    "homework_type": "normal",
                    "is_announce_score_time_passed": true,
                    "score": "95.0",
                    "status": "补交",
                    "status_code": "makeUp"
                },
                {
                    "id": 1052700,
                    "homework_type": "normal",
                    "is_announce_score_time_passed": false,
                    "score": null,
                    "status": "要求补交",
                    "status_code": "askedMakeUp"
                },
                {
                    "id": 1052800,
                    "homework_type": "normal",
                    "is_announce_score_time_passed": false,
                    "score": null,
                    "status": "打回重做",
                    "status_code": "redo"
                }
            ]
        }"#;

        let parsed: HomeworkSubmissionStatusResponse = serde_json::from_str(json).unwrap();
        assert!(parsed.is_homework_submitted(1052058));
        assert!(!parsed.is_homework_submitted(1052532));
        assert!(parsed.is_homework_submitted(1052600));
        assert!(!parsed.is_homework_submitted(1052700));
        assert!(!parsed.is_homework_submitted(1052800));
        assert!(!parsed.is_homework_submitted(9999999));
    }
}
