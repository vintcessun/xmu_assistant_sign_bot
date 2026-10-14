use super::data::LOGIN_DATA;
use crate::{
    abi::utils::SmartJsonExt,
    api::{
        network::SessionClient,
        xmu_service::{
            jw::LocationStore,
            lnt::{CourseData, Profile, Rollcalls, StudentRollcalls, rollcalls::RollcallStatus},
            location::{LOCATIONS, Location, Region},
        },
    },
    logic::rollcall::{
        auto_sign_data::{
            AutoSignResponse, RadarType, auto_sign_response::qr::QRSignSuccessResult,
        },
        location_utils::GeoPoint,
        sign_data::{RadarSign, SignData},
        utils::{generate_uuid, get_ts, string_similarity, uniform},
    },
};
use anyhow::{Result, anyhow, bail};
use dashmap::DashMap;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::LazyLock;
use tracing::{debug, info, trace, warn};

pub struct AutoSignRequest {
    pub device_id: String,
    pub session: String,
    pub client: SessionClient,
    pub course_id: i64,
    pub qq: i64,
    pub ua: &'static str,
}

impl AutoSignRequest {
    pub async fn check_signed_state(&self, activity_id: i64) -> Result<RollcallStatus> {
        let all_courses = Rollcalls::get_from_client(&self.client)
            .await
            .map_err(|e| anyhow!("错误: {e} 登录状态可能失效"))?;

        for per_course in all_courses.rollcalls {
            if per_course.rollcall_id == activity_id {
                return Ok(per_course.status);
            }
        }

        bail!("未找到活动 ID: {}", activity_id);
    }

    pub async fn number(&self, activity_id: i64) -> Result<AutoSignResponse> {
        let number = SignData::number(&self.client, self.course_id, activity_id).await?;
        let course_info = CourseData::get_from_client(&self.client, self.course_id).await?;
        let user_info = Profile::get(&self.session).await?;

        self.client
            .put_json(
                format!("https://lnt.xmu.edu.cn/api/rollcall/{activity_id}/answer_number_rollcall"),
                &json!({"deviceId": self.device_id, "numberCode": number}),
            )
            .await?;

        self.client
            .post_json(
                "https://lnt.xmu.edu.cn/statistics/api/learning-activity",
                &json!({
                    "is_mobile": true,
                    "user_agent": self.ua,
                    "user_id": user_info.id,
                    "user_no": user_info.user_no,
                    "user_name": user_info.name,
                    "org_id": 1,
                    "org_name": "课程中心",
                    "dep_name": user_info.department.name,
                    "course_id": self.course_id,
                    "activity_id": activity_id,
                    "activity_type": "rollcall",
                    "is_teacher": false,
                    "mode": "normal",
                    "enrollment_role": "student",
                    "channel": "app",
                    "ts": get_ts(),
                    "action": "sign",
                    "sub_type": "number",
                }),
            )
            .await?;

        let second_check = self.check_signed_state(activity_id).await.ok();

        Ok(AutoSignResponse::number_success(
            course_info.name.clone(),
            number.to_string(),
            second_check,
        ))
    }
}

impl AutoSignRequest {
    /// 自主点名（issue #30）：应答载荷只有设备 ID，不需要签到码或位置。
    pub async fn self_registration(&self, activity_id: i64) -> Result<AutoSignResponse> {
        let course_info = CourseData::get_from_client(&self.client, self.course_id).await?;

        let res = self
            .client
            .put_json(
                format!(
                    "https://lnt.xmu.edu.cn/api/rollcall/{activity_id}/answer_self_registration_rollcall"
                ),
                &json!({"deviceId": self.device_id}),
            )
            .await?;
        let status = res.status();
        if !status.is_success() {
            let body = res.text().await.unwrap_or_default();
            bail!("自主点名应答失败: HTTP {status} {body}");
        }

        let second_check = self.check_signed_state(activity_id).await.ok();

        Ok(AutoSignResponse::self_registration_success(
            course_info.name.clone(),
            second_check,
        ))
    }
}

