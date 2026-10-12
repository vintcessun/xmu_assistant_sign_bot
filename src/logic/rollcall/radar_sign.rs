use super::super::BuildHelp;
use crate::{
    abi::{logic_import::*, message::from_str},
    api::xmu_service::{
        lnt::{Rollcalls, rollcalls::RollcallStatus},
        location::LOCATIONS,
    },
    logic::{
        helper::get_client_or_err,
        rollcall::{auto_sign_request::AutoSignRequest, query_sign_time},
    },
};
use anyhow::{anyhow, bail};
use tracing::info;

#[handler(msg_type=Message,command="radarsign",alias=["radar"],echo_cmd=true,
help_msg=r#"用法:/radarsign <地点>
<地点>: 地点关键词，比如 爱秋体育馆 或 爱秋
注: 按课表里的校区（翔安/思明）找地点
功能:用指定地点签当前所有没签的雷达签到"#)]
pub async fn radar_sign(ctx: Context) -> Result<()> {
    let client = get_client_or_err(&mut ctx).await?;
    let qq = ctx
        .message
        .get_sender()
        .user_id
        .ok_or(anyhow!("获取用户ID失败"))?;

    let keyword = parse_keyword(ctx.get_message_text());
    if keyword.is_empty() {
        bail!("请在指令后面写上地点，比如 /radarsign 爱秋体育馆");
    }

    // 校区取课表里存的；没有课表就在全部校区里找。
    let campus = query_sign_time(qq).and_then(|t| t.campus.clone());
    let campus_name = campus.as_ref().map_or("全部校区", |c| c.name());
    let found = LOCATIONS.search(&keyword, campus.as_ref());
    let loc = match found.as_slice() {
        [] => bail!("在{campus_name}没找到「{keyword}」"),
        [only] => only.clone(),
        [first, ..] if first.name == keyword => first.clone(),
        many => {
            let names = many
                .iter()
                .take(10)
                .map(|l| l.name)
                .collect::<Vec<_>>()
                .join("、");
            bail!("「{keyword}」在{campus_name}匹配到多个地点：{names}，请写得更具体一些");
        }
    };

    let rollcalls = Rollcalls::get_from_client(&client)
        .await
        .map_err(|e| anyhow!("错误: {e} 登录状态可能失效"))?;
    let pending: Vec<_> = rollcalls
        .rollcalls
        .into_iter()
        .filter(|r| r.is_radar && r.status == RollcallStatus::Absent)
        .collect();
    if pending.is_empty() {
        bail!("当前没有待签的雷达签到");
    }

    info!(
        qq,
        location = loc.name,
        count = pending.len(),
        "手动指定地点雷达签到"
    );
    ctx.send_message_async(from_str(format!(
        "使用地点：{}（{}），共 {} 个雷达签到",
        loc.name,
        loc.region.name(),
        pending.len()
    )));

    for rollcall in pending {
        let result = match AutoSignRequest::get(rollcall.course_id, qq, client.clone()).await {
            Ok(req) => req.radar_manual(rollcall.rollcall_id, loc.clone()).await,
            Err(e) => Err(e),
        };
        let text = match result {
            Ok(r) => r.to_string(),
            Err(e) => format!("雷达签到{}失败：{e}", rollcall.course_title),
        };
        ctx.send_message_async(from_str(text));
    }

    Ok(())
}

/// 去掉指令前缀、指令名（或别名）和所有空白，剩下的就是地点关键词。
fn parse_keyword(text: &str) -> String {
    let rest = text
        .trim_start()
        .strip_prefix(crate::config::get_command_prefix())
        .unwrap_or(text);
    let rest = rest
        .strip_prefix("radarsign")
        .or_else(|| rest.strip_prefix("radar"))
        .unwrap_or(rest);
    rest.chars().filter(|c| !c.is_whitespace()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyword_strips_command_and_spaces() {
        let p = crate::config::get_command_prefix();
        assert_eq!(
            parse_keyword(&format!("{p}radarsign 爱秋 体育馆")),
            "爱秋体育馆"
        );
        assert_eq!(parse_keyword(&format!("{p}radar爱秋")), "爱秋");
        assert_eq!(parse_keyword(&format!("{p}radarsign")), "");
    }
}
