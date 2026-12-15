use crate::{
    api::{
        network::SessionClient,
        xmu_service::{
            jw::LocationStore,
            lnt::{
                StudentRollcalls, TimetableRollcalls, rollcalls::RollcallStatus,
                student_rollcalls::Status,
            },
            // location::LOCATIONS,
        },
    },
    logic::rollcall::{
        // auto_sign_request::AutoSignRequest,
        data::{SIGN_LOCATION_DATA, SIGN_NUMBER_DATA},
        // location_utils::{GeoPoint, location_trilaterate},
    },
};
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use std::fmt::Display;
use std::sync::Arc;
use tracing::warn;

#[derive(Serialize, Deserialize, Debug)]
pub struct RadarSign {
    /// 有人反映雷达应答不再带距离，缺了按 `None` 处理，不让整次签到解析失败。
    #[serde(default)]
    pub distance: Option<f64>,
    //id: Option<Value>,
    //status: Option<Value>,
    //status_name: Option<Value>,
}

pub struct SignData;

impl SignData {
    pub async fn number(
        client: &SessionClient,
        course_id: i64,
        activity_id: i64,
    ) -> Result<Arc<SmolStr>> {
        if let Some(number) = SIGN_NUMBER_DATA.get(&activity_id) {
            return Ok(number.clone());
        }

        // student_rollcalls 已不再带 number_code，改从 timetable_rollcalls 按日期查。
        // rollcall_date 按 UTC 日期算：北京时间 8 点前开的点名（比如早八课 7:58 开）落在 UTC 的前一天，
        // 而此刻（8 点后）的 UTC 日期已经是今天了，所以 UTC 前一天也要查。先查今天，查到就不再多发请求。
        let utc_today = chrono::Utc::now().date_naive();
        let cst_today = (chrono::Utc::now() + chrono::Duration::hours(8)).date_naive();
        let mut dates = vec![utc_today];
        if let Some(yesterday) = utc_today.pred_opt() {
            dates.push(yesterday);
        }
        if !dates.contains(&cst_today) {
            dates.push(cst_today);
        }

        let mut number_code = None;
        // 拿不到签到码时把每天查到了什么记下来（哪些点名、各自有没有码），好判断是日期、课程还是接口的问题。
        let mut seen: Vec<String> = Vec::new();
        for date in dates {
            let date = date.format("%Y-%m-%d").to_string();
            match TimetableRollcalls::get_from_client(client, course_id, &date).await {
                Ok(data) => {
                    seen.push(format!(
                        "{date}:[{}]",
                        data.rollcalls
                            .iter()
                            .map(|r| format!(
                                "{}{}",
                                r.id,
                                if r.number_code.is_some() { "+码" } else { "" }
                            ))
                            .collect::<Vec<_>>()
                            .join(",")
                    ));
                    number_code = data
                        .rollcalls
                        .into_iter()
                        .find(|r| r.id == activity_id)
                        .and_then(|r| r.number_code);
                    if number_code.is_some() {
                        break;
                    }
                }
                Err(e) => {
                    warn!(course_id, activity_id, date, error = ?e, "timetable_rollcalls 查询失败")
                }
            }
        }

        // 兜底：旧接口要是哪天又返回了签到码也能用上。
        if number_code.is_none() {
            number_code = StudentRollcalls::get_from_client(client, activity_id)
                .await?
                .number_code;
        }

        if number_code.is_none() {
            warn!(
                course_id,
                activity_id,
                ?seen,
                "拿不到签到码：timetable_rollcalls 和 student_rollcalls 都没给"
            );
        }
        let number_data = number_code.ok_or(anyhow!("无法获取签到码"))?;
        let number_data = Arc::new(SmolStr::new(number_data));
        SIGN_NUMBER_DATA.insert(activity_id, number_data.clone())?;
        Ok(number_data)
    }

    pub async fn location(activity_id: i64) -> Option<Arc<LocationStore>> {
        SIGN_LOCATION_DATA.get(&activity_id)
    }

