use serde::{Deserialize, Serialize};
use std::{
    fmt::Debug,
    sync::{Arc, LazyLock},
};

pub static LOCATIONS: LazyLock<LocationService> = LazyLock::new(|| {
    LocationService::new([
        Location::new(Region::XiangAn, "学武", 118.313_79, 24.605_488),
        Location::new(Region::XiangAn, "西部片区2号", 118.299_904, 24.604_252),
        Location::new(Region::XiangAn, "一期田径场", 118.318_87, 24.608_957),
        Location::new(Region::XiangAn, "西部片区4号", 118.300_186, 24.605_27),
        Location::new(Region::XiangAn, "文宣", 118.309_97, 24.605_28),
        Location::new(Region::XiangAn, "坤銮", 118.312_744, 24.605_589),
        Location::new(Region::XiangAn, "南存钿", 118.318_86, 24.604_958),
        Location::new(Region::XiangAn, "佘明培游泳馆", 118.311_92, 24.610_806),
        Location::new(Region::XiangAn, "爱秋体育馆", 118.310_51, 24.611_519),
        Location::new(Region::XiangAn, "一期篮球场", 118.317_24, 24.608_389),
        Location::new(Region::XiangAn, "新工科", 118.310_3, 24.614_68),
        Location::new(Region::XiangAn, "德旺图书馆", 118.311_41, 24.605_6),
        Location::new(Region::XiangAn, "教学楼5号", 118.309_05, 24.604_89),
        Location::new(Region::XiangAn, "二期田径场", 118.302_666, 24.609_406),
        Location::new(Region::XiangAn, "二期篮球场", 118.303, 24.610_474),
        Location::new(Region::XiangAn, "西部片区正信", 118.300_39, 24.603_584),
        Location::new(Region::XiangAn, "西部片区益海嘉里", 118.300_995, 24.604_538),
        Location::new(Region::XiangAn, "西部片区5号", 118.301_51, 24.605_577),
        Location::new(Region::SiMing, "海韵", 118.113_84, 24.430_412),
        Location::new(Region::SiMing, "庄汉水", 118.096_52, 24.437_782),
        Location::new(Region::XiangAn, "航院大楼", 118.311_13, 24.60862),
        Location::new(Region::SiMing, "集美", 118.09632, 24.436747),
        Location::new(Region::XiangAn, "5号楼", 118.309_1, 24.604_91),
        Location::new(Region::XiangAn, "黄朝阳楼", 118.30727, 24.604607),
        Location::new(Region::SiMing, "祖营楼", 118.097_046, 24.436_758),
        Location::new(Region::XiangAn, "图书馆香山", 118.311_424, 24.605_495),
        Location::new(Region::SiMing, "钟铭选楼", 118.093_864, 24.436_96),
        Location::new(Region::SiMing, "联兴楼", 118.099_44, 24.434_107),
        Location::new(Region::XiangAn, "希平楼", 118.317_6, 24.605_528),
        Location::new(Region::SiMing, "艺术学院", 118.109_67, 24.430_94),
        Location::new(Region::XiangAn, "金泉楼", 118.315_56, 24.606_601),
        Location::new(Region::SiMing, "基金楼", 118.095_78, 24.437_609),
        Location::new(Region::SiMing, "群贤二", 118.095_6, 24.437_1),
        Location::new(Region::SiMing, "德贞楼", 118.101_67, 24.433_97),
        Location::new(Region::XiangAn, "跃进楼", 118.307_58, 24.605_894),
        // 以下来自厦大官方校园地图（map.xmu.edu.cn）公开楼宇接口，2026-10-08 抓取，见 PR #6。
        // 同是 GCJ-02，但比原有实测点整体偏西约 17m、偏北约 11m，已按 27 对同楼的中位数校正；和原有点重复的楼不收。
        // 名字越长越靠前：query 取第一个被包含的名字，免得“芙蓉1”抢走“芙蓉10”。
        Location::new(
            Region::XiangAn,
            "醇醚酯化工清洁生产国家工程实验室",
            118.31713,
            24.607393,
        ),
        Location::new(
            Region::XiangAn,
            "厦门大学幼儿园翔安园区",
            118.30484,
            24.602854,
        ),
        Location::new(
            Region::SiMing,
            "圣诺有色金属研究院大楼",
            118.09786,
            24.439888,
        ),
        Location::new(
            Region::SiMing,
            "曾厝垵学生公寓1期食堂",
            118.115585,
            24.437475,
        ),
        Location::new(
            Region::SiMing,
            "曾厝垵学生公寓2期食堂",
            118.11747,
            24.438473,
        ),
        Location::new(Region::SiMing, "曾厝垵学生公寓教学楼", 118.11599, 24.436968),
        Location::new(Region::XiangAn, "污水及再生水处理站", 118.314995, 24.603695),
        Location::new(Region::XiangAn, "实验动物中心二期", 118.30804, 24.609627),
        Location::new(Region::XiangAn, "国际学术交流中心", 118.30564, 24.602983),
        Location::new(Region::SiMing, "物理机电航空大楼", 118.11238, 24.431042),
        Location::new(Region::SiMing, "高尔夫教学练习场", 118.10404, 24.441),
        Location::new(Region::SiMing, "海韵学生公寓大门", 118.11675, 24.437555),
        Location::new(Region::ZhangZhou, "公共教学楼1号楼", 118.046265, 24.364717),
        Location::new(Region::SiMing, "厦门大学幼儿园", 118.10371, 24.43262),
        Location::new(Region::SiMing, "特种材料实验室", 118.09873, 24.441427),
        Location::new(Region::SiMing, "建南矿泉水公司", 118.103035, 24.44109),
        Location::new(Region::ZhangZhou, "南区食堂、超市", 118.04809, 24.361912),
        Location::new(Region::XiangAn, "能源材料大楼", 118.3187, 24.60626),
        Location::new(Region::XiangAn, "实验动物中心", 118.307785, 24.608839),
        Location::new(Region::XiangAn, "分子影像大楼", 118.30665, 24.606985),
        Location::new(Region::XiangAn, "高尔夫练习场", 118.30884, 24.613049),
        Location::new(Region::SiMing, "王清明游泳馆", 118.093414, 24.43564),
        Location::new(Region::SiMing, "科学艺术中心", 118.09812, 24.435686),
        Location::new(Region::SiMing, "大学路派出所", 118.09958, 24.440685),
        Location::new(Region::SiMing, "海韵科研楼1", 118.112076, 24.430624),
        Location::new(Region::SiMing, "海韵科研楼2", 118.1123, 24.430197),
        Location::new(Region::SiMing, "海滨东区校门", 118.11036, 24.429739),
        Location::new(Region::SiMing, "海滨东区01", 118.107704, 24.432655),
        Location::new(Region::SiMing, "海滨东区02", 118.107704, 24.432928),
        Location::new(Region::SiMing, "海滨东区03", 118.107735, 24.433163),
        Location::new(Region::SiMing, "海滨东区04", 118.10792, 24.432674),
        Location::new(Region::SiMing, "海滨东区07", 118.108345, 24.432558),
        Location::new(Region::SiMing, "海滨东区15", 118.10984, 24.432026),
        Location::new(Region::SiMing, "海滨东区08", 118.10834, 24.4328),
        Location::new(Region::SiMing, "海滨东区06", 118.108315, 24.432331),
        Location::new(Region::SiMing, "海滨东区09", 118.10818, 24.433105),
        Location::new(Region::SiMing, "海滨东区10", 118.10859, 24.432335),
        Location::new(Region::SiMing, "海滨东区11", 118.1088, 24.432568),
        Location::new(Region::SiMing, "海滨东区12", 118.10929, 24.432297),
        Location::new(Region::SiMing, "海滨东区13", 118.10923, 24.432543),
        Location::new(Region::SiMing, "海滨东区16", 118.10964, 24.43225),
        Location::new(Region::SiMing, "海滨东区14", 118.10974, 24.431843),
        Location::new(Region::SiMing, "海滨东区17", 118.10975, 24.4325),
        Location::new(Region::SiMing, "海滨东区18", 118.1104, 24.431787),
        Location::new(Region::SiMing, "海滨东区19", 118.11038, 24.432098),
        Location::new(Region::SiMing, "海滨东区20", 118.11041, 24.432358),
        Location::new(Region::SiMing, "海滨东区21", 118.11037, 24.432602),
        Location::new(Region::SiMing, "海滨东区05", 118.10794, 24.43291),
        Location::new(Region::SiMing, "海滨东区22", 118.11086, 24.431814),
        Location::new(Region::SiMing, "海滨东区23", 118.11086, 24.43228),
        Location::new(Region::SiMing, "海滨东区24", 118.11079, 24.432562),
        Location::new(Region::SiMing, "海滨东区27", 118.11146, 24.431862),
        Location::new(Region::SiMing, "海滨东区25", 118.11106, 24.432816),
        Location::new(Region::SiMing, "海滨东区28", 118.11131, 24.432089),
        Location::new(Region::SiMing, "海滨东区29", 118.11174, 24.43216),
        Location::new(Region::SiMing, "海滨东区26", 118.11113, 24.431883),
        Location::new(Region::SiMing, "海滨东区30", 118.11146, 24.432562),
        Location::new(Region::SiMing, "博士后公寓1", 118.10569, 24.434288),
        Location::new(Region::SiMing, "博士后公寓2", 118.105354, 24.434044),
        Location::new(Region::SiMing, "博士后公寓3", 118.10561, 24.43381),
        Location::new(Region::SiMing, "博士后公寓4", 118.10564, 24.433634),
        Location::new(Region::ZhangZhou, "主楼群1号楼", 118.04812, 24.365519),
        Location::new(Region::ZhangZhou, "主楼群2号楼", 118.04799, 24.366146),
        Location::new(Region::ZhangZhou, "主楼群4号楼", 118.04799, 24.367746),
        Location::new(Region::ZhangZhou, "主楼群5号楼", 118.04818, 24.36837),
        Location::new(Region::ZhangZhou, "学生活动中心", 118.04368, 24.372734),
        Location::new(Region::XiangAn, "综合实验楼", 118.310234, 24.615221),
        Location::new(Region::XiangAn, "后勤综合楼", 118.307594, 24.610464),
        Location::new(Region::XiangAn, "物理天文台", 118.30746, 24.60721),
        Location::new(Region::XiangAn, "资产处仓库", 118.30753, 24.61009),
        Location::new(Region::XiangAn, "一期网球场", 118.31738, 24.609388),
        Location::new(Region::XiangAn, "一期排球场", 118.31703, 24.609674),
        Location::new(Region::SiMing, "保欣丽英楼", 118.09776, 24.438026),
        Location::new(Region::SiMing, "建南大会堂", 118.09804, 24.434288),
        Location::new(Region::SiMing, "演武运动场", 118.09598, 24.434862),
        Location::new(Region::SiMing, "化学报告厅", 118.09454, 24.437815),
        Location::new(Region::SiMing, "台湾研究院", 118.09531, 24.437515),
        Location::new(Region::SiMing, "厦大幼儿园", 118.09986, 24.440329),
        Location::new(Region::SiMing, "后勤综合楼", 118.10314, 24.435408),
        Location::new(Region::SiMing, "石井4-5", 118.10264, 24.434284),
        Location::new(Region::SiMing, "海韵办公楼", 118.113205, 24.429932),
        Location::new(Region::SiMing, "海韵实验楼", 118.1132, 24.430689),
        Location::new(Region::SiMing, "东区综合楼", 118.10957, 24.431814),
        Location::new(Region::SiMing, "海韵园校门", 118.114456, 24.429897),
        Location::new(Region::SiMing, "勤业1-3", 118.10097, 24.43778),
        Location::new(Region::SiMing, "凌峰电镜楼", 118.09792, 24.440453),
        Location::new(Region::XiangAn, "芙蓉10", 118.314354, 24.612183),
        Location::new(Region::XiangAn, "南安13", 118.31648, 24.612381),
        Location::new(Region::XiangAn, "南安12", 118.316505, 24.61202),
        Location::new(Region::XiangAn, "南安11", 118.31654, 24.611677),
        Location::new(Region::XiangAn, "南安10", 118.317116, 24.61235),
        Location::new(Region::XiangAn, "竞丰餐厅", 118.3175, 24.610964),
        Location::new(Region::XiangAn, "能源学院", 118.317406, 24.606565),
        Location::new(Region::XiangAn, "周隆泉楼", 118.31557, 24.605438),
        Location::new(Region::XiangAn, "林积灿楼", 118.31599, 24.60911),
        Location::new(Region::XiangAn, "国光10", 118.30367, 24.611092),
        Location::new(Region::XiangAn, "国光11", 118.303734, 24.611418),
        Location::new(Region::XiangAn, "笃行10", 118.303696, 24.610128),
        Location::new(Region::XiangAn, "丰庭餐厅", 118.302956, 24.608007),
        Location::new(Region::XiangAn, "博学10", 118.306145, 24.61255),
        Location::new(Region::XiangAn, "博学11", 118.30619, 24.612875),
        Location::new(Region::XiangAn, "曾宪梓楼", 118.30675, 24.606295),
        Location::new(Region::XiangAn, "学生广场", 118.31395, 24.607841),
        Location::new(Region::SiMing, "桂华山楼", 118.09644, 24.437338),
        Location::new(Region::SiMing, "卢嘉锡楼", 118.094086, 24.437838),
        Location::new(Region::SiMing, "蔡清洁楼", 118.09981, 24.434277),
        Location::new(Region::SiMing, "风雨球场", 118.10057, 24.434645),
        Location::new(Region::SiMing, "南光餐厅", 118.09953, 24.434923),
        Location::new(Region::SiMing, "曾呈奎楼", 118.095314, 24.433043),
        Location::new(Region::SiMing, "勤业餐厅", 118.10034, 24.438156),
        Location::new(Region::SiMing, "黄宜弘楼", 118.1, 24.433939),
        Location::new(Region::SiMing, "嘉庚广场", 118.0979, 24.436916),
        Location::new(Region::SiMing, "海滨食堂", 118.106544, 24.432241),
        Location::new(Region::SiMing, "芙蓉12", 118.10142, 24.43596),
        Location::new(Region::SiMing, "芙蓉10", 118.10144, 24.435635),
        Location::new(Region::SiMing, "芙蓉11", 118.102394, 24.435177),
        Location::new(Region::SiMing, "芙蓉餐厅", 118.10228, 24.435648),
        Location::new(Region::SiMing, "东苑餐厅", 118.102135, 24.4361),
        Location::new(Region::SiMing, "芙蓉13", 118.102585, 24.436152),
        Location::new(Region::SiMing, "厦大花圃", 118.1065, 24.43686),
        Location::new(Region::SiMing, "大南14", 118.09958, 24.439882),
        Location::new(Region::SiMing, "大南15", 118.09935, 24.439722),
        Location::new(Region::SiMing, "大南16", 118.09981, 24.43957),
        Location::new(Region::SiMing, "敬贤10", 118.10053, 24.439327),
        Location::new(Region::SiMing, "敬贤11", 118.1004, 24.439693),
        Location::new(Region::SiMing, "敬贤12", 118.100525, 24.439869),
        Location::new(Region::SiMing, "敬贤13", 118.10016, 24.440147),
        Location::new(Region::SiMing, "敬贤14", 118.10042, 24.440054),
        Location::new(Region::SiMing, "厦大信箱", 118.09374, 24.437431),
        Location::new(Region::SiMing, "大南校门", 118.097755, 24.438877),
        Location::new(Region::SiMing, "群贤校门", 118.09368, 24.43704),
        Location::new(Region::SiMing, "白城校门", 118.10224, 24.43301),
        Location::new(Region::SiMing, "海滨校门", 118.10593, 24.431337),
        Location::new(Region::SiMing, "华侨之家", 118.10152, 24.43706),
        Location::new(Region::SiMing, "凌云10", 118.10179, 24.439943),
        Location::new(Region::SiMing, "海滨51", 118.10732, 24.432629),
        Location::new(Region::SiMing, "海滨52", 118.10702, 24.432648),
        Location::new(Region::SiMing, "海滨53", 118.10734, 24.432856),
        Location::new(Region::SiMing, "海滨54", 118.10703, 24.432884),
        Location::new(Region::SiMing, "海滨55", 118.10718, 24.433126),
        Location::new(Region::SiMing, "海滨15", 118.10568, 24.434084),
        Location::new(Region::SiMing, "海滨50", 118.106125, 24.43401),
        Location::new(Region::SiMing, "海滨49", 118.10591, 24.433811),
        Location::new(Region::SiMing, "海滨48", 118.106224, 24.433836),
        Location::new(Region::SiMing, "海滨47", 118.105934, 24.433617),
        Location::new(Region::SiMing, "海滨46", 118.10619, 24.433607),
        Location::new(Region::SiMing, "海滨45", 118.10469, 24.433584),
        Location::new(Region::SiMing, "海滨44", 118.10496, 24.433758),
        Location::new(Region::SiMing, "海滨43", 118.105286, 24.433813),
        Location::new(Region::SiMing, "海滨42", 118.104706, 24.433378),
        Location::new(Region::SiMing, "海滨41", 118.10502, 24.433561),
        Location::new(Region::SiMing, "海滨40", 118.10535, 24.433609),
        Location::new(Region::SiMing, "海滨39", 118.1059, 24.433361),
        Location::new(Region::SiMing, "海滨38", 118.10568, 24.43335),
        Location::new(Region::SiMing, "海滨37", 118.106064, 24.433187),
        Location::new(Region::SiMing, "海滨36", 118.10582, 24.433147),
        Location::new(Region::SiMing, "海滨35", 118.1056, 24.4331),
        Location::new(Region::SiMing, "海滨34", 118.10539, 24.433052),
        Location::new(Region::SiMing, "海滨33", 118.10596, 24.432962),
        Location::new(Region::SiMing, "海滨32", 118.10576, 24.432924),
        Location::new(Region::SiMing, "海滨31", 118.10555, 24.432884),
        Location::new(Region::SiMing, "海滨30", 118.10536, 24.43286),
        Location::new(Region::SiMing, "海滨29", 118.10578, 24.432728),
        Location::new(Region::SiMing, "海滨28", 118.10553, 24.432686),
        Location::new(Region::SiMing, "海滨27", 118.105194, 24.433327),
        Location::new(Region::SiMing, "海滨26", 118.10493, 24.433115),
        Location::new(Region::SiMing, "海滨25", 118.10463, 24.433083),
        Location::new(Region::SiMing, "海滨24", 118.1044, 24.433043),
        Location::new(Region::SiMing, "海滨23", 118.10416, 24.432997),
        Location::new(Region::SiMing, "海滨22", 118.10484, 24.432903),
        Location::new(Region::SiMing, "海滨21", 118.104645, 24.432858),
        Location::new(Region::SiMing, "海滨20", 118.10443, 24.432808),
        Location::new(Region::SiMing, "海滨19", 118.10422, 24.432768),
        Location::new(Region::SiMing, "海滨18", 118.10554, 24.431828),
        Location::new(Region::SiMing, "海滨17", 118.10566, 24.432072),
        Location::new(Region::SiMing, "海滨16", 118.10576, 24.43233),
        Location::new(Region::SiMing, "海滨10", 118.10521, 24.4318),
        Location::new(Region::SiMing, "海滨01", 118.10385, 24.432304),
        Location::new(Region::SiMing, "海滨02", 118.10428, 24.432398),
        Location::new(Region::SiMing, "海滨03", 118.10457, 24.432457),
        Location::new(Region::SiMing, "海滨04", 118.104744, 24.432297),
        Location::new(Region::SiMing, "海滨05", 118.104515, 24.432251),
        Location::new(Region::SiMing, "海滨06", 118.1042, 24.432173),
        Location::new(Region::SiMing, "海滨07", 118.10445, 24.43202),
        Location::new(Region::SiMing, "海滨08", 118.10468, 24.432001),
        Location::new(Region::SiMing, "海滨09", 118.10495, 24.431887),
        Location::new(Region::SiMing, "海滨11", 118.10499, 24.432234),
        Location::new(Region::SiMing, "海滨12", 118.10516, 24.432344),
        Location::new(Region::SiMing, "海滨13", 118.104996, 24.43245),
        Location::new(Region::SiMing, "海滨14", 118.10486, 24.432634),
        Location::new(Region::SiMing, "白城07", 118.10185, 24.433233),
        Location::new(Region::SiMing, "白城08", 118.10183, 24.433542),
        Location::new(Region::SiMing, "白城09", 118.10162, 24.433369),
        Location::new(Region::SiMing, "白城10", 118.10141, 24.433216),
        Location::new(Region::SiMing, "白城11", 118.10139, 24.433462),
        Location::new(Region::SiMing, "白城12", 118.10114, 24.433367),
        Location::new(Region::SiMing, "白城13", 118.10092, 24.433208),
        Location::new(Region::SiMing, "白城14", 118.100716, 24.433401),
        Location::new(Region::SiMing, "白城15", 118.100525, 24.433258),
        Location::new(Region::SiMing, "白城16", 118.100266, 24.433367),
        Location::new(Region::SiMing, "白城17", 118.09996, 24.433268),
        Location::new(Region::SiMing, "白城18", 118.10202, 24.434015),
        Location::new(Region::SiMing, "白城19", 118.102234, 24.433916),
        Location::new(Region::SiMing, "白城20", 118.10243, 24.43383),
        Location::new(Region::SiMing, "白城25", 118.1026, 24.433773),
        Location::new(Region::SiMing, "白城26", 118.10278, 24.43367),
        Location::new(Region::SiMing, "白城21", 118.102, 24.43426),
        Location::new(Region::SiMing, "白城22", 118.102196, 24.434198),
        Location::new(Region::SiMing, "白城23", 118.102394, 24.434118),
        Location::new(Region::SiMing, "白城24", 118.1026, 24.434021),
        Location::new(Region::SiMing, "白城27", 118.102745, 24.433926),
        Location::new(Region::SiMing, "白城28", 118.10297, 24.4338),
        Location::new(Region::SiMing, "白城29", 118.10283, 24.434082),
        Location::new(Region::SiMing, "白城30", 118.10302, 24.433971),
        Location::new(Region::SiMing, "白城31", 118.1032, 24.433867),
        Location::new(Region::SiMing, "凌峰01", 118.0992, 24.441113),
        Location::new(Region::SiMing, "凌峰02", 118.099205, 24.441425),
        Location::new(Region::SiMing, "凌峰03", 118.0994, 24.441324),
        Location::new(Region::SiMing, "凌峰04", 118.09976, 24.441284),
        Location::new(Region::SiMing, "凌峰05", 118.10003, 24.441185),
        Location::new(Region::SiMing, "凌峰06", 118.100235, 24.441042),
        Location::new(Region::SiMing, "凌峰07", 118.10018, 24.440802),
        Location::new(Region::SiMing, "凌峰08", 118.100426, 24.440704),
        Location::new(Region::SiMing, "凌峰09", 118.10017, 24.44062),
        Location::new(Region::SiMing, "凌峰10", 118.10038, 24.44053),
        Location::new(Region::SiMing, "东苑球场", 118.1013, 24.436396),
        Location::new(Region::ZhangZhou, "教师公寓", 118.04697, 24.35685),
        Location::new(Region::ZhangZhou, "南光园区", 118.0473, 24.360659),
        Location::new(Region::ZhangZhou, "南安园区", 118.047966, 24.359957),
        Location::new(Region::ZhangZhou, "人文大楼", 118.04619, 24.369621),
        Location::new(Region::ZhangZhou, "经管大楼", 118.04574, 24.368603),
        Location::new(Region::ZhangZhou, "理工大楼", 118.04488, 24.367527),
        Location::new(Region::ZhangZhou, "生化大楼", 118.043465, 24.367193),
        Location::new(Region::ZhangZhou, "中区食堂", 118.045425, 24.370543),
        Location::new(Region::ZhangZhou, "中区超市", 118.04509, 24.370869),
        Location::new(Region::ZhangZhou, "丰庭园区", 118.04418, 24.37146),
        Location::new(Region::ZhangZhou, "若谷园区", 118.04336, 24.375662),
        Location::new(Region::ZhangZhou, "芙蓉园区", 118.04534, 24.375929),
        Location::new(Region::ZhangZhou, "凌云园区", 118.045876, 24.377346),
        Location::new(Region::ZhangZhou, "笃行园区", 118.046295, 24.376728),
        Location::new(Region::ZhangZhou, "映雪园区", 118.04622, 24.37612),
        Location::new(Region::ZhangZhou, "博学园区", 118.04715, 24.376806),
        Location::new(Region::ZhangZhou, "囊萤园区", 118.04715, 24.376049),
        Location::new(Region::ZhangZhou, "北区超市", 118.04725, 24.375383),
        Location::new(Region::ZhangZhou, "勤业园区", 118.04785, 24.37608),
        Location::new(Region::ZhangZhou, "校区宾馆", 118.04791, 24.375082),
        Location::new(Region::ZhangZhou, "风雨球馆", 118.04833, 24.373299),
        Location::new(Region::ZhangZhou, "北区食堂", 118.04641, 24.375286),
        Location::new(Region::XiangAn, "芙蓉9", 118.31447, 24.611835),
        Location::new(Region::XiangAn, "芙蓉8", 118.315094, 24.612358),
        Location::new(Region::XiangAn, "芙蓉7", 118.315094, 24.61197),
        Location::new(Region::XiangAn, "芙蓉6", 118.31577, 24.612337),
        Location::new(Region::XiangAn, "芙蓉5", 118.31578, 24.612007),
        Location::new(Region::XiangAn, "芙蓉4", 118.315094, 24.611603),
        Location::new(Region::XiangAn, "芙蓉3", 118.31512, 24.611265),
        Location::new(Region::XiangAn, "芙蓉2", 118.31603, 24.611168),
        Location::new(Region::XiangAn, "芙蓉1", 118.31579, 24.610935),
        Location::new(Region::XiangAn, "南安9", 118.31712, 24.61203),
        Location::new(Region::XiangAn, "南安8", 118.317184, 24.61166),
        Location::new(Region::XiangAn, "南安7", 118.31803, 24.612326),
        Location::new(Region::XiangAn, "南安6", 118.31804, 24.612015),
        Location::new(Region::XiangAn, "南安5", 118.318085, 24.611637),
        Location::new(Region::XiangAn, "南安4", 118.31864, 24.61232),
        Location::new(Region::XiangAn, "南安3", 118.31869, 24.611979),
        Location::new(Region::XiangAn, "南安2", 118.318634, 24.61169),
        Location::new(Region::XiangAn, "南安1", 118.319435, 24.611853),
        Location::new(Region::XiangAn, "南光8", 118.31816, 24.610998),
        Location::new(Region::XiangAn, "南光7", 118.31815, 24.61071),
        Location::new(Region::XiangAn, "南光6", 118.31871, 24.611343),
        Location::new(Region::XiangAn, "南光5", 118.31881, 24.611),
        Location::new(Region::XiangAn, "南光4", 118.31878, 24.610708),
        Location::new(Region::XiangAn, "南光3", 118.31936, 24.611374),
        Location::new(Region::XiangAn, "南光2", 118.319405, 24.61103),
        Location::new(Region::XiangAn, "南光1", 118.31943, 24.6107),
        Location::new(Region::XiangAn, "综合楼", 118.31697, 24.610395),
        Location::new(Region::XiangAn, "博学1", 118.307014, 24.611515),
        Location::new(Region::XiangAn, "映雪1", 118.30851, 24.612429),
        Location::new(Region::XiangAn, "映雪2", 118.308464, 24.612858),
        Location::new(Region::XiangAn, "映雪3", 118.30768, 24.611715),
        Location::new(Region::XiangAn, "映雪4", 118.307655, 24.612171),
        Location::new(Region::XiangAn, "映雪5", 118.3077, 24.612547),
        Location::new(Region::XiangAn, "凌云5", 118.30503, 24.61216),
        Location::new(Region::XiangAn, "凌云6", 118.30509, 24.612549),
        Location::new(Region::XiangAn, "凌云7", 118.30512, 24.612854),
        Location::new(Region::XiangAn, "国光1", 118.30537, 24.610443),
        Location::new(Region::XiangAn, "国光2", 118.305336, 24.610786),
        Location::new(Region::XiangAn, "国光3", 118.30466, 24.610468),
        Location::new(Region::XiangAn, "国光4", 118.304634, 24.610798),
        Location::new(Region::XiangAn, "国光5", 118.30523, 24.611115),
        Location::new(Region::XiangAn, "国光6", 118.30461, 24.61113),
        Location::new(Region::XiangAn, "国光7", 118.30464, 24.611446),
        Location::new(Region::XiangAn, "国光8", 118.303635, 24.610392),
        Location::new(Region::XiangAn, "国光9", 118.303604, 24.610764),
        Location::new(Region::XiangAn, "笃行1", 118.30466, 24.608835),
        Location::new(Region::XiangAn, "笃行2", 118.30476, 24.609142),
        Location::new(Region::XiangAn, "笃行3", 118.30468, 24.609446),
        Location::new(Region::XiangAn, "笃行4", 118.30478, 24.609798),
        Location::new(Region::XiangAn, "笃行5", 118.30491, 24.61014),
        Location::new(Region::XiangAn, "笃行6", 118.30369, 24.608818),
        Location::new(Region::XiangAn, "笃行7", 118.30357, 24.609133),
        Location::new(Region::XiangAn, "笃行8", 118.30367, 24.609465),
        Location::new(Region::XiangAn, "笃行9", 118.30371, 24.609798),
        Location::new(Region::XiangAn, "丰庭1", 118.30378, 24.607355),
        Location::new(Region::XiangAn, "丰庭2", 118.303825, 24.607721),
        Location::new(Region::XiangAn, "丰庭3", 118.303856, 24.608086),
        Location::new(Region::XiangAn, "丰庭4", 118.303825, 24.608456),
        Location::new(Region::XiangAn, "爱礼楼", 118.30539, 24.60603),
        Location::new(Region::XiangAn, "成智楼", 118.30514, 24.605291),
        Location::new(Region::XiangAn, "成义楼", 118.3051, 24.604614),
        Location::new(Region::XiangAn, "成伟楼", 118.30535, 24.603968),
        Location::new(Region::XiangAn, "博学4", 118.30709, 24.612555),
        Location::new(Region::XiangAn, "博学6", 118.30617, 24.611261),
        Location::new(Region::XiangAn, "博学7", 118.30623, 24.611584),
        Location::new(Region::XiangAn, "博学8", 118.306145, 24.611908),
        Location::new(Region::XiangAn, "博学9", 118.306145, 24.612253),
        Location::new(Region::XiangAn, "凌云1", 118.30566, 24.61224),
        Location::new(Region::XiangAn, "凌云2", 118.305664, 24.612589),
        Location::new(Region::XiangAn, "凌云3", 118.305664, 24.612844),
        Location::new(Region::XiangAn, "凌云4", 118.30509, 24.611837),
        Location::new(Region::XiangAn, "椭圆楼", 118.306595, 24.604998),
        Location::new(Region::XiangAn, "庄瑾楼", 118.30817, 24.607819),
        Location::new(Region::XiangAn, "八闽园", 118.311584, 24.616386),
        Location::new(Region::XiangAn, "博学3", 118.30704, 24.612242),
        Location::new(Region::XiangAn, "博学2", 118.30703, 24.61188),
        Location::new(Region::XiangAn, "博学5", 118.30705, 24.61285),
        Location::new(Region::XiangAn, "映雪6", 118.30767, 24.612968),
        Location::new(Region::XiangAn, "大车库", 118.30988, 24.61578),
        Location::new(Region::XiangAn, "超珍楼", 118.30953, 24.607073),
        Location::new(Region::XiangAn, "至善1", 118.301994, 24.60656),
        Location::new(Region::XiangAn, "至善2", 118.30197, 24.60698),
        Location::new(Region::XiangAn, "至善3", 118.30207, 24.607529),
        Location::new(Region::XiangAn, "至善4", 118.30204, 24.608011),
        Location::new(Region::SiMing, "群贤一", 118.09536, 24.436653),
        Location::new(Region::SiMing, "化学楼", 118.09465, 24.438301),
        Location::new(Region::SiMing, "经济楼", 118.094284, 24.439163),
        Location::new(Region::SiMing, "亦玄馆", 118.09539, 24.438925),
        Location::new(Region::SiMing, "博学楼", 118.09844, 24.435009),
        Location::new(Region::SiMing, "南安楼", 118.09694, 24.434309),
        Location::new(Region::SiMing, "南光楼", 118.098724, 24.434002),
        Location::new(Region::SiMing, "图书馆", 118.0967, 24.438736),
        Location::new(Region::SiMing, "成智楼", 118.09967, 24.43348),
        Location::new(Region::SiMing, "成智二", 118.09975, 24.433798),
        Location::new(Region::SiMing, "新闻楼", 118.101006, 24.43396),
        Location::new(Region::SiMing, "南光七", 118.10028, 24.434973),
        Location::new(Region::SiMing, "逸夫楼", 118.099, 24.437637),
        Location::new(Region::SiMing, "自钦楼", 118.1002, 24.435616),
        Location::new(Region::SiMing, "芙蓉2", 118.10034, 24.436646),
        Location::new(Region::SiMing, "建文楼", 118.09835, 24.438974),
        Location::new(Region::SiMing, "克立楼", 118.09893, 24.43867),
        Location::new(Region::SiMing, "囊萤楼", 118.0941, 24.437248),
        Location::new(Region::SiMing, "明培馆", 118.093796, 24.436474),
        Location::new(Region::SiMing, "芙蓉1", 118.09938, 24.43514),
        Location::new(Region::SiMing, "南光五", 118.10051, 24.434284),
        Location::new(Region::SiMing, "南光四", 118.10099, 24.43439),
        Location::new(Region::SiMing, "南光八", 118.10044, 24.435272),
        Location::new(Region::SiMing, "芙蓉4", 118.10086, 24.435719),
        Location::new(Region::SiMing, "南光六", 118.10065, 24.434961),
        Location::new(Region::SiMing, "映雪一", 118.09671, 24.436008),
        Location::new(Region::SiMing, "成义楼", 118.09602, 24.433872),
        Location::new(Region::SiMing, "同安二", 118.09494, 24.43731),
        Location::new(Region::SiMing, "集美一", 118.09613, 24.43629),
        Location::new(Region::SiMing, "芙蓉3", 118.09973, 24.43788),
        Location::new(Region::SiMing, "同安一", 118.094765, 24.436928),
        Location::new(Region::SiMing, "南光二", 118.100685, 24.433697),
        Location::new(Region::SiMing, "芙蓉6", 118.10168, 24.434969),
        Location::new(Region::SiMing, "芙蓉7", 118.10178, 24.434685),
        Location::new(Region::SiMing, "法学院", 118.10758, 24.431429),
        Location::new(Region::SiMing, "上弦场", 118.097786, 24.433348),
        Location::new(Region::SiMing, "凌峰楼", 118.09813, 24.440704),
        Location::new(Region::SiMing, "科学楼", 118.09833, 24.441107),
        Location::new(Region::SiMing, "芙蓉5", 118.101555, 24.435307),
        Location::new(Region::SiMing, "芙蓉8", 118.10205, 24.43488),
        Location::new(Region::SiMing, "芙蓉9", 118.10293, 24.434978),
        Location::new(Region::SiMing, "综合楼", 118.10195, 24.436491),
        Location::new(Region::SiMing, "国光2", 118.09889, 24.440208),
        Location::new(Region::SiMing, "国光3", 118.0991, 24.440561),
        Location::new(Region::SiMing, "颂恩楼", 118.09715, 24.437305),
        Location::new(Region::SiMing, "石井1", 118.102234, 24.43452),
        Location::new(Region::SiMing, "石井2", 118.10275, 24.434683),
        Location::new(Region::SiMing, "石井3", 118.10326, 24.434748),
        Location::new(Region::SiMing, "石井6", 118.10324, 24.434261),
        Location::new(Region::SiMing, "石井7", 118.10355, 24.434988),
        Location::new(Region::SiMing, "国光1", 118.09867, 24.439741),
        Location::new(Region::SiMing, "大南2", 118.09818, 24.439344),
        Location::new(Region::SiMing, "大南3", 118.09829, 24.439491),
        Location::new(Region::SiMing, "大南4", 118.098434, 24.439293),
        Location::new(Region::SiMing, "大南5", 118.09859, 24.439468),
        Location::new(Region::SiMing, "大南7", 118.09877, 24.439379),
        Location::new(Region::SiMing, "丰庭3", 118.09932, 24.43846),
        Location::new(Region::SiMing, "丰庭2", 118.09941, 24.438711),
        Location::new(Region::SiMing, "丰庭4", 118.098816, 24.439049),
        Location::new(Region::SiMing, "丰庭6", 118.09961, 24.439028),
        Location::new(Region::SiMing, "丰庭1", 118.09916, 24.43923),
        Location::new(Region::SiMing, "丰庭5", 118.09895, 24.439447),
        Location::new(Region::SiMing, "笃行1", 118.09912, 24.43955),
        Location::new(Region::SiMing, "笃行2", 118.09936, 24.43949),
        Location::new(Region::SiMing, "笃行3", 118.09967, 24.439377),
        Location::new(Region::SiMing, "敬贤1", 118.0997, 24.438301),
        Location::new(Region::SiMing, "敬贤2", 118.09978, 24.43857),
        Location::new(Region::SiMing, "敬贤3", 118.09979, 24.438839),
        Location::new(Region::SiMing, "敬贤4", 118.1, 24.439344),
        Location::new(Region::SiMing, "敬贤5", 118.10029, 24.439398),
        Location::new(Region::SiMing, "敬贤7", 118.10031, 24.438673),
        Location::new(Region::SiMing, "敬贤8", 118.10039, 24.438879),
        Location::new(Region::SiMing, "敬贤9", 118.10033, 24.4391),
        Location::new(Region::SiMing, "成枫楼", 118.09753, 24.437672),
        Location::new(Region::SiMing, "南校门", 118.0944, 24.43448),
        Location::new(Region::SiMing, "南侧门", 118.09527, 24.433874),
        Location::new(Region::SiMing, "勤业5", 118.10098, 24.438211),
        Location::new(Region::SiMing, "勤业4", 118.10109, 24.438461),
        Location::new(Region::SiMing, "勤业6", 118.1015, 24.438515),
        Location::new(Region::SiMing, "勤业7", 118.10133, 24.438868),
        Location::new(Region::SiMing, "凌云1", 118.101906, 24.437384),
        Location::new(Region::SiMing, "凌云2", 118.10189, 24.437637),
        Location::new(Region::SiMing, "凌云3", 118.102745, 24.437716),
        Location::new(Region::SiMing, "凌云6", 118.10203, 24.43793),
        Location::new(Region::SiMing, "凌云5", 118.100914, 24.439272),
        Location::new(Region::SiMing, "凌云4", 118.10153, 24.439444),
        Location::new(Region::SiMing, "凌云7", 118.10203, 24.439373),
        Location::new(Region::SiMing, "凌云8", 118.10081, 24.439585),
        Location::new(Region::SiMing, "凌云9", 118.10117, 24.439688),
        Location::new(Region::ZhangZhou, "图书馆", 118.04778, 24.366926),
        Location::new(Region::ZhangZhou, "幼儿园", 118.04793, 24.358097),
        Location::new(Region::ZhangZhou, "游泳馆", 118.04832, 24.373909),
        // 用户 2026-10-22 实测（GCJ-02，高德取点）。教务写作「学生公寓教学楼104」，对不上上面的
        // 「曾厝垵学生公寓教学楼」；放在最后，不挪动已有地点的下标，也不抢那条更长的名字。
        Location::new(Region::SiMing, "学生公寓教学楼", 118.116_19, 24.438_784),
    ])
});

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Region {
    XiangAn,
    SiMing,
    ZhangZhou,
}