impl AutoSignRequest {
    pub async fn qr(&self, activity_id: i64, qrcode: &str) -> Result<AutoSignResponse> {
        let course_info = CourseData::get_from_client(&self.client, self.course_id).await?;
        let user_info = Profile::get(&self.session).await?;

        let res = self
            .client
            .put_json(
                format!("https://lnt.xmu.edu.cn/api/rollcall/{activity_id}/answer_qr_rollcall"),
                &json!({
                    "data": qrcode,
                    "deviceId": self.device_id,
                }),
            )
            .await?;

        self.client
            .post_json(
                "https://lnt.xmu.edu.cn/statistics/api/learning-activity",
                &json!({
                    "is_mobile": true,
                    "user_agent": self.ua,
                    "user_id": user_info.id,
                    "user_no": user_info.user_no,
                    "user_name": user_info.name,
                    "org_id": 1,
                    "org_name": "课程中心",
                    "dep_name": user_info.department.name,
                    "course_id": self.course_id,
                    "activity_id": activity_id,
                    "activity_type": "rollcall",
                    "is_teacher": false,
                    "mode": "normal",
                    "enrollment_role": "student",
                    "channel": "app",
                    "ts": get_ts(),
                    "action": "sign",
                    "sub_type": "qr",
                }),
            )
            .await?;

        let sign_result = res.json_smart::<QRSignSuccessResult>().await?;

        Ok(AutoSignResponse::qr_success(
            course_info.name.clone(),
            sign_result,
        ))
    }
}

static AUTO_SIGN_CACHE: LazyLock<DashMap<(i64, i64), Arc<AutoSignRequest>>> =
    LazyLock::new(DashMap::new);

impl AutoSignRequest {
    pub async fn get(course_id: i64, qq: i64, client: SessionClient) -> Result<Arc<Self>> {
        if let Some(entry) = AUTO_SIGN_CACHE.get(&(qq, course_id)) {
            Ok(entry.value().clone())
        } else {
            let session = LOGIN_DATA.get(&qq).ok_or(anyhow!("请先登录"))?;
            let ua = client.get_ua();
            let ret = Arc::new(Self {
                device_id: generate_uuid(),
                session: session.lnt.clone(),
                client,
                course_id,
                qq,
                ua,
            });
            AUTO_SIGN_CACHE.insert((qq, course_id), ret.clone());
            Ok(ret)
        }
    }
}

impl AutoSignRequest {
    pub async fn radar_distance(
        client: &SessionClient,
        device_id: &str,
        activity_id: i64,
        latitude: f32,
        longitude: f32,
    ) -> Result<Option<f64>> {
        let accuracy = uniform(80.0..120.0);
        let res = client
            .put_json(
                format!(
                    "https://lnt.xmu.edu.cn/api/rollcall/{activity_id}/answer?api_version=1.76",
                ),
                &json!({"deviceId": device_id,
                        "latitude": latitude,
                        "longitude": longitude,
                        "speed": Value::Null,
                        "accuracy": accuracy,
                        "altitude": Value::Null,
                        "altitudeAccuracy": Value::Null,
                        "heading": Value::Null}),
            )
            .await?;

        let status = res.status();
        let body = res.text().await?;
        let snippet: String = body.chars().take(300).collect();
        // 官方移动端只把 200 当签上；失败时响应体带 error_code，不再给距离
        // （超出范围是 radar_out_of_rollcall_scope），这正是三点推算拿不到距离的原因。
        if !status.is_success() {
            let code = serde_json::from_str::<Value>(&body).ok().and_then(|v| {
                v.get("error_code")
                    .map(|c| c.to_string().trim_matches('"').to_string())
            });
            // 带上这次应答的坐标：超出范围的 400 有时状态已是 on_call_fine，要靠坐标分析原因。
            info!(activity_id, latitude, longitude, %status, error_code = ?code, body = %snippet, "雷达应答失败");
            match code.as_deref() {
                Some("radar_out_of_rollcall_scope") => bail!("不在雷达签到范围内"),
                Some("rollcall_position_invalid") => bail!("签到位置无效"),
                Some(code) => bail!("雷达应答失败: HTTP {status} {code}"),
                None => bail!("雷达应答失败: HTTP {status} {snippet}"),
            }
        }
        let radar_data: RadarSign = serde_json::from_str(&body)
            .map_err(|e| anyhow!("雷达应答解析失败: {e}，HTTP {status} {snippet}"))?;
        if radar_data.distance.is_none() {
            warn!(activity_id, latitude, longitude, %status, body = %snippet, "雷达应答没有返回距离");
        } else {
            info!(activity_id, latitude, longitude, distance = ?radar_data.distance, "雷达应答成功");
        }
        Ok(radar_data.distance)
    }

