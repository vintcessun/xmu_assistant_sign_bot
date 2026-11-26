use super::super::BuildHelp;
use super::{data::SIGN_NUMBER_DATA, utils::generate_uuid};
use crate::{
    abi::{logic_import::*, message::from_str},
    api::{
        network::SessionClient,
        xmu_service::lnt::{
            Rollcalls,
            rollcalls::{Rollcall, RollcallStatus},
        },
    },
    logic::helper::get_client_or_err,
};
use anyhow::{Result, anyhow, bail};
use reqwest::StatusCode;
use serde_json::{Value, json};
use smol_str::SmolStr;
use std::{future::Future, sync::Arc};
use tracing::info;

#[handler(msg_type=Message,command="numsign",echo_cmd=true,
help_msg=r#"用法:/numsign <四位数字> [点名ID]
示例:/numsign 0123 或 /numsign 签到码是0123
多场数字点名时:/numsign 0123 519963
功能:使用给定数字码签到，确认成功后缓存到本场点名，供同场自动签到复用。
注:失败或无法确认成功不写缓存；已签到的点名不能用于验证新输入的码。"#)]
pub async fn num_sign(ctx: Context) -> Result<()> {
    // Reject malformed commands before login or any school request.
    let input = parse_input(ctx.get_message_text())?;
    let client = get_client_or_err(&mut ctx).await?;
    let data = Rollcalls::get_from_client(&client).await?;
    let target = select_target(&data.rollcalls, input.rollcall_id)?;
    let qq = ctx
        .message
        .get_sender()
        .user_id
        .ok_or(anyhow!("获取用户ID失败"))?;

    submit_number(&client, target, &input.code).await?;
    info!(
        qq,
        activity_id = target.rollcall_id,
        course_id = target.course_id,
        "手动数字签到已确认成功，签到码已写入本场缓存"
    );
    ctx.send_message_async(from_str(format!(
        "数字签到成功：{}（点名ID：{}）\n本场签到码已缓存，同场自动签到会复用。",
        target.course_title, target.rollcall_id
    )));
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct Input {
    code: String,
    rollcall_id: Option<i64>,
}

fn parse_input(text: &str) -> Result<Input> {
    let rest = text
        .trim_start()
        .strip_prefix(crate::config::get_command_prefix())
        .and_then(|text| text.strip_prefix("numsign"))
        .ok_or(anyhow!("用法：/numsign 0123 [点名ID]"))?;
    let numbers: Vec<_> = rest
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .collect();
    // Never truncate longer numbers or silently choose among multiple codes.
    if numbers.is_empty()
        || numbers[0].len() != 4
        || numbers.len() > 2
        || rest.chars().any(|c| c.is_numeric() && !c.is_ascii_digit())
    {
        bail!("请提供一个完整的四位数字签到码，例如 /numsign 0123；多场时在后面加点名ID");
    }
    let rollcall_id = if let Some(id) = numbers.get(1) {
        // A second number is a selector only in the explicit two-token syntax.
        // Do not interpret numbers embedded in copied prose as activity IDs.
        let mut args = rest.split_whitespace();
        if args.next() != Some(numbers[0]) || args.next() != Some(*id) || args.next().is_some() {
            bail!("文字里有多个数字，请只提供一个签到码，或使用 /numsign 四位码 点名ID");
        }
        let id = id.parse::<i64>().map_err(|_| anyhow!("点名ID无效"))?;
        if id <= 0 {
            bail!("点名ID必须为正整数");
        }
        Some(id)
    } else {
        None
    };
    Ok(Input {
        code: numbers[0].to_owned(),
        rollcall_id,
    })
}

fn select_target(rollcalls: &[Rollcall], id: Option<i64>) -> Result<&Rollcall> {
    let pending: Vec<_> = rollcalls
        .iter()
        .filter(|r| r.is_number && !r.is_self_registration() && r.status == RollcallStatus::Absent)
        .collect();
    if let Some(id) = id {
        return pending
            .into_iter()
            .find(|r| r.rollcall_id == id)
            .ok_or(anyhow!(
                "点名ID {id} 不在你当前待签的数字点名中；不会提交或写入缓存"
            ));
    }
    match pending.as_slice() {
        [] => bail!("当前没有待签的数字点名；已签到不能用于验证输入的码，不会写入缓存"),
        [target] => Ok(target),
        _ => {
            let choices = pending
                .iter()
                .map(|r| format!("{}：{}", r.course_title, r.rollcall_id))
                .collect::<Vec<_>>()
                .join("\n");
            bail!("当前有多场数字点名，请指定点名ID：\n{choices}\n用法：/numsign 四位码 点名ID");
        }
    }
}

async fn submit_number(client: &SessionClient, target: &Rollcall, code: &str) -> Result<()> {
    // The candidate is kept local. In particular, do NOT insert it into the
    // shared cache just to call AutoSignRequest::number: background tasks could
    // consume a bad candidate before it is validated.
    cache_after_confirmation(
        async {
            let response = client
                .put_json(
                    format!(
                        "https://lnt.xmu.edu.cn/api/rollcall/{}/answer_number_rollcall",
                        target.rollcall_id
                    ),
                    &json!({"deviceId": generate_uuid(), "numberCode": code}),
                )
                .await?;
            let status = response.status();
            let body = response.text().await?;
            validate_answer(status, &body)?;
            // A successful HTTP response alone is insufficient. Query this user's
            // current rollcalls and require this exact activity to be marked signed.
            let current = Rollcalls::get_from_client(client).await.map_err(|_| {
                anyhow!(
                    "应答已提交，但无法回查确认签到成功；未写入缓存，请先检查学校页面，勿盲目重试"
                )
            })?;
            current
                .rollcalls
                .into_iter()
                .find(|r| r.rollcall_id == target.rollcall_id)
                .map(|r| r.status)
                .ok_or(anyhow!(
                    "应答已提交，但点名已不在当前列表，无法确认成功；未写入缓存，请检查学校页面"
                ))
        },
        || {
            SIGN_NUMBER_DATA
                .insert(target.rollcall_id, Arc::new(SmolStr::new(code)))
                .map_err(|e| anyhow!("签到已确认成功，但缓存保存失败：{e}"))
        },
    )
    .await
}

fn validate_answer(status: StatusCode, body: &str) -> Result<()> {
    if !status.is_success() {
        bail!("学校拒绝数字签到（HTTP {status}），可能是数字码错误或点名已结束；未写入缓存");
    }
    if body.trim().is_empty() {
        return Ok(()); // Still requires the authoritative signed-state read-back.
    }
    let value: Value = serde_json::from_str(body)
        .map_err(|_| anyhow!("学校返回非预期应答，无法验证数字码；未写入缓存，请检查学校页面"))?;
    let has_error = |key: &str| {
        value.get(key).is_some_and(|v| match v {
            Value::Null => false,
            Value::String(s) => !s.is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_i64() != Some(0),
        })
    };
    if !value.is_object()
        || has_error("error_code")
        || has_error("error")
        || has_error("errors")
        || value.get("success") == Some(&Value::Bool(false))
        || matches!(
            value.get("status").and_then(Value::as_str),
            Some("error" | "failed")
        )
    {
        bail!("学校未接受本次数字签到，未写入缓存；请核对签到码和学校页面状态");
    }
    Ok(())
}

async fn cache_after_confirmation(
    confirmation: impl Future<Output = Result<RollcallStatus>>,
    cache: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if confirmation.await? != RollcallStatus::OnCallFine {
        bail!("学校回查仍未签到成功，未写入缓存；请核对签到码，稍后先检查学校页面");
    }
    cache()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn rollcall(id: i64, number: bool, status: RollcallStatus) -> Rollcall {
        Rollcall {
            course_id: 1,
            course_title: "测试课程".into(),
            is_number: number,
            is_radar: !number,
            rollcall_id: id,
            status,
            rollcall_time: None,
            r#type: None,
        }
    }

    #[test]
    fn extracts_one_complete_code_and_preserves_leading_zeroes() {
        for text in ["/numsign 0123", "/numsign 签到码是0123。", "/numsign0123"] {
            assert_eq!(
                parse_input(text).unwrap(),
                Input {
                    code: "0123".into(),
                    rollcall_id: None
                }
            );
        }
        assert_eq!(
            parse_input("/numsign 0123 519963").unwrap(),
            Input {
                code: "0123".into(),
                rollcall_id: Some(519963)
            }
        );
    }

    #[test]
    fn rejects_missing_long_ambiguous_or_invalid_numbers() {
        for text in [
            "/numsign",
            "/numsign 123",
            "/numsign 12345",
            "/numsign 123456789",
            "/numsign 码是0123或4567",
            "/numsign 0123 -519963",
            "/numsign 0123 519963 519964",
            "/numsign ０１２３",
            "/numsign 0123 0",
            "/numsign 0123 999999999999999999999999999",
        ] {
            assert!(parse_input(text).is_err(), "{text}");
        }
    }

    #[test]
    fn selects_only_current_pending_number_rollcall() {
        let rows = [
            rollcall(10, false, RollcallStatus::Absent),
            rollcall(11, true, RollcallStatus::OnCallFine),
            rollcall(12, true, RollcallStatus::Absent),
        ];
        assert_eq!(select_target(&rows, None).unwrap().rollcall_id, 12);
        assert_eq!(select_target(&rows, Some(12)).unwrap().rollcall_id, 12);
        for id in [10, 11, 99] {
            assert!(select_target(&rows, Some(id)).is_err());
        }
        assert!(select_target(&[], None).is_err());
    }

    #[test]
    fn multiple_pending_rollcalls_require_explicit_selection() {
        let rows = [
            rollcall(519963, true, RollcallStatus::Absent),
            rollcall(519978, true, RollcallStatus::Absent),
        ];
        let error = select_target(&rows, None).unwrap_err().to_string();
        assert!(error.contains("519963") && error.contains("519978"));
        assert_eq!(
            select_target(&rows, Some(519978)).unwrap().rollcall_id,
            519978
        );
    }

    #[test]
    fn http_and_business_failures_are_not_success() {
        for (status, body) in [
            (StatusCode::BAD_REQUEST, "{}"),
            (StatusCode::UNAUTHORIZED, "{}"),
            (StatusCode::OK, "<html>login</html>"),
            (StatusCode::OK, r#"{"error_code":"number_wrong"}"#),
            (StatusCode::OK, r#"{"success":false}"#),
            (StatusCode::OK, r#"{"status":"failed"}"#),
            (StatusCode::OK, r#"{"errors":["wrong"]}"#),
        ] {
            assert!(validate_answer(status, body).is_err());
        }
        assert!(validate_answer(StatusCode::OK, "{}").is_ok());
    }

    #[tokio::test]
    async fn failure_or_uncertainty_never_writes_or_overwrites_cache() {
        let cached = Cell::new("old-verified-code");
        for status in [Ok(RollcallStatus::Absent), Err(anyhow!("network error"))] {
            let result = cache_after_confirmation(async { status }, || {
                cached.set("candidate");
                Ok(())
            })
            .await;
            assert!(result.is_err());
            assert_eq!(cached.get(), "old-verified-code");
        }
        let result = cache_after_confirmation(
            async {
                validate_answer(StatusCode::BAD_REQUEST, "{}")?;
                Ok(RollcallStatus::OnCallFine)
            },
            || {
                cached.set("candidate");
                Ok(())
            },
        )
        .await;
        assert!(result.is_err());
        assert_eq!(cached.get(), "old-verified-code");
    }

    #[tokio::test]
    async fn only_confirmed_success_writes_once_and_propagates_storage_failure() {
        let writes = Cell::new(0);
        cache_after_confirmation(async { Ok(RollcallStatus::OnCallFine) }, || {
            writes.set(writes.get() + 1);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(writes.get(), 1);
        assert!(
            cache_after_confirmation(async { Ok(RollcallStatus::OnCallFine) }, || Err(anyhow!(
                "storage failure"
            )))
            .await
            .is_err()
        );
    }
}
