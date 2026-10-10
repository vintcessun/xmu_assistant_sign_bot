use super::JwAPI;
use crate::{
    abi::utils::SmartJsonExt,
    api::{network::SessionClient, xmu_service::location::Region},
};
use anyhow::Result;
use helper::{castgc_client_helper, jw_api};
use serde::{Deserialize, Serialize};

/// 学籍信息里的校区。lnt 拿不到校区，只有教务这里有。
///
/// 这一行还带着家庭住址、手机号、证件号等隐私字段，**只解析校区代码**，别的一律不要加进来。
#[jw_api(
    url = "https://jw.xmu.edu.cn/jwapp/sys/xsjbxxgl/modules/xsjbxx/cxxsjbxxlb.do",
    app = "https://jw.xmu.edu.cn/appShow?appId=5314637135076659"
)]
pub struct StudentCampus {
    pub xxxqdm: Option<String>, // 学校校区代码：1 思明，6 翔安，9 漳州
}

impl StudentCampus {
    /// 空请求体就返回本人那一行。
    #[castgc_client_helper]
    pub async fn get_from_client(client: &SessionClient) -> Result<Option<Region>> {
        let resp = Self::call_client(client, &StudentCampusRequest {}).await?;
        resp.ensure_ok()?;
        Ok(resp
            .datas
            .cxxsjbxxlb
            .rows
            .first()
            .and_then(|row| row.xxxqdm.as_deref())
            .and_then(Region::from_jw_code))
    }
}

#[derive(Serialize, Debug)]
pub struct StudentCampusRequest {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::xmu_service::testenv;

    #[test]
    fn parse_campus_code() -> Result<()> {
        // 2026-10-10 抓到的返回结构，隐私字段换成了假值。
        let body = r#"{"code":"0","datas":{"cxxsjbxxlb":{"totalSize":1,"pageNumber":1,"pageSize":10,"rows":[{"XH":"000","XM":"测试","JTDZ":"假地址","XXXQDM":"6","XXXQDM_DISPLAY":"翔安"}],"extParams":{}}}}"#;
        let resp: StudentCampus = serde_json::from_str(body)?;
        resp.ensure_ok()?;
        let code = resp.datas.cxxsjbxxlb.rows[0].xxxqdm.as_deref();
        assert_eq!(code.and_then(Region::from_jw_code), Some(Region::XiangAn));
        Ok(())
    }

    #[tokio::test]
    async fn test() -> Result<()> {
        let Some(castgc) = testenv::castgc() else {
            return testenv::skipped(module_path!());
        };
        println!("校区: {:?}", StudentCampus::get(castgc).await?);
        Ok(())
    }
}
