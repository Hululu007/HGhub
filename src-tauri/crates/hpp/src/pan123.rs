//! 123 网盘客户端（WebHome 网盘，宿主侧实现，不走猫源）。
//!
//! 依据 `docs/research/webhome-pan-drives-research.md` §三 2.1–2.3
//!（牛二 bundle 的 123 客户端类 `Ky`）。比 115 简单得多：标准 JSON、
//!无加解密、无转存。最大的坑是两点：
//! - **登录是账号密码换 JWT，无扫码、无刷新接口**：token 过期只能用存的
//!   账号密码重登；过期判断只看 JWT 的 `exp`（留 60 秒余量）。
//! - **分享与下载分 web/app 两套请求头**（用错就失败）：列表/播放用
//!   webHeader（Chrome UA + Bearer），取直链用 appHeader（`123pan/2.5.3`
//!   Android + 华为机型 + `x-channel: 1007` 等）；直链返回后还要把
//!   第一个 query 参数 base64 解码一次才是真地址（`sPt()`）。
//!
//! 设备指纹：bundle 每次新建 `Ky` 实例时随机生成一次（进程内固定）。
//! HGhub 照此做：`Pan123Client::new()` 时随机生成一套（osVersion /
//! deviceModel / loginUuid），进程内固定；固定指纹是否可用未确认。

use crate::webhome_pan::PanProviderTokens;
use crate::{PluginError, Result};
use serde_json::{json, Value};
use std::time::Duration;

/// 123 网页端 UA（webHeader 用，普通 Chrome UA，无特殊后缀）。
pub const PAN123_WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/111.0.0.0 Safari/537.36";
/// 123 App UA（appHeader 用）。
const PAN123_APP_UA_PREFIX: &str = "123pan/2.5.3";
/// 登录接口的 Referer。
const LOGIN_REFERER: &str = "https://login.123pan.com/centerlogin?redirect_url=https%3A%2F%2Fwww.123684.com&source_page=website";
/// 分享列表 / 取直链的域名。
const API_HOST: &str = "https://www.123684.com";

const API_TIMEOUT: Duration = Duration::from_secs(15);
/// JWT 过期余量（60 秒）：`exp > 当前秒 + 60` 才算有效。
const JWT_EXP_MARGIN: u64 = 60;
/// 解析整体超时（35 秒）。
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(35);
/// 分享列目录每页条数。
const LIST_PAGE_SIZE: u32 = 100;
/// 分享列目录最多翻页数。
const LIST_MAX_PAGE: u32 = 100;
/// 分享列目录最大递归深度。
const LIST_MAX_DEPTH: u32 = 3;

/// 可播放的扩展名（研究文档 §三 2.2 的 `xPt` 表）。
const PLAYABLE_EXTS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "ts", "m2ts", "webm", "mpg", "mpeg", "rmvb",
    "iso",
];

fn invalid(msg: impl Into<String>) -> PluginError {
    PluginError::invalid(msg.into())
}

