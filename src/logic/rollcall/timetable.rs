use super::super::BuildHelp;
use super::data::LOGIN_DATA;
use super::data::TIMETABLE_DATA as DATA;
use super::data::TIMETABLE_GROUP;
use super::time::{TIME_SIGN_TASK, get_today_courses};
use crate::logic::login::process::process_login_castgc;
use crate::{
    abi::{logic_import::*, message::from_str},
    api::xmu_service::{
        jw::{ClockTime, ScheduleCourseTime, StudentCampus},
        llm::choose_timetable::ChooseTimetable,
    },
};
use anyhow::{Result, anyhow};
use std::sync::Arc;
use tracing::{info, warn};

#[handler(msg_type=Message,command="signtime",echo_cmd=true,
help_msg=r#"用法:/signtime <描述>
<描述>:存储签到课程的学期的描述，用于短路命中定位签到
注:查看课表一定会伴随着一次登录
注:存储后会自动开启定时签到
功能:存储刷新指定用户存储的课程位置时间表"#)]
pub async fn sign_time(ctx: Context) -> Result<()> {
    let sender = ctx.message.get_sender();
    let id = sender.user_id.ok_or(anyhow!("获取用户ID失败"))?;
    let group_id = match &*ctx.message {
        Message::Group(msg) => msg.group_id,
        Message::Private(_) => return Err(anyhow!("请在群聊中使用此命令")),
    };
    let client = process_login_castgc(&mut ctx, id).await?;

    let (schedule, _) = ChooseTimetable::get_from_client(&client, ctx.get_message_text()).await?;

    // 校区拿不到不影响存课表，退回按教室投票。
    let campus = match StudentCampus::get_from_client(&client).await {
        Ok(campus) => campus,
        Err(e) => {
            warn!(qq = id, error = ?e, "从教务获取校区失败，改用课表教室投票");
            None
        }
    };
    let course_time = ScheduleCourseTime::new(schedule, campus)?;
    info!(qq = id, campus = ?course_time.campus, from_jw = course_time.campus_from_jw, "课表校区");
    let course_time = Arc::new(course_time);

    write_sign_time(id, course_time.clone())?;
    TIMETABLE_GROUP.insert(id, Arc::new(group_id))?;
    TIME_SIGN_TASK.force_update().await?;
    // 更新课表往往意味着刚改过选课，顺手刷一次选课索引：
    // 定时签到的同课蹲守要靠它把人分组，索引落后就会盯不到新加的课。
    if let Some(login) = LOGIN_DATA.get(&id) {
        crate::logic::rollcall::spawn_upsert(id, login.lnt.clone());
    }
    let edit_url = crate::web::timetable::task::create_edit_task_url(id, &course_time);

    ctx.send_message_async(from_str(format!(
        "课程时间表已更新，包含 {} 段时间",
        course_time.times.len()
    )));

    ctx.send_message_async(from_str(format!(
        "可在 20 分钟内通过以下链接编辑课表，超时将自动使用当前保存结果:\n{}",
        edit_url
    )));

    ctx.send_message_async(from_str("定时签到已开启"));

    Ok(())
}

#[handler(msg_type=Message,command="delsigntime",echo_cmd=true,
help_msg=r#"用法:/delsigntime
功能:删除指定用户存储的课程时间表"#)]
pub async fn del_sign_time(ctx: Context) -> Result<()> {
    let sender = ctx.message.get_sender();
    let id = sender.user_id.ok_or(anyhow!("获取用户ID失败"))?;

    remove_sign_time(id).await?;

    ctx.send_message_async(from_str("课程时间表已删除"));

    Ok(())
}

#[handler(msg_type=Message,command="setgroup",echo_cmd=true,
help_msg=r#"用法:/setgroup
注:需要先用 /signtime 存过课表
功能:把定时签到结果的推送群改成当前群"#)]
pub async fn set_group(ctx: Context) -> Result<()> {
    let sender = ctx.message.get_sender();
    let id = sender.user_id.ok_or(anyhow!("获取用户ID失败"))?;
    let group_id = match &*ctx.message {
        Message::Group(msg) => msg.group_id,
        Message::Private(_) => return Err(anyhow!("请在群聊中使用此命令")),
    };
    if DATA.get(&id).is_none() {
        return Err(anyhow!("还没有存储课表，请先使用 /signtime"));
    }

    update_sign_group(id, group_id)?;
    ctx.send_message_async(from_str("定时签到推送群已切换到本群"));

    Ok(())
}

