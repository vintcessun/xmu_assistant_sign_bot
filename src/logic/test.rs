use super::BuildHelp;
use crate::{
    abi::{logic_import::*, message::from_str},
    api::{
        network::SessionClient,
        xmu_service::{
            llm::ChooseCourse,
            lnt::{
                Activities, ClassroomDistribute, ClassroomExams, ClassroomList, ClassroomResult,
                ClassroomSubject, CourseInteractions, Distribute, Exams, InteractionSubjects,
                InteractionSubmission, Submissions, SubmissionsId, activities::Activity,
                classroom::Classroom, classroom::CourseInteraction, html::HtmlParseResult,
            },
        },
    },
    logic::helper::get_client_or_err,
    web::md::task::MdTask,
};
use anyhow::{Result, anyhow, bail};
use tracing::{debug, error, trace, warn};

pub(crate) fn strip_command_query<'a>(raw: &'a str, commands: &[&str]) -> &'a str {
    let trimmed = raw.trim();
    let without_slash = trimmed.strip_prefix('/').unwrap_or(trimmed);
    for cmd in commands {
        if let Some(rest) = without_slash.strip_prefix(cmd) {
            return rest.trim();
        }
    }
    trimmed
}

pub(crate) fn format_classroom_card(classroom: &Classroom) -> String {
    if classroom.is_quiz() {
        format!(
            "类型: {}\n小测名称: {}\n小测开始时间: {}\n小测结束时间: {}\n小测状态: {}\n小测ID: {}\n提示: 可用 /gettest {} (或 /getclass {}) 查题，/testans {} 查答案",
            classroom.type_label(),
            classroom.title,
            classroom.format_start_at(),
            classroom.format_finish_at(),
            classroom.status_label(),
            classroom.id,
            classroom.id,
            classroom.id,
            classroom.id
        )
    } else {
        format!(
            "类型: {}\n互动名称: {}\n开始时间: {}\n结束时间: {}\n状态: {}\n互动ID: {}",
            classroom.type_label(),
            classroom.title,
            classroom.format_start_at(),
            classroom.format_finish_at(),
            classroom.status_label(),
            classroom.id
        )
    }
}

pub(crate) fn format_interaction_activity_card(activity: &Activity) -> String {
    let start_str = activity
        .start_time
        .as_deref()
        .and_then(Exams::format_rfc3339_beijing)
        .unwrap_or_else(|| "未设置".to_string());
    let end_str = activity
        .end_time
        .as_deref()
        .and_then(Exams::format_rfc3339_beijing)
        .unwrap_or_else(|| "未设置".to_string());
    let status_str = if activity.is_closed {
        "已截止"
    } else if activity.is_in_progress || activity.is_started {
        "进行中"
    } else {
        "未开始"
    };
    format!(
        "类型: 互动教材\n活动名称: {}\n开始时间: {}\n结束时间: {}\n状态: {}\n互动ID: {}\n提示: 可用 /gettest {} 查题，/testans {} 查答案",
        activity.title, start_str, end_str, status_str, activity.id, activity.id, activity.id
    )
}

pub(crate) fn format_course_interaction_card(item: &CourseInteraction) -> String {
    format!(
        "类型: {}\n互动名称: {}\n开始时间: {}\n结束时间: {}\n状态: {}\n互动ID: {}",
        item.type_label(),
        if item.title.trim().is_empty() {
            item.type_label()
        } else {
            item.title.as_str()
        },
        item.format_start_at(),
        item.format_end_time(),
        item.status_label(),
        item.id
    )
}

async fn try_fetch_exam_questions(
    client: &SessionClient,
    id: i64,
) -> Result<Option<HtmlParseResult>> {
    match Distribute::get_from_client(client, id).await {
        Ok(distribute) if !distribute.subjects.is_empty() => {
            debug!(
                quiz_id = id,
                count = distribute.subjects.len(),
                "命中在线测试题面"
            );
            Ok(Some(distribute.parse(client.clone()).await?))
        }
        Ok(_) => Ok(None),
        Err(e) => {
            debug!(quiz_id = id, error = ?e, "在线测试 Distribute 未命中");
            Ok(None)
        }
    }
}

