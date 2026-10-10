use crate::api::{
    storage::HotTable,
    xmu_service::jw::{LocationStore, ScheduleCourseTime, legacy::ScheduleCourseTimeV4},
};
use smol_str::SmolStr;
use std::sync::LazyLock;

/// 课表主表（v5：带校区）。所有写入只落这张表。
pub static TIMETABLE_DATA: LazyLock<HotTable<i64, ScheduleCourseTime>> =
    LazyLock::new(|| HotTable::new("logic_command_sign_time_v5"));

/// 旧版课表（v4，没有校区），**只读**。启动时把还没迁的行迁到 v5，原表留着不删，
/// 万一要回滚旧版本数据还在。确认没人停在 v4 之后连同 `legacy` 模块一起移除。
pub static TIMETABLE_DATA_V4: LazyLock<HotTable<i64, ScheduleCourseTimeV4>> =
    LazyLock::new(|| HotTable::new("logic_command_sign_time_v4"));

pub static TIMETABLE_GROUP: LazyLock<HotTable<i64, i64>> =
    LazyLock::new(|| HotTable::new("logic_command_sign_time_group_v3"));

pub use super::super::login::LOGIN_DATA;

pub static SIGN_NUMBER_DATA: LazyLock<HotTable<i64, SmolStr>> =
    LazyLock::new(|| HotTable::new("logic_command_sign_number"));

pub static SIGN_LOCATION_DATA: LazyLock<HotTable<i64, LocationStore>> =
    LazyLock::new(|| HotTable::new("logic_command_sign_location"));
