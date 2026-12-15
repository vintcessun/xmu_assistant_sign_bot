use std::fmt::Display;

use crate::{
    abi::utils::SmartJsonExt,
    api::{
        network::SessionClient,
        xmu_service::lnt::html::{HtmlParseResult, html_to_message_and_markdown},
    },
};
use anyhow::{Ok, Result};
use futures::{FutureExt, future::BoxFuture};
use helper::lnt_get_api;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SubjectType {
    #[default]
    SingleSelection,   //单选题
    MultipleSelection, //多选题
    TrueOrFalse,       //判断题
    FillInBlank,       //填空题
    ShortAnswer,       //简答题
    ParagraphDesc,     //段落说明
    Analysis,          //综合题
    Cloze,             //完形填空
    Matching,          //配对题
    Media,             //听力题
    Text,              //纯文本
    Image,             //图片
    #[serde(other)]
    Unknown,
}

impl Display for SubjectType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            SubjectType::SingleSelection => "单选题",
            SubjectType::MultipleSelection => "多选题",
            SubjectType::TrueOrFalse => "判断题",
            SubjectType::FillInBlank => "填空题",
            SubjectType::ShortAnswer => "简答题",
            SubjectType::ParagraphDesc => "段落说明",
            SubjectType::Analysis => "综合题",
            SubjectType::Cloze => "完形填空",
            SubjectType::Matching => "配对题",
            SubjectType::Media => "听力题",
            SubjectType::Text => "纯文本",
            SubjectType::Image => "图片",
            SubjectType::Unknown => "其他题型",
        };
        write!(f, "{s}")
    }
}

pub(crate) fn deserialize_flexible_string<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = Option::<serde_json::Value>::deserialize(deserializer)?;
    std::result::Result::Ok(match val {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(s)) => s,
        Some(other) => other.to_string(),
    })
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct SubjectOption {
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub content: String,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub r#type: SubjectType,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub id: i64,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub sort: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Subject {
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub description: String,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub options: Vec<SubjectOption>,
    #[serde(default, deserialize_with = "deserialize_flexible_string")]
    pub point: String,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub sub_subjects: Vec<Subject>,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub r#type: SubjectType,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub id: i64,
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub sort: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct DistributeResponse {
    #[serde(default, deserialize_with = "crate::abi::utils::null_to_default")]
    pub subjects: Vec<Subject>,
    //pub exam_paper_instance_id: IgnoredAny,
}

async fn get_problem_message_content_plain(
    subject: &Subject,
    display_index: usize,
    client: SessionClient,
) -> Result<HtmlParseResult> {
    let message_type = format!("{}", subject.r#type);
    let sort = if subject.sort > 0 {
        subject.sort + 1
    } else {
        (display_index + 1) as i64
    };
    let mut ret = HtmlParseResult::new();

    let prefix = format!("{sort}. ({message_type}) ");
    ret.text(prefix);

    let description_content =
        html_to_message_and_markdown(&subject.description, client.clone()).await?;
    ret.extend(description_content);

    ret.text("\n\n");

    let all_zero_opt_sort =
        subject.options.len() > 1 && subject.options.iter().all(|o| o.sort == 0);
    for (opt_idx, option) in subject.options.iter().enumerate() {
        let opt_pos = if all_zero_opt_sort || option.sort < 0 {
            opt_idx as u8
        } else {
            option.sort as u8
        };
        let option_chr = (b'A' + (opt_pos % 26)) as char;
        let option_prefix = format!("{option_chr}. ");
        ret.text(option_prefix);

        let option_content = html_to_message_and_markdown(&option.content, client.clone()).await?;
        ret.extend(option_content);

        ret.text('\n');
    }

    Ok(ret)
}

fn get_problem_message_content(
    subject: &Subject,
    display_index: usize,
    client: SessionClient,
) -> BoxFuture<'_, Result<HtmlParseResult>> {
    async move {
        if subject.sub_subjects.is_empty() {
            get_problem_message_content_plain(subject, display_index, client).await
        } else {
            let mut ret = HtmlParseResult::new();

            let message_type = format!("{}", subject.r#type);

            ret.text(format!(
                "------------------\n{message_type} 开始\n------------------"
            ));

            let this_problem =
                get_problem_message_content_plain(subject, display_index, client.clone()).await?;
            ret.extend(this_problem);

            for (sub_idx, sub) in subject.sub_subjects.iter().enumerate() {
                let sub_problem: HtmlParseResult =
                    get_problem_message_content(sub, sub_idx, client.clone()).await?;
                ret.extend(sub_problem);
            }

            ret.text(format!(
                "------------------\n{message_type} 结束\n------------------"
            ));

            Ok(ret)
        }
    }
    .boxed()
}

impl DistributeResponse {
    pub async fn parse(&self, client: SessionClient) -> Result<HtmlParseResult> {
        let mut ret = HtmlParseResult::new();

        for (idx, subject) in self.subjects.iter().enumerate() {
            let problem_content = get_problem_message_content(subject, idx, client.clone()).await?;
            ret.node_message(problem_content);
        }

        Ok(ret)
    }
}

#[lnt_get_api(
    DistributeResponse,
    "https://lnt.xmu.edu.cn/api/exams/{exam_id:i64}/distribute"
)]
pub struct Distribute;

#[cfg(test)]
mod tests {
    use crate::api::xmu_service::login::castgc_get_session;
    use crate::api::xmu_service::testenv;

    use super::*;
    use anyhow::Result;

    #[tokio::test]
    async fn test() -> Result<()> {
        // 写死的考试 id 71211 已经 404，需要换成一个当前有效的 id 才能验证。
        if !testenv::stale_enabled() {
            return testenv::skipped_stale(module_path!());
        }
        let Some(castgc) = testenv::castgc() else {
            return testenv::skipped(module_path!());
        };
        let session = castgc_get_session(castgc).await?;
        let data = Distribute::get(&session, 71211).await?;
        println!("MyCourses: {:?}", data);
        Ok(())
    }
}
