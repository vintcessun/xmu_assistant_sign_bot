use super::super::BuildHelp;
use super::data::LOGIN_DATA;
use super::data::TIMETABLE_DATA as DATA;
use super::data::TIMETABLE_DATA_V4;
use super::data::TIMETABLE_GROUP;
use super::time::{TIME_SIGN_TASK, get_today_courses};
use crate::logic::login::PWD_DATA;
use crate::logic::login::process::{process_login_castgc, try_pwd_login};
use crate::{
    abi::{logic_import::*, message::from_str},
    api::{
        network::SessionClient,
        xmu_service::{
            jw::{ClockTime, ScheduleCourseTime, StudentCampus, UserInfo, get_castgc_client},
            llm::choose_timetable::ChooseTimetable,
        },
    },
};
use anyhow::{Result, anyhow};
use std::sync::Arc;
use std::time::Duration;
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
    // v4 也删掉，否则下次启动迁移又把课表迁回来。
    TIMETABLE_DATA_V4.remove(&qq)?;
    Ok(())
}

/// 启动时把 v4 里还没迁到 v5 的课表迁过去，校区按原有 35 个点投票。v4 原表不动。
/// 必须在定时签到任务读课表之前调用。
pub fn migrate_v4_to_v5() {
    let (mut total, mut migrated, mut no_campus) = (0usize, 0usize, 0usize);
    let mut failed = 0usize;
    for entry in &*TIMETABLE_DATA_V4 {
        total += 1;
        let qq = *entry.key();
        if DATA.get(&qq).is_some() {
            continue;
        }
        let old = entry.value().as_ref().clone();
        let (campus, votes) = old.vote_campus();
        let courses = old.times.len();
        let v5 = old.into_v5();
        if let Err(e) = DATA.insert(qq, Arc::new(v5)) {
            failed += 1;
            warn!(qq, error = ?e, "课表 v4 -> v5 迁移写入失败");
            continue;
        }
        migrated += 1;
        if campus.is_none() {
            no_campus += 1;
        }
        info!(qq, courses, campus = ?campus, votes_siming_xiangan_zhangzhou = ?votes, "课表 v4 -> v5 已迁移");
    }
    let not_migrated = (&*TIMETABLE_DATA_V4)
        .into_iter()
        .filter(|e| DATA.get(e.key()).is_none())
        .count();
    info!(
        v4_total = total,
        migrated,
        no_campus,
        failed,
        not_migrated,
        "课表 v4 -> v5 迁移完成（not_migrated 一直是 0 就可以删 legacy）"
    );
}

/// 能拿到教务会话就用：现成的 CASTGC 还有效就直接用，否则有存账密的才重登。
/// 不扫码、不打扰没存账密的人。
async fn jw_client_for(qq: i64) -> Option<SessionClient> {
    if let Some(login) = LOGIN_DATA.get(&qq)
        && UserInfo::get(&login.castgc).await.is_ok()
    {
        return Some(get_castgc_client(&login.castgc));
    }
    PWD_DATA.get(&qq)?;
    let client = SessionClient::new();
    match try_pwd_login(&client, qq).await {
        Ok(_) => Some(client),
        Err(e) => {
            warn!(qq, error = ?e, "校区核对：账密登录失败");
            None
        }
    }
}

/// 后台逐个用教务的校区核对 v5 课表里投票得出的校区，并改成教务给的值。
/// 只处理还不是教务来源的，所以重启多次也只会对每人查一次。
pub async fn backfill_campus_from_jw() {
    let (mut checked, mut same, mut differ, mut vote_none) = (0usize, 0usize, 0usize, 0usize);
    let (mut no_session, mut failed) = (0usize, 0usize);
    for qq in all_timetable_users() {
        let Some(data) = DATA.get(&qq) else { continue };
        if data.campus_from_jw {
            continue;
        }
        let Some(client) = jw_client_for(qq).await else {
            no_session += 1;
            continue;
        };
        match StudentCampus::get_from_client(&client).await {
            Ok(Some(jw)) => {
                checked += 1;
                match &data.campus {
                    Some(voted) if *voted == jw => same += 1,
                    Some(voted) => {
                        differ += 1;
                        warn!(qq, voted = ?voted, jw = ?jw, "校区核对：投票结果和教务不一致，以教务为准");
                    }
                    None => vote_none += 1,
                }
                let fixed =
                    ScheduleCourseTime::with_campus(data.times.clone(), Some(jw.clone()), true);
                if let Err(e) = DATA.insert(qq, Arc::new(fixed)) {
                    warn!(qq, error = ?e, "校区核对：写回失败");
                } else {
                    info!(qq, campus = ?jw, voted = ?data.campus, "校区核对：已更新为教务校区");
                }
            }
            Ok(None) => {
                failed += 1;
                warn!(qq, "校区核对：教务没返回校区代码");
            }
            Err(e) => {
                failed += 1;
                warn!(qq, error = ?e, "校区核对：教务查询失败");
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    if let Err(e) = TIME_SIGN_TASK.force_update().await {
        warn!(error = ?e, "校区核对后刷新定时签到失败");
    }
    info!(
        checked,
        same, differ, vote_none, no_session, failed, "校区核对完成"
    );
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
