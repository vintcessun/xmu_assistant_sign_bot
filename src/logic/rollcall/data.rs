use crate::api::{
    jpush::client::Credentials as JPushCredentials,
    storage::HotTable,
    xmu_service::jw::{LocationStore, ScheduleCourseTime},
};
use smol_str::SmolStr;
use std::sync::LazyLock;

/// 课表主表（v5：带校区）。所有写入只落这张表。
pub static TIMETABLE_DATA: LazyLock<HotTable<i64, ScheduleCourseTime>> =
    LazyLock::new(|| HotTable::new("logic_command_sign_time_v5"));

pub static TIMETABLE_GROUP: LazyLock<HotTable<i64, i64>> =
    LazyLock::new(|| HotTable::new("logic_command_sign_time_group_v3"));

pub use super::super::login::LOGIN_DATA;

pub static SIGN_NUMBER_DATA: LazyLock<HotTable<i64, SmolStr>> =
    LazyLock::new(|| HotTable::new("logic_command_sign_number"));

/// JPush 试验：每门课一台设备的注册凭证，course_id -> 凭证。
pub static JPUSH_CREDENTIALS: LazyLock<HotTable<i64, JPushCredentials>> =
    LazyLock::new(|| HotTable::new("logic_jpush_course_credentials_v1"));

pub static SIGN_LOCATION_DATA: LazyLock<HotTable<i64, LocationStore>> =
    LazyLock::new(|| HotTable::new("logic_command_sign_location"));

/// 用户是否开启 LNT 课程通知推送（/notice on|off），qq -> enabled。
pub static LNT_NOTICE_DATA: LazyLock<HotTable<i64, bool>> =
    LazyLock::new(|| HotTable::new("logic_command_lnt_notice_v1"));