    /// 从签到名单里读回自己这次签到的距离。读不到（接口失败、名单里没有自己、距离为 null）就是 `None`。
    async fn own_distance(&self, activity_id: i64, user_id: i64) -> Option<f64> {
        match StudentRollcalls::get_from_client(&self.client, activity_id).await {
            Ok(data) => data
                .student_rollcalls
                .iter()
                .find(|s| s.student_id == Some(user_id))
                .and_then(|s| s.distance),
            Err(e) => {
                warn!(activity_id, error = %e, "从签到名单读回自己的雷达距离失败");
                None
            }
        }
    }

    async fn radar_inner(
        &self,
        activity_id: i64,
        loc_src: Arc<LocationStore>,
        random: bool,
        try_type: RadarType,
    ) -> Result<AutoSignResponse> {
        let loc = loc_src
            .pos
            .clone()
            .ok_or(anyhow!("位置设置错误，这个错误不应该发生"))?;
        let course_info = CourseData::get_from_client(&self.client, self.course_id).await?;
        let user_info = Profile::get(&self.session).await?;

        let (latitude, longitude) = if random {
            (
                loc.latitude + uniform(-0.0003..0.0003),
                loc.longitude + uniform(-0.0003..0.0003),
            )
        } else {
            (loc.latitude, loc.longitude)
        };

        // 应答失败（如报超出范围）不给距离，但学校可能照样把人记成已签到：
        // 回查一次，签上了就按这个地点算成功，免得接着三点推算白发请求。
        let mut early_check = None;
        let student_distance = match Self::radar_distance(
            &self.client,
            &self.device_id,
            activity_id,
            latitude,
            longitude,
        )
        .await
        {
            Ok(d) => d,
            Err(e) => match self.check_signed_state(activity_id).await {
                Ok(RollcallStatus::OnCallFine) => {
                    info!(qq = self.qq, activity_id, %try_type, error = %e, "雷达应答失败但回查已签到");
                    early_check = Some(RollcallStatus::OnCallFine);
                    None
                }
                _ => return Err(e),
            },
        };

        if let Some(d) = student_distance
            && d > 300.0
        {
            trace!(distance = d, "签到距离较远，可能签到失败");
            bail!("签到失败，距离过远，距离: {d} 米");
        }

        self.client
            .post_json(
                "https://lnt.xmu.edu.cn/statistics/api/learning-activity",
                &json!({
                    "is_mobile": true,
                        "user_agent": self.ua,
                        "user_id": user_info.id,
                        "user_no": user_info.user_no,
                        "user_name": user_info.name,
                        "org_id": 1,
                        "org_name": "课程中心",
                        "dep_name": user_info.department.name,
                        "course_id": self.course_id,
                        "activity_id": activity_id,
                        "activity_type": "rollcall",
                        "is_teacher": false,
                        "mode": "normal",
                        "enrollment_role": "student",
                        "channel": "app",
                        "ts": get_ts(),
                        "action": "sign",
                        "sub_type": "radar",}),
            )
            .await?;

        self.client
            .post_json(
                "https://lnt.xmu.edu.cn/statistics/api/rollcall/extra-data",
                &json!({
                        "is_mobile": true,
                        "user_agent": self.ua,
                        "user_id": user_info.id,
                        "user_no": user_info.user_no,
                        "user_name": user_info.name,
                        "org_id": 1,
                        "org_name": "课程中心",
                        "dep_id": user_info.department.id,
                        "dep_name": user_info.department.name,
                        "course_id": self.course_id,
                        "course_code": course_info.course_code,
                        "course_name": course_info.name,
                        "is_teacher": false,
                        "action_type": "participate",
                        "ts": get_ts(),
                        "rollcall_id": activity_id,
                        "accuracy": 90,
                        "student_distance": student_distance,
                        "device_id": self.device_id,
                        "student_status": "on_call_fine",
                        "location": {"lat": latitude, "lon": longitude},}),
            )
            .await?;

        let second_check = match early_check {
            Some(s) => Some(s),
            None => self.check_signed_state(activity_id).await.ok(),
        };

        // 共享给同场其他人的位置缓存以「二次确认已签到」为准：雷达应答可能不再带距离，
        // 只看距离的话缓存永远写不进去。拿不到二次确认时退回看距离。
        let confirmed = second_check == Some(RollcallStatus::OnCallFine);
        // 应答没带距离但已经签上：签到名单里自己那条会记下距离（没签上的一律是 null），多一次只读请求读回来。
        let student_distance = match student_distance {
            None if confirmed => self.own_distance(activity_id, user_info.id).await,
            d => d,
        };
        // 应答成功却既没距离、也没确认签上：别当成功返回，交给下一种方法接着试。
        if student_distance.is_none() && !confirmed {
            bail!("雷达应答没有距离，二次确认也没有签上");
        }
        if confirmed || student_distance.is_some_and(|d| d < 100.0) {
            SignData::location_write(activity_id, loc_src).await;
        } else if student_distance.is_some_and(|d| d > 300.0) {
            SignData::location_remove(activity_id).await?;
        }

        Ok(AutoSignResponse::radar_success(
            course_info.name.clone(),
            loc.name.to_string(),
            loc.latitude,
            loc.longitude,
            student_distance,
            try_type,
            second_check,
        ))
    }

