use crate::{
    api::{
        network::SessionClient,
        xmu_service::{
            jw::LocationStore,
            lnt::{
                StudentRollcalls, TimetableRollcalls, rollcalls::RollcallStatus,
                student_rollcalls::Status,
            },
            location::LOCATIONS,
        },
    },
    logic::rollcall::{
        auto_sign_data::RadarType,
        auto_sign_request::AutoSignRequest,
        data::{SIGN_LOCATION_DATA, SIGN_NUMBER_DATA},
        location_utils::{GeoPoint, location_trilaterate},
    },
};
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use std::fmt::Display;
use std::sync::Arc;
use tracing::{info, warn};

#[derive(Serialize, Deserialize, Debug)]
pub struct RadarSign {
    pub distance: f64,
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
        // 不确定 rollcall_date 按 UTC 还是北京时间算，两天都查。
        let utc_today = chrono::Utc::now().date_naive();
        let cst_today = (chrono::Utc::now() + chrono::Duration::hours(8)).date_naive();
        let mut dates = vec![utc_today];
        if cst_today != utc_today {
            dates.push(cst_today);
        }

        let mut number_code = None;
        for date in dates {
            let date = date.format("%Y-%m-%d").to_string();
            match TimetableRollcalls::get_from_client(client, course_id, &date).await {
                Ok(data) => {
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

    pub async fn location_retry(
        client: &SessionClient,
        activity_id: i64,
        device_id: &str,
    ) -> Result<(Arc<LocationStore>, RadarType)> {
        let mut student_location = None;
        let mut student_distance = f64::MAX;

        for e in &*LOCATIONS {
            let lati = e.latitude;
            let long = e.longitude;

            let radar_distance =
                AutoSignRequest::radar_distance(client, device_id, activity_id, lati, long).await?;
            if radar_distance < student_distance {
                student_location = Some(e);
                student_distance = radar_distance;
            }

            if student_distance < 100.0 {
                break;
            };
        }

        if let Some(loc) = student_location {
            let loc: LocationStore = loc.to_owned().into();
            let loc = Arc::new(loc);
            if student_distance < 100.0 {
                Self::location_write(activity_id, loc.clone()).await;
            }
            if student_distance < 200.0 {
                return Ok((loc, RadarType::Retry));
            }
        }
        bail!("无法获取有效的位置信息，最近的距离为 {student_distance} 米");
    }

    /// 用位置库前三个点各测一次雷达距离，三点推算出老师的大致坐标。
    ///
    /// 推算结果可能不在任何已知的楼附近——那时 [`Self::location_fix_triple`] 会失败，
    /// 但坐标本身还能留给最后的兜底直接去签。
    pub async fn triple_estimate(
        client: &SessionClient,
        activity_id: i64,
        device_id: &str,
    ) -> Result<GeoPoint> {
        let mut location = Vec::with_capacity(3);
        for i in 0..3 {
            if let Some(loc) = LOCATIONS.get(i) {
                let radar_distance = AutoSignRequest::radar_distance(
                    client,
                    device_id,
                    activity_id,
                    loc.latitude,
                    loc.longitude,
                )
                .await?;
                location.push((loc, radar_distance));
            }
        }
        if location.len() < 3 {
            bail!("可用的位置信息不足，无法使用三次定位计算");
        }

        let point = |i: usize| GeoPoint {
            lat: location[i].0.latitude,
            lon: location[i].0.longitude,
            dist: location[i].1,
        };
        let distances: Vec<String> = location
            .iter()
            .map(|(loc, d)| format!("{}={:.0}m", loc.name, d))
            .collect();
        match location_trilaterate(point(0), point(1), point(2)) {
            Some(p) => {
                info!(activity_id, lat = p.lat, lon = p.lon, distances = ?distances, "三点推算出签到位置");
                Ok(p)
            }
            None => {
                warn!(activity_id, distances = ?distances, "三点测距无法交汇，推算不出位置");
                bail!("三点测距无法交汇，推算不出位置")
            }
        }
    }

    /// 把三点推算的坐标吸附到 100 米内的已知楼，再实测一次确认在 100 米内。
    pub async fn location_fix_triple(
        client: &SessionClient,
        activity_id: i64,
        device_id: &str,
        estimate: GeoPoint,
    ) -> Result<Arc<LocationStore>> {
        if let Some(loc) = LOCATIONS.find(estimate.lat, estimate.lon, 100.0) {
            let sign_dis = AutoSignRequest::radar_distance(
                client,
                device_id,
                activity_id,
                loc.latitude,
                loc.longitude,
            )
            .await?;
            let loc: LocationStore = loc.to_owned().into();
            let loc = Arc::new(loc);
            if sign_dis < 100.0 {
                return Ok(loc);
            }
        }
        bail!("三点推算的位置附近没有已知的楼");
    }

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
        pub number_code: Arc<SmolStr>,
    }

    #[derive(Serialize, Deserialize, Debug)]
    pub struct QRSign {}
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "type", content = "data")]
#[serde(rename_all = "snake_case")]
pub enum SignEnumResponse {
    Radar(sign_response::RadarSign),
    Number(sign_response::NumberSign),
    Qr(sign_response::QRSign),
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

    pub fn number(self, number_code: Arc<SmolStr>) -> SignResponse {
        SignResponse {
            extra: SignEnumResponse::Number(sign_response::NumberSign { number_code }),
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
            Status::Absent => 0,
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
                )
            }
            SignEnumResponse::Qr(_) => writeln!(f, "签到类型: 二维码签到"),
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
