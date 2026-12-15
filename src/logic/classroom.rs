use super::BuildHelp;
use crate::{
    abi::{logic_import::*, message::from_str},
    api::xmu_service::{
        llm::ChooseCourse,
        lnt::{Activities, ClassroomList, CourseInteractions},
    },
    logic::{
        helper::get_client_or_err,
        test::{
            fetch_quiz_questions_unified, format_classroom_card, format_course_interaction_card,
            format_interaction_activity_card, send_quiz_parse_result, strip_command_query,
        },
    },
};
use anyhow::{anyhow, bail};
use tracing::{debug, trace, warn};

#[handler(msg_type=Message,command="class",echo_cmd=true,
help_msg=r#"用法:/class <描述>
<描述>:描述课程，后端使用LLM进行智能识别查询指定的课程的课堂互动信息
功能: 查询指定课程的课堂互动(随堂测试、课堂反馈、互动教材、抢答/投票等)信息"#)]
pub async fn class(ctx: Context) -> Result<()> {
    let client = get_client_or_err(&mut ctx).await?;
    let query = strip_command_query(ctx.get_message_text(), &["class"]);
    if query.is_empty() {
        bail!("请输入要查询的课程名称或简称，例如：/class ooad");
    }

    let course_id = {
        let course = ChooseCourse::get_from_client(&client, query).await?;
        trace!(course = ?course, "LLM 返回课程选择结果");
        course.course_id
    }
    .ok_or_else(|| {
        warn!(input = query, "LLM 未能从输入中识别出课程");
        anyhow!("未找到课程，请更加清晰的阐释课程的名称")
    })?;
    debug!(course_id = ?course_id, "成功识别课程 ID，开始查询课堂互动数据");

    let (classroom_res, activities_res, interactions_res) = tokio::join!(
        ClassroomList::get_from_client(&client, course_id),
        Activities::get_from_client(&client, course_id),
        CourseInteractions::get_from_client(&client, course_id),
    );

    if classroom_res.is_err() && activities_res.is_err() && interactions_res.is_err() {
        return Err(classroom_res.unwrap_err());
    }

    let mut total_sent = 0usize;

    match classroom_res {
        Ok(classroom_data) => {
            debug!(
                count = classroom_data.classrooms.len(),
                "成功获取 {} 个随堂测试/反馈信息",
                classroom_data.classrooms.len()
            );
            for classroom in classroom_data.classrooms {
                total_sent += 1;
                ctx.send_message_async(from_str(format_classroom_card(&classroom)));
            }
        }
        Err(e) => warn!(course_id, error = ?e, "获取课堂随堂测试列表失败"),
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
        Err(e) => warn!(course_id, error = ?e, "获取互动教材活动失败"),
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
        ctx.send_message_async(from_str("该课程暂无课堂互动信息"));
    }

    Ok(())
}

#[handler(msg_type=Message,command="getclass",echo_cmd=true,
help_msg=r#"用法:/getclass <ID>
<ID>: 查询课堂互动小测的ID，通过 /class 或 /test 命令获取
功能: 查询指定课堂互动小测或互动教材的内容"#)]
pub async fn get_class(ctx: Context) -> Result<()> {
    let client = get_client_or_err(&mut ctx).await?;
    let id = ctx
        .get_message_number::<i64>()
        .map_err(|_| anyhow!("不是有效的ID，可以通过 /class 或 /test 获取ID"))?;
    debug!(class_id = id, "成功解析课堂互动 ID");

    let result = fetch_quiz_questions_unified(&client, id, true).await?;
    send_quiz_parse_result(&ctx, id, "课堂互动内容", None, result).await
}