    async fn radar_timetable(&self, activity_id: i64) -> Result<AutoSignResponse> {
        let data = crate::logic::rollcall::query_sign_time(self.qq)
            .ok_or(anyhow!("未找到用户的课程表数据"))?;
        let course_info = CourseData::get_from_client(&self.client, self.course_id).await?;

        let similarity_cal =
            |course_name: &str| -> f64 { string_similarity(course_name, &course_info.name) };

        let loc = data
            .times
            .iter()
            .map(|x| (similarity_cal(&x.name), x))
            .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

        let loc = loc.ok_or(anyhow!("获取时间表位置失败"))?.1.location.clone();

        self.radar_inner(activity_id, loc, true, RadarType::Timetable)
            .await
    }

    async fn radar_triple(&self, activity_id: i64, estimate: GeoPoint) -> Result<AutoSignResponse> {
        let loc =
            SignData::location_fix_triple(&self.client, activity_id, &self.device_id, estimate)
                .await?;

        self.radar_inner(activity_id, loc, true, RadarType::Triple)
            .await
    }

    /// 最后的兜底：三点推算的坐标不在任何已知的楼附近，就直接拿这个坐标去签，位置报「未知」。
    /// 不加随机偏移——这个点本身就是推算出来的，再抖动只会离得更远。
    async fn radar_triple_unknown(
        &self,
        activity_id: i64,
        estimate: GeoPoint,
    ) -> Result<AutoSignResponse> {
        // 校区取离推算点最近的已知楼所在的校区，只用于显示。
        let region = LOCATIONS
            .find(estimate.lat, estimate.lon, f64::MAX)
            .map(|l| l.region.clone())
            .unwrap_or(Region::XiangAn);
        let loc = Location::new(region, "未知", estimate.lon, estimate.lat);
        let loc = Arc::new(LocationStore::from(loc));

        self.radar_inner(activity_id, loc, false, RadarType::TripleUnknown)
            .await
    }

