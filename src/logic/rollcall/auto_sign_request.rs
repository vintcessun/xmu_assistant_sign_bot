use super::data::LOGIN_DATA;
use crate::{
    abi::utils::SmartJsonExt,
    api::{
        network::SessionClient,
        xmu_service::{
            jw::LocationStore,
            jw::{CourseTime, ScheduleCourseTime},
            lnt::{CourseData, Profile, Rollcalls, StudentRollcalls, rollcalls::RollcallStatus},
            location::Location,
        },
    },
    logic::rollcall::{
        auto_sign_data::{
            AutoSignResponse, RadarType, auto_sign_response::qr::QRSignSuccessResult,
        },
        course_index::qq_for_course,
        query_sign_time,
        radar_plan::{
            self, Candidate, Claim, RADAR_WAIT, Source, TRUSTED_DISTANCE, build_candidates,
            by_frequency, campus_fallbacks, describe, history_spots, record_history,
        },
        sign_data::{RadarSign, SignData},
        utils::{generate_uuid, get_ts, string_similarity, uniform},
    },
};
use anyhow::{Result, anyhow, bail};
use dashmap::DashMap;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::LazyLock;
use tracing::{info, warn};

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

static DEVICE_ID_CACHE: LazyLock<DashMap<(i64, i64), String>> = LazyLock::new(DashMap::new);

fn device_id_for(qq: i64, course_id: i64) -> String {
    DEVICE_ID_CACHE
        .entry((qq, course_id))
        .or_insert_with(generate_uuid)
        .value()
        .clone()
}