impl Region {
    pub fn name(&self) -> &'static str {
        match self {
            Region::XiangAn => "翔安校区",
            Region::SiMing => "思明校区",
            Region::ZhangZhou => "漳州校区",
        }
    }

    /// 教务学籍里的「学校校区代码」（`XXXQDM`）：1 思明，6 翔安，9 漳州。
    pub fn from_jw_code(code: &str) -> Option<Self> {
        match code.trim() {
            "1" => Some(Region::SiMing),
            "6" => Some(Region::XiangAn),
            "9" => Some(Region::ZhangZhou),
            _ => None,
        }
    }
}

impl Debug for Region {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Region::XiangAn => write!(f, "\"翔安校区\""),
            Region::SiMing => write!(f, "\"思明校区\""),
            Region::ZhangZhou => write!(f, "\"漳州校区\""),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Location {
    pub region: Region,
    pub name: &'static str,
    pub longitude: f32,
    pub latitude: f32,
}

impl PartialEq for Location {
    fn eq(&self, other: &Self) -> bool {
        self.region == other.region && self.name == other.name
    }
}

impl Eq for Location {}

impl Location {
    pub fn new(region: Region, name: &'static str, longitude: f32, latitude: f32) -> Self {
        Self {
            region,
            name,
            longitude,
            latitude,
        }
    }
}

pub struct LocationService {
    pub locations: Vec<Arc<Location>>,
}

impl LocationService {
    pub fn new<const N: usize>(location: [Location; N]) -> Self {
        Self {
            locations: location.into_iter().map(Arc::new).collect(),
        }
    }