    /// 按用户指定的地点签（/radarsign）。answer PUT 一发出就算提交，出错时回查真实状态。
    pub async fn radar_manual(
        &self,
        activity_id: i64,
        loc: Arc<Location>,
    ) -> Result<AutoSignResponse> {
        let loc = Arc::new(LocationStore::from(loc));
        match self
            .radar_inner(activity_id, loc, true, RadarType::Manual)
            .await
        {
            Ok(r) => Ok(r),
            Err(e) => {
                if let Ok(RollcallStatus::OnCallFine) = self.check_signed_state(activity_id).await {
                    let course_info =
                        CourseData::get_from_client(&self.client, self.course_id).await?;
                    return Ok(AutoSignResponse::radar_rechecked(course_info.name.clone()));
                }
                Err(e)
            }
        }
    }

    /// 命中“已有人成功(<100m)”的位置缓存时，直接复用，避免逐个探测以减少请求次数。
    async fn radar_cache(&self, activity_id: i64) -> Result<AutoSignResponse> {
        let loc = SignData::location(activity_id)
            .await
            .ok_or(anyhow!("无可用的签到位置缓存"))?;

        self.radar_inner(activity_id, loc, true, RadarType::Cache)
            .await
    }
}

impl AutoSignRequest {
    pub async fn radar(&self, activity_id: i64) -> Result<AutoSignResponse> {
        let qq = self.qq;
        match self.radar_cache(activity_id).await {
            Ok(r) => return Ok(r),
            Err(e) => debug!(qq, activity_id, error = %e, "雷达签到：缓存法未成功"),
        }
        match self.radar_timetable(activity_id).await {
            Ok(r) => return Ok(r),
            Err(e) => info!(qq, activity_id, error = %e, "雷达签到：课程表法未成功"),
        }
        // 三点推算只测一次，吸附已知楼失败时，坐标留给最后的兜底。
        let estimate =
            match SignData::triple_estimate(&self.client, activity_id, &self.device_id).await {
                Ok(p) => Some(p),
                Err(e) => {
                    info!(qq, activity_id, error = %e, "雷达签到：三点推算失败");
                    None
                }
            };
        if let Some(p) = estimate {
            match self.radar_triple(activity_id, p).await {
                Ok(r) => return Ok(r),
                Err(e) => info!(qq, activity_id, error = %e, "雷达签到：三点定位法未成功"),
            }
        }
        // 不再逐个楼去测距：位置库有四百多个点，最坏要发几百次请求。
        // 兜底：三种策略都“失败”，但每次尝试其实都已向 /answer 提交过位置，
        // 服务端可能已据此把该活动记为已签到（如距离>300 的客户端保护先返回、
        // 或某次提交后的下游步骤出错）。这里回查真实状态，避免误报失败。
        if let Ok(RollcallStatus::OnCallFine) = self.check_signed_state(activity_id).await {
            let course_info = CourseData::get_from_client(&self.client, self.course_id).await?;
            // 诊断：超出范围却记成已签到时，签到名单里给自己记的距离是多少（只在这条路上多读一次）。
            let recorded = match Profile::get(&self.session).await {
                Ok(user) => self.own_distance(activity_id, user.id).await,
                Err(_) => None,
            };
            info!(
                qq,
                activity_id,
                recorded_distance = ?recorded,
                "雷达签到：各方法都没拿到距离，但服务端回查已签到"
            );
            return Ok(AutoSignResponse::radar_rechecked(course_info.name.clone()));
        }
        // 真的都失败了：拿三点推算出的原始坐标直接签，位置报「未知」。
        if let Some(p) = estimate {
            warn!(
                qq,
                activity_id,
                lat = p.lat,
                lon = p.lon,
                "雷达签到：各方法都失败，用三点推算的原始坐标兜底（位置未知）"
            );
            match self.radar_triple_unknown(activity_id, p).await {
                Ok(r) => return Ok(r),
                Err(e) => warn!(
                    qq,
                    activity_id,
                    lat = p.lat,
                    lon = p.lon,
                    error = %e,
                    "雷达签到：三点推算兜底也失败"
                ),
            }
        }
        bail!("所有尝试雷达签到失败")
    }
}
