use crate::{
    abi::utils::SmartJsonExt,
    api::{
        network::SessionClient,
        xmu_service::lnt::{
            distribute::DistributeResponse,
            html::HtmlParseResult,
            submissions_id::{
                Subject, SubmissionResponse, get_problem_message_content_indexed,
            },
        },
    },
};
use anyhow::{Ok, Result};
use helper::lnt_get_api;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct ClassroomSubjectResponse {
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub subjects: Vec<Subject>,
}

#[lnt_get_api(
    ClassroomSubjectResponse,
    "https://lnt.xmu.edu.cn/api/classroom/{classroom_id:i64}/subject"
)]
pub struct ClassroomSubject;

/// 学生在随堂测试进行中（`status != "finish"`）时拉取题面的接口。
#[lnt_get_api(
    DistributeResponse,
    "https://lnt.xmu.edu.cn/api/classroom/{classroom_id:i64}/distribute"
)]
pub struct ClassroomDistribute;

/// 学生获取随堂测试作答结果与已公布答案的接口。
#[lnt_get_api(
    SubmissionResponse,
    "https://lnt.xmu.edu.cn/api/classroom/{classroom_id:i64}/result"
)]
pub struct ClassroomResult;

/// 互动教材（`activity.type == "interaction"`）题目列表接口。
#[lnt_get_api(
    ClassroomSubjectResponse,
    "https://lnt.xmu.edu.cn/api/interaction-activities/{activity_id:i64}/subjects"
)]
pub struct InteractionSubjects;

/// 互动教材（`activity.type == "interaction"`）学生提交与答案接口。
#[lnt_get_api(
    SubmissionResponse,
    "https://lnt.xmu.edu.cn/api/interaction-activities/{activity_id:i64}/submission"
)]
pub struct InteractionSubmission;

impl ClassroomSubjectResponse {
    pub fn has_any_announced_answer(&self) -> bool {
        self.subjects.iter().any(Subject::has_announced_answer)
    }

    pub fn to_distribute_response(&self) -> DistributeResponse {
        DistributeResponse {
            subjects: self
                .subjects
                .iter()
                .map(Subject::to_distribute_subject)
                .collect(),
        }
    }

    pub async fn parse_questions_only(&self, client: SessionClient) -> Result<HtmlParseResult> {
        self.to_distribute_response().parse(client).await
    }

    pub async fn parse(&mut self, client: SessionClient) -> Result<HtmlParseResult> {
        let mut ret = HtmlParseResult::new();

        for (idx, subject) in self.subjects.iter_mut().enumerate() {
            let problem_content =
                get_problem_message_content_indexed(subject, idx, client.clone()).await?;
            ret.node_message(problem_content);
        }

        Ok(ret)
    }
}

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
        let mut data = ClassroomSubject::get(&session, 2776).await?;
        println!("ClassroomList: {:?}", data);
        let parsed = data.parse(SessionClient::new()).await?;
        println!("Parsed: {:?}", parsed);
        Ok(())
    }

    #[tokio::test]
    async fn test_classroom_and_interaction_tolerant_parsing() -> Result<()> {
        let subject_json = r#"{
            "subjects": [
                {
                    "id": 5001,
                    "type": "single_selection",
                    "description": "<p>阅读以下 Java 代码，违反了哪条设计原则？</p><pre><code>class Bird { void fly() {} }</code></pre>",
                    "point": 5,
                    "answer_explanation": null,
                    "wrong_explanation": null,
                    "options": [
                        {"id": 1, "content": "<p>里氏替换原则 (LSP)</p>", "type": "text"},
                        {"id": 2, "content": "<p>单一职责原则 (SRP)</p>", "type": "image"}
                    ]
                },
                {
                    "id": 5002,
                    "type": "cloze",
                    "description": "<p>完形填空题干</p>",
                    "point": null
                }
            ]
        }"#;

        let mut resp: ClassroomSubjectResponse = serde_json::from_str(subject_json)?;
        assert!(!resp.has_any_announced_answer());

        let q_only = resp.parse_questions_only(SessionClient::new()).await?;
        assert!(q_only.markdown.contains("1. (单选题)"));
        assert!(q_only.markdown.contains("class Bird { void fly() {} }"));
        assert!(q_only.markdown.contains("A. 里氏替换原则 (LSP)"));
        assert!(q_only.markdown.contains("B. 单一职责原则 (SRP)"));
        assert!(q_only.markdown.contains("2. (完形填空)"));
        assert!(!q_only.markdown.contains("本题答案"));

        let parsed_unannounced = resp.parse(SessionClient::new()).await?;
        assert!(parsed_unannounced.markdown.contains("本题答案: 暂未公布"));

        let result_json = r#"{
            "correct_answers_data": {
                "correct_answers": [
                    {"subject_id": 5001, "answer_option_ids": [1]}
                ]
            },
            "subjects_data": {
                "subjects": [
                    {
                        "id": 5001,
                        "type": "single_selection",
                        "description": "<p>LSP 测试题</p>",
                        "options": [
                            {"id": 1, "content": "<p>LSP</p>", "sort": 0},
                            {"id": 2, "content": "<p>OCP</p>", "sort": 1}
                        ]
                    }
                ]
            }
        }"#;
        let mut sub_resp: SubmissionResponse = serde_json::from_str(result_json)?;
        assert!(sub_resp.has_any_announced_answer());
        let parsed_ans = sub_resp.parse(SessionClient::new()).await?;
        assert!(parsed_ans.markdown.contains("本题答案: A"));
        Ok(())
    }
}