    pub fn query(&self, fullname: &str) -> Option<Location> {
        for loc in &self.locations {
            if fullname.contains(loc.name) {
                return Some(loc.as_ref().clone());
            }
        }
        None
    }

    /// 同 [`Self::query`]，但知道校区时先在本校区里找（芙蓉、凌云、成智楼这类楼名几个校区都有），
    /// 本校区对不上再退回全表。学生只在本校区上课，实测的点排在列表最前，本校区里仍先命中它们。
    pub fn query_in(&self, fullname: &str, campus: Option<&Region>) -> Option<Location> {
        if let Some(campus) = campus
            && let Some(loc) = self
                .locations
                .iter()
                .find(|loc| &loc.region == campus && fullname.contains(loc.name))
        {
            return Some(loc.as_ref().clone());
        }
        self.query(fullname)
    }

    /// 按关键词挑一个地点（/radarsign）。给了校区就只在该校区里找，依次：
    /// 1. 名字和关键词完全相同；
    /// 2. 关键词里包含库里的名字（「西部片区2号楼107」），取法和课表解析 [`Self::query_in`] 一致；
    /// 3. 库里的名字包含关键词（「爱秋」→ 爱秋体育馆），只有一个才算数。
    ///
    /// 挑不出来时返回 `Err`：空表示没找到，多个表示关键词太模糊。
    pub fn pick(
        &self,
        keyword: &str,
        campus: Option<&Region>,
    ) -> Result<Arc<Location>, Vec<Arc<Location>>> {
        let scope = || {
            self.locations
                .iter()
                .filter(move |loc| campus.is_none_or(|c| &loc.region == c))
        };
        if let Some(loc) = scope().find(|loc| loc.name == keyword) {
            return Ok(loc.clone());
        }
        if let Some(loc) = scope().find(|loc| keyword.contains(loc.name)) {
            return Ok(loc.clone());
        }
        let mut found: Vec<_> = scope()
            .filter(|loc| loc.name.contains(keyword))
            .cloned()
            .collect();
        if found.len() == 1 {
            return Ok(found.remove(0));
        }
        Err(found)
    }

