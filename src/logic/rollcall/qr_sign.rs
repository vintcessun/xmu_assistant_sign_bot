use super::course_index::qq_for_course;
use super::data::LOGIN_DATA;
use crate::{
    abi::{
        logic_import::*,
        message::{
            MessageReceive, MessageSend, from_str,
            message_body::{SegmentReceive, image},
        },
    },
    api::{
        network::{SessionClient, download_to_temp},
        qrcode::QrCode,
        storage::FileStorage,
    },
    logic::rollcall::{
        auto_sign_data::{AutoSignResponse, auto_sign_response},
        qr_sign_parse::{QrSignRequest, QrSignResponse},
    },
};
use anyhow::Result;
use tracing::{debug, info, trace, warn};

const ERR_SAMPLE_LIMIT: usize = 8;

#[handler(msg_type=Message)]
pub async fn qr_sign(ctx: Context) -> Result<()> {
    let start = tokio::time::Instant::now();
    let msg = ctx.get_message();
    let msg_receive = match &*msg {
        Message::Group(msg) => &msg.message,
        Message::Private(msg) => &msg.message,
    };

    let msg_slice = match msg_receive {
        MessageReceive::Array(arr) => arr.iter().collect::<Vec<_>>(),
        MessageReceive::Single(m) => vec![m],
    };

    let mut tasks = vec![];
    for msg in msg_slice {
        if let SegmentReceive::Image(img) = msg {
            tasks.push(qr_sign_cmd_process_file(img));
        }
    }
    let rets = futures::future::join_all(tasks)
        .await
        .into_iter()
        .filter_map(|x| x.ok())
        .flatten()
        .collect::<Vec<_>>();

    let time = start.elapsed().as_secs_f64();

    let mut is_success = true;

    let mut used = false;
    let mut msgs = Vec::with_capacity(rets.len());
    for ret in rets {
        let mut msg = MessageSend::new_message().text("二维码帮助如下:\n");
        for r in ret {
            msg = msg.text(format!("QQ: {}, 响应: {}\n", r.qq, r.response));
            if let AutoSignResponse::Qr(s) = r.response
                && let auto_sign_response::QRSign::Success(s) = s
                && let auto_sign_response::qr::QRSignSuccessResult::Failed(_) = s.sign_result
            {
                is_success = false;
            }
        }
        msgs.push(msg.build());
        used = true;
    }

    if !is_success {
        ctx.send_message(
            MessageSend::new_message()
                .at(ctx.sender.user_id.unwrap_or(0).to_string())
                .text("部分二维码签到失败")
                .build(),
        )
        .await?;
    }

    if used {
        for msg in msgs {
            ctx.send_message_async(msg);
        }

        ctx.send_message_async(from_str(format!(
            "二维码解析总耗时: {} s",
            start.elapsed().as_secs_f64()
        )));
        info!("二维码解析耗时: {} s", time);
    }

    Ok(())
}

async fn qr_sign_cmd_process_file(img: &image::DataReceive) -> Result<Vec<Vec<QrSignResponse>>> {
    let file = download_to_temp(SessionClient::new(), &img.url, &img.file).await?;
    let data = QrCode::from_file(file.get_path()).await?;
    let mut tasks = Vec::with_capacity(data.len());
    for d in &data {
        tasks.push(async move { qr_sign_request(d).await });
    }
    let ret = futures::future::join_all(tasks).await;
    let ret = ret.into_iter().filter_map(|x| x.ok()).collect();
    Ok(ret)
}

pub async fn qr_sign_request(data: &str) -> Result<Vec<QrSignResponse>> {
    trace!("进行二维码推送签到{data}");
    let parsed = QrSignRequest::parse(data).await?;
    // 优先用选课索引按 course_id 精准找“选了这门课的已登录用户”，减少无差别全推；
    // 索引未就绪 / 无该课匹配时兜底全量推送，保证不漏签。
    let qq_list: Vec<i64> = match qq_for_course(parsed.course_id).await {
        Some(list) if !list.is_empty() => {
            debug!(
                course_id = parsed.course_id,
                count = list.len(),
                "按选课索引精准推送"
            );
            list
        }
        _ => {
            debug!(course_id = parsed.course_id, "选课索引未命中，兜底全量推送");
            let mut all = Vec::new();
            for entry in &*LOGIN_DATA {
                all.push(*entry.key());
            }
            all
        }
    };
    let mut task = Vec::with_capacity(qq_list.len());
    for qq in qq_list.iter().copied() {
        task.push(QrSignRequest::push(qq, &parsed));
    }

    let ret = futures::future::join_all(task).await;

    let mut none_count = 0usize;
    let mut err_count = 0usize;
    let mut err_samples = Vec::new();
    let mut result = Vec::new();

    for item in ret {
        match item {
            Ok(Some(resp)) => result.push(resp),
            Ok(None) => {
                none_count += 1;
            }
            Err(e) => {
                err_count += 1;
                debug!(error = ?e, "推送签到错误");
                if err_samples.len() < ERR_SAMPLE_LIMIT {
                    err_samples.push(format!("{:#}", e));
                }
            }
        }
    }

    info!(
        total_accounts = qq_list.len(),
        success_count = result.len(),
        none_count,
        err_count,
        "二维码推送批次统计"
    );
    // success_count 只表示学校回了包，里面可能是「二维码已过期」「签到已结束」；
    // 逐人记下结果，事后才能核实这场谁真的签上了。
    let outcomes: Vec<(i64, String)> = result
        .iter()
        .map(|r| (r.qq, r.response.to_string()))
        .collect();
    info!(
        rollcall_id = parsed.rollcall_id,
        course_id = parsed.course_id,
        ?outcomes,
        "二维码推送逐人结果"
    );

    if err_count > 0 {
        warn!(
            total_accounts = qq_list.len(),
            err_count,
            samples = ?err_samples,
            "二维码推送存在失败样本"
        );
    }

    debug!(help_list=?result, "帮助详情");
    Ok(result)
}