pub(crate) async fn try_fetch_classroom_questions(
    client: &SessionClient,
    id: i64,
    include_announced_answers: bool,
) -> Result<Option<HtmlParseResult>> {
    if include_announced_answers {
        if let Ok(mut res) = ClassroomResult::get_from_client(client, id).await
            && !res.subjects_data.subjects.is_empty()
            && res.has_any_announced_answer()
        {
            debug!(
                class_id = id,
                "命中随堂测试 ClassroomResult（含已公布答案）"
            );
            return Ok(Some(res.parse(client.clone()).await?));
        }

        if let Ok(mut subj) = ClassroomSubject::get_from_client(client, id).await
            && !subj.subjects.is_empty()
        {
            debug!(class_id = id, "命中随堂测试 ClassroomSubject");
            let parsed = if subj.has_any_announced_answer() {
                subj.parse(client.clone()).await?
            } else {
                subj.parse_questions_only(client.clone()).await?
            };
            return Ok(Some(parsed));
        }
    }

    match ClassroomDistribute::get_from_client(client, id).await {
        Ok(dist) if !dist.subjects.is_empty() => {
            debug!(
                class_id = id,
                count = dist.subjects.len(),
                "命中随堂测试进行中题面 ClassroomDistribute"
            );
            return Ok(Some(dist.parse(client.clone()).await?));
        }
        Ok(_) => {}
        Err(e) => {
            debug!(class_id = id, error = ?e, "随堂测试 ClassroomDistribute 未命中");
        }
    }

    match ClassroomSubject::get_from_client(client, id).await {
        Ok(subj) if !subj.subjects.is_empty() => {
            debug!(
                class_id = id,
                count = subj.subjects.len(),
                "命中随堂测试题面 ClassroomSubject"
            );
            return Ok(Some(subj.parse_questions_only(client.clone()).await?));
        }
        Ok(_) => {}
        Err(e) => {
            debug!(class_id = id, error = ?e, "随堂测试 ClassroomSubject 未命中");
        }
    }

    match ClassroomResult::get_from_client(client, id).await {
        Ok(res) if !res.subjects_data.subjects.is_empty() => {
            debug!(
                class_id = id,
                count = res.subjects_data.subjects.len(),
                "命中随堂测试结果题面 ClassroomResult"
            );
            let dist = crate::api::xmu_service::lnt::distribute::DistributeResponse {
                subjects: res
                    .subjects_data
                    .subjects
                    .iter()
                    .map(|s| s.to_distribute_subject())
                    .collect(),
            };
            Ok(Some(dist.parse(client.clone()).await?))
        }
        Ok(_) => Ok(None),
        Err(e) => {
            debug!(class_id = id, error = ?e, "随堂测试 ClassroomResult 未命中");
            Ok(None)
        }
    }
}

pub(crate) async fn try_fetch_interaction_questions(
    client: &SessionClient,
    id: i64,
    include_announced_answers: bool,
) -> Result<Option<HtmlParseResult>> {
    if include_announced_answers
        && let Ok(mut sub) = InteractionSubmission::get_from_client(client, id).await
        && !sub.subjects_data.subjects.is_empty()
        && sub.has_any_announced_answer()
    {
        debug!(activity_id = id, "命中互动教材提交结果（含答案）");
        return Ok(Some(sub.parse(client.clone()).await?));
    }

    match InteractionSubjects::get_from_client(client, id).await {
        Ok(mut subj) if !subj.subjects.is_empty() => {
            debug!(
                activity_id = id,
                count = subj.subjects.len(),
                "命中互动教材题目列表 InteractionSubjects"
            );
            let parsed = if include_announced_answers && subj.has_any_announced_answer() {
                subj.parse(client.clone()).await?
            } else {
                subj.parse_questions_only(client.clone()).await?
            };
            return Ok(Some(parsed));
        }
        Ok(_) => {}
        Err(e) => {
            debug!(activity_id = id, error = ?e, "互动教材 InteractionSubjects 未命中");
        }
    }

    match InteractionSubmission::get_from_client(client, id).await {
        Ok(sub) if !sub.subjects_data.subjects.is_empty() => {
            debug!(
                activity_id = id,
                count = sub.subjects_data.subjects.len(),
                "命中互动教材提交题面 InteractionSubmission"
            );
            let dist = crate::api::xmu_service::lnt::distribute::DistributeResponse {
                subjects: sub
                    .subjects_data
                    .subjects
                    .iter()
                    .map(|s| s.to_distribute_subject())
                    .collect(),
            };
            Ok(Some(dist.parse(client.clone()).await?))
        }
        Ok(_) => Ok(None),
        Err(e) => {
            debug!(activity_id = id, error = ?e, "互动教材 InteractionSubmission 未命中");
            Ok(None)
        }
    }
}