    pub async fn location_write(activity_id: i64, location: Arc<LocationStore>) {
        SIGN_LOCATION_DATA.insert(activity_id, location).ok();
    }

    // /// 用位置库前三个点各测一次雷达距离，三点推算出老师的大致坐标。
    // ///
    // /// 推算结果可能不在任何已知的楼附近——那时 [`Self::location_fix_triple`] 会失败，
    // /// 但坐标本身还能留给最后的兜底直接去签。
    // pub async fn triple_estimate(
    // client: &SessionClient,
    // activity_id: i64,
    // device_id: &str,
    // ) -> Result<GeoPoint> {
    // let mut location = Vec::with_capacity(3);
    // for i in 0..3 {
    // if let Some(loc) = LOCATIONS.get(i) {
    // let radar_distance = AutoSignRequest::radar_distance(
    // client,
    // device_id,
    // activity_id,
    // loc.latitude,
    // loc.longitude,
    // )
    // .await?
    // .ok_or(anyhow!("雷达应答没有返回距离，无法三点推算"))?;
    // location.push((loc, radar_distance));
    // }
    // }
    // if location.len() < 3 {
    // bail!("可用的位置信息不足，无法使用三次定位计算");
    // }

    // let point = |i: usize| GeoPoint {
    // lat: location[i].0.latitude,
    // lon: location[i].0.longitude,
    // dist: location[i].1,
    // };
    // let distances: Vec<String> = location
    // .iter()
    // .map(|(loc, d)| format!("{}={:.0}m", loc.name, d))
    // .collect();
    // match location_trilaterate(point(0), point(1), point(2)) {
    // Some(p) => {
    // info!(activity_id, lat = p.lat, lon = p.lon, distances = ?distances, "三点推算出签到位置");
    // Ok(p)
    // }
    // None => {
    // warn!(activity_id, distances = ?distances, "三点测距无法交汇，推算不出位置");
    // bail!("三点测距无法交汇，推算不出位置")
    // }
    // }
    // }

    // /// 把三点推算的坐标吸附到 100 米内的已知楼，再实测一次确认在 100 米内。
    // pub async fn location_fix_triple(
    // client: &SessionClient,
    // activity_id: i64,
    // device_id: &str,
    // estimate: GeoPoint,
    // ) -> Result<Arc<LocationStore>> {
    // if let Some(loc) = LOCATIONS.find(estimate.lat, estimate.lon, 100.0) {
    // let sign_dis = AutoSignRequest::radar_distance(
    // client,
    // device_id,
    // activity_id,
    // loc.latitude,
    // loc.longitude,
    // )
    // .await?
    // .ok_or(anyhow!("雷达应答没有返回距离，无法确认推算位置"))?;
    // let loc: LocationStore = loc.to_owned().into();
    // let loc = Arc::new(loc);
    // if sign_dis < 100.0 {
    // return Ok(loc);
    // }
    // }
    // bail!("三点推算的位置附近没有已知的楼");
    // }

    pub async fn location_remove(activity_id: i64) -> Result<()> {
        SIGN_LOCATION_DATA.remove(&activity_id)
    }
}

pub mod sign_response {
    use super::*;

    #[derive(Serialize, Deserialize, Debug)]
    pub struct RadarSign {}

    #[derive(Serialize, Deserialize, Debug)]
    pub struct NumberSign {
        pub number_code: Option<Arc<SmolStr>>,
    }

    #[derive(Serialize, Deserialize, Debug)]
    pub struct QRSign {}

    #[derive(Serialize, Deserialize, Debug)]
    pub struct SelfRegistrationSign {}
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "type", content = "data")]
#[serde(rename_all = "snake_case")]
pub enum SignEnumResponse {
    Radar(sign_response::RadarSign),
    Number(sign_response::NumberSign),
    Qr(sign_response::QRSign),
    SelfRegistration(sign_response::SelfRegistrationSign),
}