pub async fn remove_sign_time(qq: i64) -> Result<()> {
    TIMETABLE_GROUP.remove(&qq)?;
    TIME_SIGN_TASK.force_update().await?;
    DATA.remove(&qq)?;
    super::jpush_watch::request_resync();
    Ok(())
}

/// 启动时清掉一节课都没有的课表：没有课可盯，留着只会占着定时签到。
/// 必须在定时签到任务读课表之前调用。
pub fn prune_empty_timetables() {
    let empty: Vec<i64> = (&*DATA)
        .into_iter()
        .filter(|e| e.value().times.is_empty())
        .map(|e| *e.key())
        .collect();
    for qq in empty {
        let removed = TIMETABLE_GROUP.remove(&qq).and_then(|_| DATA.remove(&qq));
        match removed {
            Ok(()) => info!(qq, "课表里一节课都没有，已删除"),
            Err(e) => warn!(qq, error = ?e, "删除空课表失败"),
        }
    }
}

pub fn query_sign_time(qq: i64) -> Option<Arc<ScheduleCourseTime>> {
    DATA.get(&qq)
}

/// 所有存了课表的用户。
pub fn all_timetable_users() -> Vec<i64> {
    let mut users: Vec<i64> = Vec::new();
    for entry in &*DATA {
        users.push(*entry.key());
    }
    users
}

fn write_sign_time(qq: i64, course_time: Arc<ScheduleCourseTime>) -> Result<()> {
    DATA.insert(qq, course_time)?;
    Ok(())
}

pub fn query_sign_group(qq: i64) -> Option<i64> {
    TIMETABLE_GROUP.get(&qq).map(|x| *x)
}

/// Move an existing timetable owner's notification group without fetching a schedule.
pub fn update_sign_group(qq: i64, group: i64) -> Result<bool> {
    if qq <= 0 || group <= 0 || DATA.get(&qq).is_none() || query_sign_group(qq) == Some(group) {
        return Ok(false);
    }
    TIMETABLE_GROUP.insert(qq, Arc::new(group))?;
    Ok(true)
}

pub fn is_sign_time_active_now(qq: i64) -> bool {
    get_today_courses(qq)
        .map(|m| m.is_active(ClockTime::now()))
        .unwrap_or(false)
}

pub async fn update_sign_time(qq: i64, course_time: ScheduleCourseTime) -> Result<()> {
    write_sign_time(qq, Arc::new(course_time))?;
    TIME_SIGN_TASK.force_update().await?;
    Ok(())
}

// 这个测试会写真实的 data/hot.redb：Hot 存储的后台写线程是 spawn_blocking 起的、永不退出，
// 测试结束时 tokio runtime 会一直等它，整个测试卡死；还会往本地库里写测试数据。先注释掉。
//#[cfg(test)]
//mod notification_group_tests {
//    use super::*;
//    #[tokio::test]
//    async fn switches_only_the_existing_timetable_owner_and_preserves_the_schedule() {
//        let owner = 90000000001;
//        let other = 90000000002;
//        let old_group = 90000000003;
//        let new_group = 90000000004;
//        DATA.insert(owner, Arc::new(ScheduleCourseTime { times: Vec::new() }))
//            .unwrap();
//        DATA.insert(other, Arc::new(ScheduleCourseTime { times: Vec::new() }))
//            .unwrap();
//        TIMETABLE_GROUP.insert(owner, Arc::new(old_group)).unwrap();
//        TIMETABLE_GROUP.insert(other, Arc::new(old_group)).unwrap();
//        assert!(update_sign_group(owner, new_group).unwrap());
//        assert_eq!(query_sign_group(owner), Some(new_group));
//        assert_eq!(query_sign_group(other), Some(old_group));
//        assert!(query_sign_time(owner).is_some());
//        assert!(!update_sign_group(owner, new_group).unwrap());
//        assert!(!update_sign_group(90000000005, new_group).unwrap());
//        assert_eq!(query_sign_group(90000000005), None);
//        assert!(!update_sign_group(owner, 0).unwrap());
//        assert_eq!(query_sign_group(owner), Some(new_group));
//        for qq in [owner, other] {
//            DATA.remove(&qq).unwrap();
//            TIMETABLE_GROUP.remove(&qq).unwrap();
//        }
//    }
//}