fn truncate_error(text: &str) -> String {
    const LIMIT: usize = 1000;
    let mut out: String = text.chars().take(LIMIT).collect();
    if text.chars().count() > LIMIT {
        out.push('…');
    }
    out
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 分享解析结果（123 只给原画直链，不转码）。
pub struct ResolvedPlay {
    /// 转码地址（123 没有转码，恒为 None）。
    pub play_url: Option<String>,
    /// 原文件下载地址（原画直链，经 `sPt()` 解码后）。
    pub download_url: Option<String>,
    /// 随播放地址带的请求头（webHeader：UA + Bearer）。
    pub headers: Value,
}

pub struct Pan123Client {
    client: wreq::Client,
    /// 随机设备指纹（进程内固定）：osVersion / deviceModel / loginUuid。
    os_version: String,
    device_model: String,
    login_uuid: String,
}

impl Pan123Client {
    pub fn new() -> Result<Self> {
        let client = wreq::Client::builder()
            .no_proxy()
            .build()
            .map_err(|e| invalid(format!("123 客户端创建失败：{e}")))?;
        // 设备指纹：bundle 每次新建实例随机生成一次。
        let os_versions = ["Android_10", "Android_11", "Android_12", "Android_13", "Android_14", "Android_15"];
        let models = [
            "Mate-40", "Mate-40-Pro", "Mate-40-Pro+", "Nova-7", "Nova-8", "Nova-9", "Nova-10",
            "Enjoy-20", "Mate-50", "P50", "P60", "Mate-X3",
        ];
        let pick = |arr: &[&str]| {
            let idx = (rand::random::<u32>() as usize) % arr.len();
            arr[idx].to_string()
        };
        let login_uuid = uuid::Uuid::new_v4().to_string().replace('-', "");
        Ok(Self {
            client,
            os_version: pick(&os_versions),
            device_model: pick(&models),
            login_uuid,
        })
    }

    /// webHeader：Chrome UA + Bearer token（分享列表、个人文件列表、播放请求头）。
    fn web_headers(&self, req: wreq::RequestBuilder, token: &str) -> wreq::RequestBuilder {
        req.header("User-Agent", PAN123_WEB_UA)
            .header("Authorization", format!("Bearer {token}"))
    }

    /// appHeader：123pan App UA + Bearer + 设备指纹（分享/个人文件取直链）。
    fn app_headers(&self, req: wreq::RequestBuilder, token: &str) -> wreq::RequestBuilder {
        req.header(
            "User-Agent",
            format!("{}({};HUAWEI)", PAN123_APP_UA_PREFIX, self.os_version),
        )
        .header("Authorization", format!("Bearer {token}"))
        .header("app-version", "76")
        .header("x-channel", "1007")
        .header("x-app-version", "2.5.3")
        .header("platform", "android")
        .header("devicetype", &self.device_model)
        .header("devicename", "HUAWEI")
        .header("devicemodel", &self.device_model)
        .header("osversion", &self.os_version)
        .header("loginuuid", &self.login_uuid)
    }

    async fn get_json(&self, url: &str, token: &str) -> Result<Value> {
        let rsp = self
            .web_headers(self.client.get(url), token)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("123 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let text = rsp.text().await.unwrap_or_default();
        serde_json::from_str(&text)
            .map_err(|_| invalid(format!("123 返回无效 JSON：{}", truncate_error(&text))))
    }

    async fn post_json(
        &self,
        url: &str,
        body: Value,
        token: Option<&str>,
        app: bool,
    ) -> Result<Value> {
        let mut req = self.client.post(url);
        req = match (token, app) {
            (Some(t), true) => self.app_headers(req, t),
            (Some(t), false) => self.web_headers(req, t),
            (None, _) => req
                .header("User-Agent", PAN123_WEB_UA)
                .header("Content-Type", "application/json"),
        };
        let rsp = req
            .header("Content-Type", "application/json")
            .json(&body)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("123 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let text = rsp.text().await.unwrap_or_default();
        serde_json::from_str(&text)
            .map_err(|_| invalid(format!("123 返回无效 JSON：{}", truncate_error(&text))))
    }

    // ---------- 账号密码登录 ----------

    /// 账号密码换 JWT：`POST login.123pan.com/api/user/sign_in`。
    /// 成功返回 token；失败文案取 `data.message` / `data.msg`。
    pub async fn sign_in(&self, account: &str, password: &str) -> Result<String> {
        let url = "https://login.123pan.com/api/user/sign_in";
        let body = json!({
            "passport": account,
            "password": password,
            "remember": true,
        });
        let req = self
            .client
            .post(url)
            .header("App-Version", "43")
            .header("Content-Type", "application/json")
            .header("Referer", LOGIN_REFERER)
            .header("User-Agent", PAN123_WEB_UA);
        let rsp = req
            .json(&body)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("123 登录请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let text = rsp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| invalid(format!("123 登录返回无效 JSON：{}", truncate_error(&text))))?;
        let token = v
            .pointer("/data/token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                let msg = v
                    .pointer("/data/message")
                    .or_else(|| v.pointer("/data/msg"))
                    .and_then(Value::as_str)
                    .unwrap_or("123 登录失败");
                invalid(msg.to_string())
            })?;
        Ok(token.to_string())
    }

    /// JWT 的 `exp`（秒）：把 token 按 `.` 切三段，取第二段 base64url 解码成
    /// JSON，读 `exp`。解不出时返回 None（视为过期）。
    pub fn jwt_exp(token: &str) -> Option<u64> {
        let payload = token.split('.').nth(1)?;
        let decoded = base64_url_decode(payload)?;
        let v: Value = serde_json::from_slice(&decoded).ok()?;
        v.get("exp").and_then(Value::as_u64)
    }

    /// 取一个可用的 token（三级逻辑，照 bundle `loginToken()`）：
    /// ① 存的 token 且 `exp > 当前秒 + 60` 就用；② 否则用存的账号密码重登；
    /// ③ 都没有返回 None。返回 `(token, 是否新登)`，调用方在新登时把
    /// token 存回去。
    pub async fn ensure_token(
        &self,
        entry: &PanProviderTokens,
    ) -> Result<Option<(String, bool)>> {
        if let Some(token) = entry.cookie.as_ref().filter(|c| !c.trim().is_empty()) {
            if let Some(exp) = Self::jwt_exp(token) {
                if exp > now_secs() + JWT_EXP_MARGIN {
                    return Ok(Some((token.clone(), false)));
                }
            }
        }
        let (Some(account), Some(password)) = (
            entry.account.as_ref().filter(|s| !s.trim().is_empty()),
            entry.password.as_ref().filter(|s| !s.trim().is_empty()),
        ) else {
            return Ok(None);
        };
        let token = self.sign_in(account, password).await?;
        Ok(Some((token, true)))
    }

    /// 登录态校验 `validateToken()`：个人文件列表只取 `limit=1`，
    /// HTTP 2xx 且本体 `code===0` 即有效。
    pub async fn validate_token(&self, token: &str) -> bool {
        let url = format!(
            "{API_HOST}/b/api/file/list/new?driveId=0&limit=1&next=0&orderBy=file_name&orderDirection=asc&parentFileId=0&trashed=false&SearchData=&Page=1&OnlyLookAbnormalFile=0&event=homeListFile&operateType=1&inDirectSpace=false"
        );
        match self.get_json(&url, token).await {
            Ok(v) => v.get("code").and_then(Value::as_i64) == Some(0),
            Err(_) => false,
        }
    }

    /// 校验 Cookie（供状态页用）：先 `ensure_token`（过期自动重登），
    /// 再 `validate_token`。重登出的新 token 由调用方存回。
    pub async fn check_cookie(&self, entry: &PanProviderTokens) -> Result<bool> {
        match self.ensure_token(entry).await? {
            Some((token, _)) => Ok(self.validate_token(&token).await),
            None => Ok(false),
        }
    }

    // ---------- 分享链解析（不转存） ----------

    /// 分享链直解析：列目录 → 首个可播文件 → download/info 取直链 → `sPt()` 解码。
    /// 返回 None 时调用方回落到猫源 push 站 / 应用内浏览器。
    pub async fn resolve_share(
        &self,
        share_url: &str,
        token: &str,
    ) -> Result<ResolvedPlay> {
        let started = std::time::Instant::now();
        let (share_key, share_pwd) = parse_share_url(share_url)
            .ok_or_else(|| invalid("不是 123 分享链"))?;
        let first = self
            .collect_first_playable(&share_key, &share_pwd, "0", token, 0, started)
            .await?
            .ok_or_else(|| invalid("123 分享里没有可播文件"))?;
        let file_id = first
            .get("FileId")
            .and_then(Value::as_i64)
            .map(|n| n.to_string())
            .or_else(|| {
                first
                    .get("FileId")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string())
            })
            .filter(|s| !s.is_empty() && s != "0")
            .ok_or_else(|| invalid("123 分享文件缺 FileId"))?;
        let s3_key_flag = first
            .get("S3KeyFlag")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let size = first.get("Size").and_then(Value::as_i64).unwrap_or(0);
        let etag = first
            .get("Etag")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = self
            .download_info(&share_key, &file_id, s3_key_flag, size, &etag, token)
            .await?;
        let headers = json!({
            "User-Agent": PAN123_WEB_UA,
            "Authorization": format!("Bearer {token}"),
        });
        Ok(ResolvedPlay {
            play_url: None,
            download_url: Some(url),
            headers,
        })
    }

    /// 递归列分享目录，找第一个可播文件。
    async fn collect_first_playable(
        &self,
        share_key: &str,
        share_pwd: &str,
        parent_file_id: &str,
        token: &str,
        depth: u32,
        started: std::time::Instant,
    ) -> Result<Option<Value>> {
        if depth > LIST_MAX_DEPTH || started.elapsed() > RESOLVE_TIMEOUT {
            return Ok(None);
        }
        let mut next: i64 = 0;
        for _page in 0..LIST_MAX_PAGE {
            let url = format!(
                "{API_HOST}/b/api/share/get?limit={}&next={}&orderBy=file_name&orderDirection=asc&shareKey={}&SharePwd={}&ParentFileId={}&Page=1",
                LIST_PAGE_SIZE,
                next,
                url_encode(share_key),
                url_encode(share_pwd),
                url_encode(parent_file_id),
            );
            let v = self.get_json(&url, token).await?;
            let code = v.get("code").and_then(Value::as_i64).unwrap_or(-1);
            if code != 0 {
                if code == 5103 || code == 5104 {
                    return Err(invalid("123 分享链接无效或已过期"));
                }
                let msg = v
                    .get("message")
                    .or_else(|| v.get("msg"))
                    .and_then(Value::as_str)
                    .unwrap_or("123 分享列目录失败");
                return Err(invalid(msg.to_string()));
            }
            let list = v
                .pointer("/data/InfoList")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if list.is_empty() {
                break;
            }
            for item in &list {
                if is_playable(item) {
                    return Ok(Some(item.clone()));
                }
            }
            for item in &list {
                if is_folder(item) {
                    let fid = item
                        .get("FileId")
                        .and_then(Value::as_i64)
                        .map(|n| n.to_string())
                        .or_else(|| {
                            item.get("FileId")
                                .and_then(Value::as_str)
                                .map(|s| s.to_string())
                        })
                        .unwrap_or_default();
                    if !fid.is_empty() && fid != "0" {
                        if let Some(found) = Box::pin(self.collect_first_playable(
                            share_key,
                            share_pwd,
                            &fid,
                            token,
                            depth + 1,
                            started,
                        ))
                        .await?
                        {
                            return Ok(Some(found));
                        }
                    }
                }
            }
            next = v.pointer("/data/Next").and_then(Value::as_i64).unwrap_or(0);
            if next <= 0 || (list.len() as u32) < LIST_PAGE_SIZE {
                break;
            }
        }
        Ok(None)
    }

    /// 取分享文件直链：`POST /b/api/share/download/info`（appHeader），
    /// 返回 `data.DownloadURL`，再过 `sPt()` 解码才是真地址。
    async fn download_info(
        &self,
        share_key: &str,
        file_id: &str,
        s3_key_flag: i64,
        size: i64,
        etag: &str,
        token: &str,
    ) -> Result<String> {
        let url = format!("{API_HOST}/b/api/share/download/info");
        let body = json!({
            "ShareKey": share_key,
            "FileID": file_id,
            "S3KeyFlag": s3_key_flag,
            "Size": size,
            "Etag": etag,
        });
        let v = self.post_json(&url, body, Some(token), true).await?;
        let code = v.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code != 0 {
            let msg = v
                .get("message")
                .or_else(|| v.get("msg"))
                .and_then(Value::as_str)
                .unwrap_or("123 取直链失败");
            return Err(invalid(msg.to_string()));
        }
        let download_url = v
            .pointer("/data/DownloadURL")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("123 取直链失败（回包无 DownloadURL）"))?;
        Ok(decode_play_url(download_url))
    }
}

/// 解析 123 分享链：分享码 + 提取码。
/// 域名：`123684/123865/123912/123592/123pan` 的 `.com/.cn`（可带 `www.`），
/// 或 `<任意>.share.<任意>`；路径 `/s/<码>` 或 `/123pan/<码>`（`.html` 可选）。
/// 提取码：① 先找 `?pwd=`，取到 `#` 为止，去掉非字母数字；② 找不到时取
/// 第一个 `?` 之后的所有内容去掉非字母数字；③ 预处理：链接先
/// `decodeURIComponent`，若无 `?` 但含 `提取码:`，则把 `提取码:` 换成 `?`。
fn parse_share_url(share_url: &str) -> Option<(String, String)> {
    let mut url = percent_decode(share_url);
    if !url.contains('?') && url.contains("提取码:") {
        url = url.replacen("提取码:", "?", 1);
    }
    let re_host = regex::Regex::new(
        r"(?i)https?://(?:www\.123(?:684|865|912|592|pan)\.(?:com|cn)|123(?:684|865|912|592|pan)\.(?:com|cn)|[A-Za-z0-9]+\.share\.[A-Za-z0-9.-]+)(?::\d+)?/(?:s|123pan)/([\w-]+)",
    )
    .ok()?;
    let code = re_host.captures(&url)?.get(1)?.as_str().to_string();
    let pwd = extract_share_pwd(&url);
    Some((code, pwd))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(n) = u8::from_str_radix(hex, 16) {
                    out.push(n);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 提取码：先找 `?pwd=`（取到 `#` 为止，去非字母数字）；找不到时取
/// 第一个 `?` 之后的所有内容去非字母数字。
fn extract_share_pwd(url: &str) -> String {
    let non_alnum = |s: &str| -> String {
        s.chars().filter(|c| c.is_alphanumeric()).collect()
    };
    if let Some(idx) = url.find("?pwd=") {
        let rest = &url[idx + 5..];
        let end = rest.find('#').unwrap_or(rest.len());
        return non_alnum(&rest[..end]);
    }
    if let Some(idx) = url.find('?') {
        let rest = &url[idx + 1..];
        let end = rest.find('#').unwrap_or(rest.len());
        return non_alnum(&rest[..end]);
    }
    String::new()
}

/// `sPt()`：直链还要解一次——若含 `filename` 原样返回；否则取该 URL 的
/// 第一个 query 参数的值，base64 解码，解出来的 UTF-8 字符串才是真直链。
fn decode_play_url(url: &str) -> String {
    if url.contains("filename") {
        return url.to_string();
    }
    let Some(q) = url.split('?').nth(1) else {
        return url.to_string();
    };
    let Some(first) = q.split('&').next() else {
        return url.to_string();
    };
    let Some((_, value)) = first.split_once('=') else {
        return url.to_string();
    };
    match base64_url_decode(value) {
        Some(bytes) => String::from_utf8(bytes).unwrap_or_else(|_| url.to_string()),
        None => url.to_string(),
    }
}

/// base64url 解码（补 `=` 到 4 的倍数，`-`/`_` 换回 `+`/`/`）。
fn base64_url_decode(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let mut norm = s.replace('-', "+").replace('_', "/");
    while norm.len() % 4 != 0 {
        norm.push('=');
    }
    base64::engine::general_purpose::STANDARD
        .decode(norm)
        .ok()
}

/// 是否文件夹：`Type != 0` 即文件夹（另 `Category==0 && Type==1` 也算）。
fn is_folder(item: &Value) -> bool {
    let ty = item.get("Type").and_then(Value::as_i64).unwrap_or(0);
    if ty != 0 {
        return true;
    }
    let cat = item.get("Category").and_then(Value::as_i64).unwrap_or(-1);
    cat == 0 && ty == 1
}

/// 是否可播：是文件（不是文件夹）且文件名是视频扩展名。
fn is_playable(item: &Value) -> bool {
    if is_folder(item) {
        return false;
    }
    let name = item.get("FileName").and_then(Value::as_str).unwrap_or("");
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    PLAYABLE_EXTS.contains(&ext.as_str())
}

fn url_encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn parse_share_url_cases() {
        let (code, pwd) = parse_share_url("https://www.123684.com/s/abc123").unwrap();
        assert_eq!(code, "abc123");
        assert_eq!(pwd, "");
        let (code, pwd) =
            parse_share_url("https://www.123684.com/s/abc123?pwd=xyz9").unwrap();
        assert_eq!(code, "abc123");
        assert_eq!(pwd, "xyz9");
        let (code, pwd) =
            parse_share_url("https://123pan.com/123pan/abc-123.html").unwrap();
        assert_eq!(code, "abc-123");
        assert_eq!(pwd, "");
        assert!(parse_share_url("https://pan.quark.cn/s/abc").is_none());
        assert!(parse_share_url("https://www.123684.com/s/abc?foo=bar").is_some());
    }

    #[test]
    fn extract_pwd_cases() {
        assert_eq!(extract_share_pwd("https://x/s/abc?pwd=xy12"), "xy12");
        assert_eq!(extract_share_pwd("https://x/s/abc?pwd=xy-12#frag"), "xy12");
        // 无 ?pwd= 时取 ? 后全部内容去非字母数字（bundle 的粗暴 fallback）。
        assert_eq!(extract_share_pwd("https://x/s/abc?ab12"), "ab12");
        assert_eq!(extract_share_pwd("https://x/s/abc"), "");
    }

    #[test]
    fn decode_play_url_cases() {
        // 含 filename 原样返回。
        let u = "https://cdn.example.com/a.mp4?filename=movie.mp4&x=1";
        assert_eq!(decode_play_url(u), u);
        // 否则取第一个 query 参数 base64 解码。
        let real = "https://real.example.com/video.mp4";
        let b64 = base64::engine::general_purpose::STANDARD.encode(real.as_bytes());
        let wrapped = format!("https://mid.example.com/dl?data={b64}&other=1");
        assert_eq!(decode_play_url(&wrapped), real);
        // 解不出时原样返回。
        assert_eq!(decode_play_url("https://x/dl?data=!!!"), "https://x/dl?data=!!!");
    }

    #[test]
    fn jwt_exp_cases() {
        // header.payload.signature，payload = {"exp": 1700000000}
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"exp":1700000000}"#.as_bytes());
        let token = format!("eyJhbGciOiJIUzI1NiJ9.{payload}.sig");
        assert_eq!(Pan123Client::jwt_exp(&token), Some(1700000000));
        assert_eq!(Pan123Client::jwt_exp("not-a-jwt"), None);
        assert_eq!(Pan123Client::jwt_exp("a.b"), None);
    }

    #[test]
    fn folder_and_playable() {
        assert!(is_folder(&json!({"Type": 1, "FileName": "dir"})));
        assert!(is_folder(&json!({"Type": 2, "FileName": "dir"})));
        assert!(!is_folder(&json!({"Type": 0, "FileName": "a.mp4"})));
        assert!(is_playable(&json!({"Type": 0, "FileName": "movie.mkv"})));
        assert!(!is_playable(&json!({"Type": 0, "FileName": "doc.pdf"})));
        assert!(!is_playable(&json!({"Type": 1, "FileName": "dir.mp4"})));
    }
}