#[derive(Serialize, Deserialize, Debug)]
pub struct SignResponse {
    pub builder: SignResponseBuilder,
    pub extra: SignEnumResponse,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct SignResponseBuilder {
    pub course_title: String,
    pub course_code: String,
    pub activity_id: i64,
    pub instructors: Vec<String>,
    pub sign_num: usize,
    pub student_num: usize,
    pub status: RollcallStatus,
}

impl SignResponseBuilder {
    pub fn radar(self) -> SignResponse {
        SignResponse {
            extra: SignEnumResponse::Radar(sign_response::RadarSign {}),
            builder: self,
        }
    }

    pub fn number(self, number_code: Option<Arc<SmolStr>>) -> SignResponse {
        SignResponse {
            extra: SignEnumResponse::Number(sign_response::NumberSign { number_code }),
            builder: self,
        }
    }

    pub fn self_registration(self) -> SignResponse {
        SignResponse {
            extra: SignEnumResponse::SelfRegistration(sign_response::SelfRegistrationSign {}),
            builder: self,
        }
    }

    pub fn qr(self) -> SignResponse {
        SignResponse {
            extra: SignEnumResponse::Qr(sign_response::QRSign {}),
            builder: self,
        }
    }
}

impl SignResponse {
    pub fn create(
        course_title: String,
        course_code: String,
        activity_id: i64,
        instructors: Vec<String>,
        sign_num: usize,
        student_num: usize,
        status: RollcallStatus,
    ) -> SignResponseBuilder {
        SignResponseBuilder {
            course_title,
            course_code,
            activity_id,
            instructors,
            sign_num,
            student_num,
            status,
        }
    }
}

pub async fn get_on_call_total_num(
    client: &SessionClient,
    rollcall_id: i64,
) -> Result<(usize, usize)> {
    let rollcall_response = StudentRollcalls::get_from_client(client, rollcall_id).await?;

    let on_call_num = rollcall_response
        .student_rollcalls
        .iter()
        .map(|x| match x.status {
            Status::OnCall => 1,
            Status::Absent | Status::Other => 0,
        })
        .sum::<_>();

    let total_num = rollcall_response.student_rollcalls.len();

    Ok((on_call_num, total_num))
}

impl Display for SignResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.extra {
            SignEnumResponse::Radar(_) => writeln!(f, "签到类型: 雷达签到"),
            SignEnumResponse::Number(data) => {
                writeln!(
                    f,
                    r#"签到类型: 数字签到
签到码: {}"#,
                    data.number_code
                        .as_ref()
                        .map(|code| code.as_str())
                        .unwrap_or("无法获取")
                )
            }
            SignEnumResponse::Qr(_) => writeln!(f, "签到类型: 二维码签到"),
            SignEnumResponse::SelfRegistration(_) => writeln!(f, "签到类型: 自主点名"),
        }?;
        let course_title = &self.builder.course_title;
        let course_code = &self.builder.course_code;
        let activity_id = self.builder.activity_id;
        let instructors = &self.builder.instructors;
        let sign_num = self.builder.sign_num;
        let student_num = self.builder.student_num;
        let status = &self.builder.status;
        write!(
            f,
            r#"课程：{course_title}({course_code})
签到ID：{activity_id}
教师：{instructors:?}
签到人数：{sign_num}/{student_num}
签到状态：{status}"#
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_summary_shows_code_or_unavailable_without_losing_metadata() {
        for (code, expected) in [(None, "无法获取"), (Some("0123"), "0123")] {
            let response = SignResponse::create(
                "测试课程".into(),
                "TEST".into(),
                42,
                vec![],
                3,
                10,
                RollcallStatus::Absent,
            )
            .number(code.map(|code| Arc::new(SmolStr::new(code))));
            let text = response.to_string();
            assert!(
                text.lines()
                    .any(|line| line == format!("签到码: {expected}"))
            );
            assert!(text.contains("签到ID：42"));
            assert!(text.contains("签到人数：3/10"));
        }
    }
}