impl AutoSignRequest {
    pub async fn get(course_id: i64, qq: i64, client: SessionClient) -> Result<Arc<Self>> {
        let session = LOGIN_DATA.get(&qq).ok_or(anyhow!("请先登录"))?;
        let ua = client.get_ua();
        Ok(Arc::new(Self {
            device_id: device_id_for(qq, course_id),
            session: session.lnt.clone(),
            client,
            course_id,
            qq,
            ua,
        }))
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

        let student_distance = Self::radar_distance(
            &self.client,
            &self.device_id,
            activity_id,
            latitude,
            longitude,
        )
        .await?;

        // 现在的接口只有签在范围内才回 200，回了就是签上了；老师设的范围 100–500 米不等，
        // 距离远不代表失败，不能再按距离判失败（那样会白发更多应答）。
        if let Some(d) = student_distance
            && d > 300.0
        {
            info!(activity_id, distance = d, "雷达签上了，但距离较远");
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

        let second_check = self.check_signed_state(activity_id).await.ok();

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
        if confirmed || student_distance.is_some_and(|d| d < TRUSTED_DISTANCE) {
            SignData::location_write(activity_id, loc_src).await;
        } else if student_distance.is_some_and(|d| d > 300.0) {
            SignData::location_remove(activity_id).await?;
        }
        // 同课历史位置：确认签上、且距离在 100 米内（一定在教室附近）才记，下次这门课第一个试它。
        if confirmed && student_distance.is_some_and(|d| d < TRUSTED_DISTANCE) && loc.name != "未知"
        {
            match record_history(self.course_id, &loc, 1, chrono::Utc::now().timestamp()) {
                Ok(()) => info!(
                    course_id = self.course_id,
                    activity_id,
                    location = loc.name,
                    "记下同课历史位置"
                ),
                Err(e) => warn!(course_id = self.course_id, error = %e, "写同课历史位置失败"),
            }
        }
        info!(
            qq = self.qq,
            course_id = self.course_id,
            activity_id,
            method = %try_type,
            location = loc.name,
            distance = ?student_distance,
            second_check = ?second_check,
            "雷达签到成功"
        );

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

    /// 收集这场点名的候选地点：同课历史位置、自己的课表、同学的课表、校区常用楼。
    /// 只读本地数据，外加一次（通常有缓存的）课程信息请求。
    async fn radar_candidates(&self, activity_id: i64) -> Result<Vec<Candidate>> {
        let course_info = CourseData::get_from_client(&self.client, self.course_id).await?;
        let code = course_info.course_code.as_str();
        let own = query_sign_time(self.qq);

        let history_full = history_spots(self.course_id);
        let history_log: Vec<String> = history_full
            .iter()
            .map(|(s, _)| format!("{}x{}", s.name, s.count))
            .collect();
        let history: Vec<Arc<Location>> = history_full.into_iter().map(|(_, l)| l).collect();
        let own_entry = own
            .as_deref()
            .and_then(|t| timetable_entry(t, code, Some(&course_info.name)));
        let own_raw = own_entry.and_then(|x| x.location.location_str.clone());
        let mine: Vec<Arc<Location>> = own_entry
            .and_then(|x| x.location.pos.clone().map(Arc::new))
            .into_iter()
            .collect();
        // 同学的课表只按班级代码精确对（BJDM ≡ course_code），不猜名字。
        let classmates = qq_for_course(self.course_id).await.unwrap_or_default();
        let theirs = by_frequency(
            classmates
                .iter()
                .filter(|&&qq| qq != self.qq)
                .filter_map(|&qq| query_sign_time(qq))
                .filter_map(|t| {
                    timetable_entry(&t, code, None)
                        .and_then(|x| x.location.pos.clone().map(Arc::new))
                })
                .collect(),
        );
        let region = own.as_ref().and_then(|t| t.campus.clone()).or_else(|| {
            history
                .iter()
                .chain(&mine)
                .chain(&theirs)
                .next()
                .map(|l| l.region.clone())
        });
        let campus = region.map(|r| campus_fallbacks(&r)).unwrap_or_default();

        let classmate_names: Vec<&str> = theirs.iter().map(|l| l.name).collect();
        let candidates = build_candidates(vec![
            (Source::History, history),
            (Source::Timetable, mine),
            (Source::Classmate, theirs),
            (Source::Campus, campus),
        ]);
        info!(
            qq = self.qq,
            activity_id,
            course_id = self.course_id,
            course_code = code,
            history = ?history_log,
            own_timetable = ?own_raw,
            classmates = classmates.len(),
            classmate_locations = ?classmate_names,
            candidates = %describe(&candidates),
            "雷达签到：建好本场候选队列"
        );
        Ok(candidates)
    }

    // async fn radar_triple(&self, activity_id: i64, estimate: GeoPoint) -> Result<AutoSignResponse> {
    // let loc =
    // SignData::location_fix_triple(&self.client, activity_id, &self.device_id, estimate)
    // .await?;

    // self.radar_inner(activity_id, loc, true, RadarType::Triple)
    // .await
    // }

    // /// 最后的兜底：三点推算的坐标不在任何已知的楼附近，就直接拿这个坐标去签，位置报「未知」。
    // /// 不加随机偏移——这个点本身就是推算出来的，再抖动只会离得更远。
    // async fn radar_triple_unknown(
    // &self,
    // activity_id: i64,
    // estimate: GeoPoint,
    // ) -> Result<AutoSignResponse> {
    // // 校区取离推算点最近的已知楼所在的校区，只用于显示。
    // let region = LOCATIONS
    // .find(estimate.lat, estimate.lon, f64::MAX)
    // .map(|l| l.region.clone())
    // .unwrap_or(Region::XiangAn);
    // let loc = Location::new(region, "未知", estimate.lon, estimate.lat);
    // let loc = Arc::new(LocationStore::from(loc));

    // self.radar_inner(activity_id, loc, false, RadarType::TripleUnknown)
    // .await
    // }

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
    /// 雷达签到：先用本场缓存，再从本场候选队列里领还没人试过的地点，每人最多应答
    /// [`radar_plan::MAX_CLAIMS_PER_USER`] 个候选。候选都试过还没签上，就提醒用户用 /radarsign 手动指定。
    pub async fn radar(&self, activity_id: i64) -> Result<AutoSignResponse> {
        let qq = self.qq;
        let mut answers = 0;
        let mut cache_tried = false;
        let mut waited = false;
        loop {
            // 本场已经有人签上：直接用他的位置。
            if !cache_tried && SignData::location(activity_id).await.is_some() {
                cache_tried = true;
                answers += 1;
                radar_plan::note_cache_answer(activity_id);
                match self.radar_cache(activity_id).await {
                    Ok(r) => {
                        radar_plan::note_signed(activity_id, qq, "缓存法");
                        return Ok(r);
                    }
                    Err(e) => {
                        info!(qq, activity_id, course_id = self.course_id, error = %e, "雷达签到：本场缓存位置没签上")
                    }
                }
                continue;
            }
            let candidates = if radar_plan::has_plan(activity_id) {
                Vec::new()
            } else {
                self.radar_candidates(activity_id).await?
            };
            match radar_plan::claim(activity_id, self.course_id, qq, move || candidates) {
                Claim::Try(index, c) => {
                    answers += 1;
                    info!(qq, activity_id, course_id = self.course_id, index, source = %c.source.radar_type(), location = c.loc.name, "雷达签到：领到候选地点");
                    let how = c.source.radar_type().to_string();
                    let loc = Arc::new(LocationStore::from(c.loc));
                    let r = self
                        .radar_inner(activity_id, loc, true, c.source.radar_type())
                        .await;
                    radar_plan::release(activity_id);
                    match r {
                        Ok(r) => {
                            radar_plan::note_signed(activity_id, qq, &how);
                            return Ok(r);
                        }
                        Err(e) => {
                            info!(qq, activity_id, course_id = self.course_id, index, error = %e, "雷达签到：候选地点没签上")
                        }
                    }
                }
                // 候选都被别人领走了、还在试：在本地等一会儿他们的结果（不发请求），再看缓存。
                Claim::Wait if !waited => {
                    waited = true;
                    info!(
                        qq,
                        activity_id, "雷达签到：候选都被别人领走了，等他们的结果"
                    );
                    let start = std::time::Instant::now();
                    while SignData::location(activity_id).await.is_none()
                        && radar_plan::busy(activity_id)
                        && start.elapsed() < RADAR_WAIT
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    }
                }
                other => {
                    let why = match other {
                        Claim::Capped => "本人领满",
                        Claim::Exhausted => "候选都试过了",
                        _ => "等过了还没结果",
                    };
                    info!(qq, activity_id, answers, why, "雷达签到：不再领候选");
                    break;
                }
            }
        }
        // 发过应答的才回查：报错前学校可能已经记上了。
        if answers > 0
            && let Ok(RollcallStatus::OnCallFine) = self.check_signed_state(activity_id).await
        {
            let course_info = CourseData::get_from_client(&self.client, self.course_id).await?;
            // 诊断：签到名单里给自己记的距离（只在这条路上多读一次）。
            let recorded = match Profile::get(&self.session).await {
                Ok(user) => self.own_distance(activity_id, user.id).await,
                Err(_) => None,
            };
            info!(
                qq,
                activity_id,
                recorded_distance = ?recorded,
                "雷达签到：应答都没成功，但服务端回查已签到"
            );
            radar_plan::note_signed(activity_id, qq, "回查已签到");
            return Ok(AutoSignResponse::radar_rechecked(course_info.name.clone()));
        }
        if radar_plan::done_for(activity_id, qq) {
            let course_info = CourseData::get_from_client(&self.client, self.course_id).await?;
            info!(
                qq,
                activity_id, answers, "雷达签到：本场候选地点都试过了，提醒手动指定"
            );
            radar_plan::note_manual(activity_id, qq);
            return Ok(AutoSignResponse::radar_need_manual(
                course_info.name.clone(),
            ));
        }
        bail!("雷达签到这次没签上（应答 {answers} 次），等同场其他人的结果")
    }
}

/// 课表里这门课的那一节。先按班级代码精确对；给了 `similar_name` 时对不上再按课程名最像的那节。
fn timetable_entry<'a>(
    t: &'a ScheduleCourseTime,
    code: &str,
    similar_name: Option<&str>,
) -> Option<&'a CourseTime> {
    let exact = (!code.is_empty())
        .then(|| t.times.iter().find(|x| x.class_code == code))
        .flatten();
    exact.or_else(|| {
        let name = similar_name?;
        t.times
            .iter()
            .map(|x| (string_similarity(&x.name, name), x))
            .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
            .map(|x| x.1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_remains_stable_per_user_and_course() {
        let id1 = device_id_for(993839198, 111797);
        let id2 = device_id_for(993839198, 111797);
        let other_course = device_id_for(993839198, 112826);
        let other_user = device_id_for(100000001, 111797);
        assert_eq!(id1, id2);
        assert_ne!(id1, other_course);
        assert_ne!(id1, other_user);
    }
}
