use crate::api::{
    llm::tool::ask_as,
    network::SessionClient,
    xmu_service::lnt::{MyCourses, RecentlyVisitedCourses, my_courses::Course},
};
use anyhow::Result;
use genai::chat::{ChatMessage, MessageContent};
use helper::session_client_helper;
use llm_xml_caster::llm_prompt;
use serde::{Deserialize, Serialize};

#[llm_prompt]
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CourseChoiceResponse {
    #[prompt("如果找到符合要求的课程就返回课程ID; 如果没找到指定的课程就是 null")]
    pub course_id: Option<i64>,
}

const COURSE_CHOICE_RESPONSE_VALID_EXAMPLE: &str = r#"
<CourseChoiceResponse>
    <course_id>12345678</course_id>
</CourseChoiceResponse>"#;

#[derive(Debug, Serialize)]
struct PromptCourseItem<'a> {
    id: i64,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    semester: Option<&'a str>,
}

#[derive(Debug, Serialize)]
struct PromptCourseGroup<'a> {
    courses: Vec<PromptCourseItem<'a>>,
}

fn split_courses_by_semester(courses: &[Course]) -> (PromptCourseGroup<'_>, PromptCourseGroup<'_>) {
    let latest_sort = courses
        .iter()
        .filter_map(|c| c.semester.as_ref().map(|s| s.sort))
        .max();

    let mut current = Vec::new();
    let mut history = Vec::new();

    for c in courses {
        let item = PromptCourseItem {
            id: c.id,
            name: &c.name,
            semester: c.semester.as_ref().map(|s| s.code.as_str()),
        };
        if latest_sort.is_some() && c.semester.as_ref().map(|s| s.sort) == latest_sort {
            current.push(item);
        } else {
            history.push(item);
        }
    }

    (
        PromptCourseGroup { courses: current },
        PromptCourseGroup { courses: history },
    )
}

#[cfg(test)]
#[test]
fn test_course_choice_response_valid_example() {
    let parsed: CourseChoiceResponse =
        quick_xml::de::from_str(COURSE_CHOICE_RESPONSE_VALID_EXAMPLE).unwrap();
    assert_eq!(
        parsed,
        CourseChoiceResponse {
            course_id: Some(12345678)
        }
    );
}

#[cfg(test)]
#[test]
fn test_split_courses_by_semester_prioritizes_latest_sort() {
    use crate::api::xmu_service::lnt::my_courses::Semester;
    let courses = vec![
        Course {
            id: 1001,
            name: "面向对象程序设计".to_string(),
            course_code: "OLD".to_string(),
            semester: Some(Semester {
                code: "2024-2".to_string(),
                sort: 10,
            }),
            start_date: None,
        },
        Course {
            id: 111791,
            name: "面向对象分析与设计".to_string(),
            course_code: "NEW".to_string(),
            semester: Some(Semester {
                code: "2026-1".to_string(),
                sort: 15,
            }),
            start_date: None,
        },
    ];

    let (current, history) = split_courses_by_semester(&courses);
    assert_eq!(current.courses.len(), 1);
    assert_eq!(current.courses[0].id, 111791);
    assert_eq!(history.courses.len(), 1);
    assert_eq!(history.courses[0].id, 1001);
}

pub struct ChooseCourse;

impl ChooseCourse {
    #[session_client_helper]
    pub async fn get_from_client<P: Into<MessageContent> + Sync + Send>(
        client: &SessionClient,
        prompt: P,
    ) -> Result<CourseChoiceResponse> {
        let recent_course = RecentlyVisitedCourses::get_from_client(client).await?;

        let course_data = MyCourses::get_from_client(client).await?;
        let (current_courses, history_courses) = split_courses_by_semester(&course_data.courses);

        let messages = vec![
            ChatMessage::system(
                "你是一个专业的课程识别助手。请根据用户的输入匹配最可能的目标课程并返回课程ID（找不到时返回 null）。\n\
                 匹配规则：\n\
                 1. 除非用户明确提及往期学期，否则**必须优先从「当前最新学期课程」中选择**；只有当前学期完全没有相关课程时，才从历史学期课程里寻找。\n\
                 2. 支持常见的英文缩写、拼音简称、别名或词序微调（例如：OOAD / 面向对象程序设计与分析 -> 面向对象分析与设计；OS -> 操作系统 / 实用操作系统；SE / 软工 -> 软件工程导论；计网 -> 计算机网络；线代 -> 线性代数；毛概/习概/马原等政治课简称）。\n\
                 3. 若当前学期存在语义对应的课程（如「面向对象分析与设计」），即使历史学期有字面相近的旧课（如「面向对象程序设计」），也应选择当前学期的课程。",
            ),
            ChatMessage::user(prompt.into()),
            ChatMessage::system("用户当前最新学期的课程列表（最高优先级）如下："),
            ChatMessage::system(quick_xml::se::to_string(&current_courses)?),
            ChatMessage::system("用户最近访问过的课程列表如下："),
            ChatMessage::system(quick_xml::se::to_string(&recent_course)?),
            ChatMessage::system("用户历史学期的旧课程列表（仅当前学期无匹配时参考）如下："),
            ChatMessage::system(quick_xml::se::to_string(&history_courses)?),
        ];

        let response =
            ask_as::<CourseChoiceResponse>(messages, COURSE_CHOICE_RESPONSE_VALID_EXAMPLE).await?;
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use crate::api::xmu_service::login::castgc_get_session;
    use crate::api::xmu_service::testenv;

    use super::*;
    use anyhow::Result;

    #[tokio::test]
    async fn test_exist() -> Result<()> {
        let Some(castgc) = testenv::castgc() else {
            return testenv::skipped(module_path!());
        };
        let course_name = "离散数学";
        let session = castgc_get_session(castgc).await?;
        let data = ChooseCourse::get(&session, course_name).await?;
        println!("MyCourses: {:?}", data);
        Ok(())
    }

    #[tokio::test]
    async fn test_no() -> Result<()> {
        let Some(castgc) = testenv::castgc() else {
            return testenv::skipped(module_path!());
        };
        let course_name = "生理医学";
        let session = castgc_get_session(castgc).await?;
        let data = ChooseCourse::get(&session, course_name).await?;
        println!("MyCourses: {:?}", data);
        Ok(())
    }
}