pub(crate) async fn fetch_quiz_questions_unified(
    client: &SessionClient,
    id: i64,
    prefer_classroom: bool,
) -> Result<HtmlParseResult> {
    if prefer_classroom {
        if let Some(res) = try_fetch_classroom_questions(client, id, true).await? {
            return Ok(res);
        }
        if let Some(res) = try_fetch_interaction_questions(client, id, true).await? {
            return Ok(res);
        }
        if let Some(res) = try_fetch_exam_questions(client, id).await? {
            return Ok(res);
        }
    } else {
        if let Some(res) = try_fetch_exam_questions(client, id).await? {
            return Ok(res);
        }
        if let Some(res) = try_fetch_classroom_questions(client, id, false).await? {
            return Ok(res);
        }
        if let Some(res) = try_fetch_interaction_questions(client, id, false).await? {
            return Ok(res);
        }
    }

    if let Ok(meta) = ClassroomExams::get_from_client(client, id).await {
        if !meta.is_quiz() {
            bail!(
                "「{}」类型为{}，不包含可提取的客观/主观试题",
                meta.title,
                meta.type_label()
            );
        }
        bail!(
            "随堂测试「{}」当前状态为「{}」，暂时无法获取题面（可能尚未开始或老师限制了查看）",
            meta.title,
            meta.status_label()
        );
    }

    bail!(
        "未找到 ID 为 {} 的测试或课堂互动题目，请确认活动已开始且你有访问权限（可通过 /test 或 /class 获取有效 ID）",
        id
    )
}

pub(crate) async fn send_quiz_parse_result<T, M>(
    ctx: &Context<T, M>,
    id: i64,
    label: &str,
    notice: Option<&str>,
    result: HtmlParseResult,
) -> Result<()>
where
    T: BotClient + BotHandler + std::fmt::Debug + Sync + Send + 'static,
    M: MessageType + std::fmt::Debug + Sync + Send + 'static,
{
    if let Some(note) = notice {
        let _ = ctx.send_message(from_str(note.to_string())).await;
    }

    for msg in result.message.build_chunk(30) {
        let _ = ctx.send_message(msg).await;
    }

    let task = MdTask::new(result.markdown);
    let url = task.get_url();
    debug!(quiz_id = id, "开始渲染 Markdown 任务");

    match task.finish().await {
        Ok(()) => {
            ctx.send_message(from_str(format!(
                "{label}已生成，访问链接下载或预览：{url}"
            )))
            .await?;
        }
        Err(e) => {
            warn!(quiz_id = id, error = ?e, "Markdown PDF 渲染失败，已仅发送聊天消息");
        }
    }

    Ok(())
}