    pub fn get(&self, id: usize) -> Option<Arc<Location>> {
        self.locations.get(id).cloned()
    }

    /// 找到距离小于等于 distance_meter 米的位置
    pub fn find(
        &self,
        latitude: f32,
        longitude: f32,
        distance_meter: f64,
    ) -> Option<Arc<Location>> {
        let local = geoutils::Location::new(latitude as f64, longitude as f64);
        let mut ret = None;
        let mut min_dis = f64::MAX;
        for loc in &self.locations {
            let check_loc = geoutils::Location::new(loc.latitude as f64, loc.longitude as f64);
            if let Ok(dis) = local.distance_to(&check_loc)
                && dis.meters() < min_dis
            {
                min_dis = dis.meters();
                ret = Some(loc.clone());
            }
        }
        if min_dis > distance_meter { None } else { ret }
    }
}

impl IntoIterator for LocationService {
    type Item = Arc<Location>;
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.locations.into_iter()
    }
}

impl<'a> IntoIterator for &'a LocationService {
    type Item = &'a Arc<Location>;
    type IntoIter = std::slice::Iter<'a, Arc<Location>>;

    fn into_iter(self) -> Self::IntoIter {
        self.locations.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_prefers_longer_names() {
        assert_eq!(LOCATIONS.query("翔安校区芙蓉10").unwrap().name, "芙蓉10");
        assert_eq!(LOCATIONS.query("翔安校区芙蓉1").unwrap().name, "芙蓉1");
        // 实测的点排在最前。
        assert_eq!(LOCATIONS.query("学武楼C201").unwrap().name, "学武");
        assert_eq!(LOCATIONS.get(0).unwrap().name, "学武");
        let sm = Some(&Region::SiMing);
        assert_eq!(
            LOCATIONS.query_in("学生公寓教学楼104", sm).unwrap().name,
            "学生公寓教学楼"
        );
        assert_eq!(
            LOCATIONS
                .query_in("曾厝垵学生公寓教学楼104", sm)
                .unwrap()
                .name,
            "曾厝垵学生公寓教学楼"
        );
    }

    #[test]
    fn pick_by_keyword() {
        let xa = Some(&Region::XiangAn);
        assert_eq!(LOCATIONS.pick("爱秋", xa).unwrap().name, "爱秋体育馆");
        assert_eq!(LOCATIONS.pick("爱秋体育馆", xa).unwrap().name, "爱秋体育馆");
        // 课表里的完整教室名，和课表解析取到的是同一栋
        for room in [
            "西部片区2号楼107",
            "学武楼（1号楼）C105",
            "坤銮楼（2号楼）A305",
        ] {
            assert_eq!(
                LOCATIONS.pick(room, xa).unwrap().name,
                LOCATIONS.query_in(room, xa).unwrap().name
            );
        }
        assert!(
            LOCATIONS
                .pick("爱秋", Some(&Region::SiMing))
                .unwrap_err()
                .is_empty()
        );
    }

    #[test]
    fn pick_samples_from_env() {
        let Ok(path) = std::env::var("XMU_LOC_SAMPLES") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap();
        for line in text.lines().skip(1) {
            let Some((_, room)) = line.split_once(' ') else {
                continue;
            };
            let show = |r: Option<&Region>| match LOCATIONS.pick(room, r) {
                Ok(l) => format!("{:?}{}", l.region, l.name),
                Err(v) if v.is_empty() => "无".to_string(),
                Err(v) => format!("多个{}", v.len()),
            };
            println!(
                "SAMPLE {line} => 翔安:{} 思明:{}",
                show(Some(&Region::XiangAn)),
                show(Some(&Region::SiMing))
            );
        }
    }

    #[test]
    fn query_in_prefers_own_campus() {
        let si_ming = LOCATIONS
            .query_in("成智楼101", Some(&Region::SiMing))
            .unwrap();
        assert_eq!(si_ming.region, Region::SiMing);
        let xiang_an = LOCATIONS
            .query_in("成智楼101", Some(&Region::XiangAn))
            .unwrap();
        assert_eq!(xiang_an.region, Region::XiangAn);
        // 本校区实测的点仍然先命中。
        assert_eq!(
            LOCATIONS
                .query_in("学武楼C201", Some(&Region::XiangAn))
                .unwrap()
                .name,
            "学武"
        );
        // 本校区对不上就退回全表。
        assert_eq!(
            LOCATIONS
                .query_in("学武楼C201", Some(&Region::SiMing))
                .unwrap()
                .name,
            "学武"
        );
    }

    #[test]
    fn jw_campus_codes() {
        assert_eq!(Region::from_jw_code("1"), Some(Region::SiMing));
        assert_eq!(Region::from_jw_code("6"), Some(Region::XiangAn));
        assert_eq!(Region::from_jw_code("9"), Some(Region::ZhangZhou));
        assert_eq!(Region::from_jw_code(""), None);
    }
}
