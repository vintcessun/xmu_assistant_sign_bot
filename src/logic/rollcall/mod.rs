mod api;
mod auto_sign;
mod auto_sign_data;
mod auto_sign_request;
mod course_index;
mod data;
mod jpush_watch;
mod lnt_notice;
mod num_sign;
// 三点推算已停用：学校接口超出范围不再给距离，算不出位置。代码留着备查。
// mod location_utils;
mod push_sign;
mod qr_sign;
mod qr_sign_parse;
mod radar_plan;
mod radar_sign;
mod sign;
mod sign_data;
mod spec_sign;
mod time;
mod time_sign;
mod timetable;
mod utils;
mod watch;

pub use api::SignApiHandler;
pub use auto_sign::AutoSignHandler;
pub use lnt_notice::NoticeHandler;
pub use num_sign::NumSignHandler;
pub use push_sign::PushSignHandler;
pub use qr_sign::QrSignHandler;
pub use radar_sign::RadarSignHandler;
pub use sign::SignHandler;
pub use spec_sign::SpecSignHandler;
pub use timetable::DelSignTimeHandler;
pub use timetable::SetGroupHandler;
pub use timetable::SignTimeHandler;

pub use auto_sign::auto_sign_request;
pub use course_index::{qq_for_course, spawn_background_tasks, spawn_remove, spawn_upsert};
pub use push_sign::push_sign_request;
pub use qr_sign::qr_sign_request;
pub use sign::sign_request;
pub use spec_sign::spec_sign_request;
pub use timetable::{
    is_sign_time_active_now, query_sign_group, query_sign_time, update_sign_group, update_sign_time,
};