#[handler(msg_type=Message,command="test",echo_cmd=true,
help_msg=r#"用法:/test <描述>
<描述>:描述课程，后端使用LLM进行智能识别查询指定的课程的测试与课堂互动信息
功能: 查询指定课程的在线测试、随堂测试(课堂互动)与互动教材信息"#)]
pub async fn test(ctx: Context) -> Result<()> {
    let client = get_client_or_err(&mut ctx).await?;
    let query = strip_command_query(ctx.get_message_text(), &["test"]);
    if query.is_empty() {
        bail!("请输入要查询的课程名称或简称，例如：/test ooad");
    }
    debug!(input = query, "使用 LLM 识别课程");

    let course_id = {
        let course = ChooseCourse::get_from_client(&client, query).await?;
        trace!(course = ?course, "LLM 返回课程选择结果");
        course.course_id
    }
    .ok_or_else(|| {
        warn!(input = query, "未找到课程，请更加清晰的阐释课程的名称");
        anyhow!("未找到课程，请更加清晰的阐释课程的名称")
    })?;

    debug!(course_id = ?course_id, "成功识别课程 ID，开始并行查询在线测试与课堂互动数据");
    let (exam_res, classroom_res, activities_res, interactions_res) = tokio::join!(
        Exams::get_from_client(&client, course_id),
        ClassroomList::get_from_client(&client, course_id),
        Activities::get_from_client(&client, course_id),
        CourseInteractions::get_from_client(&client, course_id),
    );

    if exam_res.is_err()
        && classroom_res.is_err()
        && activities_res.is_err()
        && interactions_res.is_err()
    {
        return Err(exam_res.unwrap_err());
    }

    let mut total_sent = 0usize;

    match exam_res {
        Ok(exam_data) => {
            debug!(count = exam_data.exams.len(), "获取在线测试成功");
            for exam in exam_data.exams {
                total_sent += 1;
                ctx.send_message_async(from_str(format!(
                    "类型: 在线测试\n小测名称: {}\n小测开始时间: {}\n小测结束时间: {}\n小测是否开始: {}\n小测ID: {}\n提示: 可用 /gettest {} 查题，/testans {} 查答案",
                    exam.title,
                    exam.start_time
                        .map(|time| Exams::to_beijing_date(&time))
                        .unwrap_or_else(|| "未设置".into()),
                    exam.end_time
                        .map(|time| Exams::to_beijing_date(&time))
                        .unwrap_or_else(|| "未设置".into()),
                    exam.is_started,
                    exam.id,
                    exam.id,
                    exam.id
                )));
            }
        }
        Err(e) => warn!(course_id, error = ?e, "获取在线测试列表失败"),
    }

    match classroom_res {
        Ok(classroom_data) => {
            debug!(
                count = classroom_data.classrooms.len(),
                "获取随堂测试/课堂互动成功"
            );
            for classroom in classroom_data.classrooms {
                total_sent += 1;
                ctx.send_message_async(from_str(format_classroom_card(&classroom)));
            }
        }
        Err(e) => warn!(course_id, error = ?e, "获取随堂测试列表失败"),
    }

    match activities_res {
        Ok(act_data) => {
            for activity in act_data
                .activities
                .into_iter()
                .filter(|a| a.r#type == "interaction" && a.id > 0)
            {
                total_sent += 1;
                ctx.send_message_async(from_str(format_interaction_activity_card(&activity)));
            }
        }
        Err(e) => warn!(course_id, error = ?e, "获取课程互动教材活动失败"),
    }

    match interactions_res {
        Ok(inter_data) => {
            for item in inter_data.interactions {
                total_sent += 1;
                ctx.send_message_async(from_str(format_course_interaction_card(&item)));
            }
        }
        Err(e) => debug!(course_id, error = ?e, "获取课堂实时互动列表失败"),
    }

    if total_sent == 0 {
        ctx.send_message_async(from_str("该课程暂无在线测试或课堂互动信息"));
    }

    Ok(())
}

#[handler(msg_type=Message,command="gettest",echo_cmd=true,
help_msg=r#"用法:/gettest <ID>
<ID>: 查询小测或课堂互动的ID，通过 /test 或 /class 命令获取
功能: 查询指定在线测试、随堂测试(课堂互动)或互动教材的题目内容"#)]
pub async fn get_test(ctx: Context) -> Result<()> {
    let client = get_client_or_err(&mut ctx).await?;
    let id_text = ctx
        .get_message_text()
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect::<String>();
    let id = id_text.parse::<i64>().map_err(|e| {
        error!(input = id_text, error = ?e, "无效的小测 ID");
        anyhow!("不是有效的ID: {}\n可以通过 /test 或 /class 获取ID", e)
    })?;
    debug!(quiz_id = id, "成功解析小测/互动 ID");

    let result = fetch_quiz_questions_unified(&client, id, false).await?;
    send_quiz_parse_result(&ctx, id, "小测内容", None, result).await
}

#[handler(msg_type=Message,command="testans",echo_cmd=true,
help_msg=r#"用法:/testans <ID>
<ID>: 查询小测或课堂互动的ID，通过 /test 或 /class 命令获取
功能: 查询指定在线测试、随堂测试(课堂互动)或互动教材的答案（需老师已公布）"#)]
pub async fn test_ans(ctx: Context) -> Result<()> {
    let client = get_client_or_err(&mut ctx).await?;
    let id = ctx
        .get_message_number::<i64>()
        .map_err(|_| anyhow!("不是有效的ID，可以通过 /test 或 /class 获取ID"))?;
    debug!(quiz_id = id, "成功解析小测/互动 ID，开始查询答案");

    // 1. 尝试在线测试（Exams -> Submissions -> SubmissionsId）
    if let Ok(submissions) = Submissions::get_from_client(&client, id).await
        && let Some(first) = submissions.submissions.first()
        && let Ok(mut submission) = SubmissionsId::get_from_client(&client, id, first.id).await
        && !submission.subjects_data.subjects.is_empty()
    {
        let has_ans = submission.has_any_announced_answer();
        let result = submission.parse(client).await?;
        let notice = (!has_ans).then_some("提示：老师暂未公布该在线测试的标准答案，以下为当前题目内容：");
        return send_quiz_parse_result(&ctx, id, "小测答案", notice, result).await;
    }

    // 2. 尝试随堂测试 / 课堂互动（ClassroomResult -> ClassroomSubject）
    let classroom_result = ClassroomResult::get_from_client(&client, id).await.ok();
    let classroom_subject = ClassroomSubject::get_from_client(&client, id).await.ok();

    if let Some(mut res) = classroom_result
        && !res.subjects_data.subjects.is_empty()
    {
        if !res.has_any_announced_answer()
            && let Some(mut subj) = classroom_subject
            && subj.has_any_announced_answer()
        {
            let result = subj.parse(client).await?;
            return send_quiz_parse_result(&ctx, id, "随堂测试答案", None, result).await;
        }
        let has_ans = res.has_any_announced_answer();
        let result = res.parse(client).await?;
        let notice = (!has_ans)
            .then_some("提示：老师暂未公布本次随堂测试的答案（或测试尚未结束），以下为当前题目内容：");
        return send_quiz_parse_result(&ctx, id, "随堂测试答案", notice, result).await;
    }

    if let Some(mut subj) = classroom_subject
        && !subj.subjects.is_empty()
    {
        let has_ans = subj.has_any_announced_answer();
        let result = subj.parse(client).await?;
        let notice = (!has_ans)
            .then_some("提示：老师暂未公布本次随堂测试的答案（或测试尚未结束），以下为当前题目内容：");
        return send_quiz_parse_result(&ctx, id, "随堂测试答案", notice, result).await;
    }

    if let Ok(meta) = ClassroomExams::get_from_client(&client, id).await {
        bail!(
            "随堂测试「{}」当前状态为「{}」，老师暂未公布答案；可先使用 /gettest {} 查看题目",
            meta.title,
            meta.status_label(),
            id
        );
    }

    // 3. 尝试互动教材（InteractionSubmission -> InteractionSubjects）
    let inter_sub = InteractionSubmission::get_from_client(&client, id).await.ok();
    let inter_subj = InteractionSubjects::get_from_client(&client, id).await.ok();

    if let Some(mut sub) = inter_sub
        && !sub.subjects_data.subjects.is_empty()
    {
        if !sub.has_any_announced_answer()
            && let Some(mut subj) = inter_subj
            && subj.has_any_announced_answer()
        {
            let result = subj.parse(client).await?;
            return send_quiz_parse_result(&ctx, id, "互动教材答案", None, result).await;
        }
        let has_ans = sub.has_any_announced_answer();
        let result = sub.parse(client).await?;
        let notice = (!has_ans).then_some("提示：该互动教材暂未返回标准答案，以下为当前题目内容：");
        return send_quiz_parse_result(&ctx, id, "互动教材答案", notice, result).await;
    }

    if let Some(mut subj) = inter_subj
        && !subj.subjects.is_empty()
    {
        let has_ans = subj.has_any_announced_answer();
        let result = subj.parse(client).await?;
        let notice = (!has_ans).then_some("提示：该互动教材暂未返回标准答案，以下为当前题目内容：");
        return send_quiz_parse_result(&ctx, id, "互动教材答案", notice, result).await;
    }

    bail!(
        "未找到 ID 为 {} 的测试或课堂互动答案，请确认已完成作答且老师已公布答案（可先用 /gettest {} 查看题目）",
        id,
        id
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_command_query() {
        assert_eq!(
            strip_command_query("/test ooad面向对象程序设计与分析", &["test"]),
            "ooad面向对象程序设计与分析"
        );
        assert_eq!(strip_command_query("/testooad", &["test"]), "ooad");
        assert_eq!(strip_command_query("  /test   ", &["test"]), "");
        assert_eq!(strip_command_query("/class 面向对象", &["class"]), "面向对象");
    }

    #[test]
    fn test_format_classroom_card_quiz_in_progress() {
        let c = Classroom {
            id: 21924,
            title: "2026-12-15随堂测试".to_string(),
            status: "start".to_string(),
            r#type: "classroom".to_string(),
            start_at: Some("2026-12-15T07:10:51Z".to_string()),
            finish_at: None,
            is_in_progress: true,
            ..Default::default()
        };
        let card = format_classroom_card(&c);
        assert!(card.contains("类型: 随堂测试(课堂互动)"));
        assert!(card.contains("2026-12-15随堂测试"));
        assert!(card.contains("2026-12-15 15:10:51"));
        assert!(card.contains("进行中（未结束）"));
        assert!(card.contains("/gettest 21924"));
        assert!(card.contains("/testans 21924"));
    }
}
