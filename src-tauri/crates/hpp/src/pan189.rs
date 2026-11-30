//! 189 天翼云盘客户端（WebHome 网盘，宿主侧实现，不走猫源）。
//!
//! 依据 `docs/research/webhome-pan-drives-research.md` §四 1.1–1.5
//!（牛二 bundle 的 189 客户端）。三条登录路（扫码 / 账号密码 RSA /
//!短信二验）最后都落到同一份 Cookie；播放前置是三层凭证链
//! Cookie → sessionKey → accessToken（两处 MD5 签名）；分享列表匿名、
//!播放才登录、无转存、无删除。
//!
//! 已核对的 bundle 细节：扫码轮询的 `date` 格式是
//! `yyyy-MM-ddHH:mm:ss.SSS`（日期与时间之间**没有空格**）；分享头
//! `browser-id: 3e7c817cbd911a2f917b42518d320fb8` 写死；账号密码先
//! `{NRP}\n` + RSA_PKCS1_PADDING hex；`Timestamp` 是毫秒。

use crate::webhome_pan::PanProviderTokens;
use crate::{PluginError, Result};
use md5::Digest;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// 桌面 Chrome 111 UA（189 全程用这套）。
pub const PAN189_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/111.0.0.0 Safari/537.36";
/// 签名用的 appKey。
const APP_KEY: &str = "600100422";
/// 分享头的写死 browser-id。
const SHARE_BROWSER_ID: &str = "3e7c817cbd911a2f917b42518d320fb8";
/// refreshCookie 时 loginUrl.action 的写死 browserId（与扫码的随机值不同）。
const REFRESH_BROWSER_ID: &str = "017ddd49de16b04d7a7b873e3e7fc909";

const API_TIMEOUT: Duration = Duration::from_secs(15);
/// 解析整体超时（35 秒）。
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(35);
/// 跟随重定向最多次数。
const MAX_REDIRECTS: usize = 8;
/// 分享列目录每页条数。
const LIST_PAGE_SIZE: u32 = 60;
/// 分享列目录最多翻页数。
const LIST_MAX_PAGE: u32 = 30;
/// 分享列目录最大递归深度。
const LIST_MAX_DEPTH: u32 = 4;

/// 可播放的扩展名（研究文档 §四 1.3 的 `Zs0` 表，不区分大小写）。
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

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// MD5 hex 小写。
fn md5_hex(s: &str) -> String {
    let mut h = md5::Md5::new();
    h.update(s.as_bytes());
    hex_encode(&h.finalize())
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

/// bundle 的 `CEr`：`yyyy-MM-ddHH:mm:ss.SSS`，日期与时间之间没有空格。
fn format_date(ms: u64) -> String {
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = secs / 86400;
    let rem = secs % 86400;
    let (hour, min, sec) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // 民用历算（Howard Hinnant 算法），不依赖 chrono。
    let z = days as i64 + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02}{:02}:{:02}:{:02}.{:03}",
        y, m, d, hour, min, sec, millis
    )
}

/// 分享解析结果（189 只有原画，不转码）。
pub struct ResolvedPlay {
    /// 转码地址（189 没有转码，恒为 None）。
    pub play_url: Option<String>,
    /// 原文件下载地址（原画直链）。
    pub download_url: Option<String>,
    /// 随播放地址带的请求头（桌面 UA，无 Cookie；播放直连，无代理）。
    pub headers: Value,
}

/// 扫码登录的会话状态（poll 时用）。
struct QrSession {
    lt: String,
    req_id: String,
    index: String,
    return_url: String,
    param_id: String,
    app_key: String,
    client_type: String,
    encryuuid: String,
    uuid: String,
}

/// 短信二验的待提交状态（账号密码登录返回 sms:true 时用）。
pub struct SmsPending {
    pub mobile: String,
    pub enc_account: String,
    pub enc_password: String,
    pub return_url: String,
    pub param_id: String,
}

/// 账号密码登录的结果：直接成功，或需要短信二验。
pub enum AccountLoginOutcome {
    Success(String),
    NeedsSms(SmsPending),
}

/// 扫码轮询状态（与夸克/UC/百度/115 的 `LoginPoll` 同形）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginPoll {
    Waiting,
    Success,
    Expired,
    Error,
}

impl LoginPoll {
    pub fn as_str(&self) -> &'static str {
        match self {
            LoginPoll::Waiting => "waiting",
            LoginPoll::Success => "success",
            LoginPoll::Expired => "expired",
            LoginPoll::Error => "error",
        }
    }
}

/// 扫码登录任务表（taskId → 会话）。
#[derive(Default)]
pub struct Pan189Login {
    tasks: Mutex<HashMap<String, QrSession>>,
}

pub struct Pan189Client {
    client: wreq::Client,
    /// accessToken 内存缓存（Cookie 变就失效）：(cookie, access_token)。
    access_token: Mutex<Option<(String, String)>>,
    /// 待提交的短信二验（一次只处理一个账号密码登录）。
    sms_pending: Mutex<Option<SmsPending>>,
}

impl Pan189Client {
    pub fn new() -> Result<Self> {
        let client = wreq::Client::builder()
            .no_proxy()
            .redirect(wreq::redirect::Policy::none())
            .build()
            .map_err(|e| invalid(format!("189 客户端创建失败：{e}")))?;
        Ok(Self {
            client,
            access_token: Mutex::new(None),
            sms_pending: Mutex::new(None),
        })
    }

    // ---------- 通用请求头 ----------

    /// `rs(cookie)`：桌面 UA + Accept + Cookie（Cookie 可空）。
    fn rs_headers(&self, req: wreq::RequestBuilder, cookie: &str) -> wreq::RequestBuilder {
        let mut r = req
            .header("User-Agent", PAN189_UA)
            .header("Accept", "application/json;charset=UTF-8");
        if !cookie.is_empty() {
            r = r.header("Cookie", cookie);
        }
        r
    }

    /// `shareHeaders(shareId, passCode)`：桌面 UA + Accept + Referer +
    /// Sign-Type: 1 + 写死 browser-id；有访问码时加
    /// `Cookie: share_<shareId>=<passCode>`。
    fn share_headers(
        &self,
        req: wreq::RequestBuilder,
        share_code: &str,
        share_id: &str,
        pass_code: &str,
    ) -> wreq::RequestBuilder {
        let mut r = req
            .header("User-Agent", PAN189_UA)
            .header("Accept", "application/json;charset=UTF-8")
            .header(
                "Referer",
                format!(
                    "https://cloud.189.cn/web/share?code={}",
                    url_encode(share_code)
                ),
            )
            .header("Sign-Type", "1")
            .header("browser-id", SHARE_BROWSER_ID);
        if !pass_code.is_empty() {
            r = r.header("Cookie", format!("share_{share_id}={pass_code}"));
        }
        r
    }

    // ---------- 通用请求 ----------

    async fn get_json(&self, url: &str, cookie: &str) -> Result<Value> {
        let rsp = self
            .rs_headers(self.client.get(url), cookie)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("189 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let text = rsp.text().await.unwrap_or_default();
        serde_json::from_str(&text)
            .map_err(|_| invalid(format!("189 返回无效 JSON：{}", truncate_error(&text))))
    }

    async fn post_form(
        &self,
        url: &str,
        form: &[(&str, String)],
        cookie: &str,
        extra: &[(&str, String)],
    ) -> Result<wreq::Response> {
        let mut req = self.client.post(url);
        req = self.rs_headers(req, cookie);
        req = req.header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8");
        for (k, v) in extra {
            req = req.header(*k, v.clone());
        }
        let body: String = form
            .iter()
            .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        let rsp = req
            .body(body)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("189 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        Ok(rsp)
    }

    /// 从响应头收集 set-cookie，拼成 `a=b; c=d`。
    fn collect_set_cookie(rsp: &wreq::Response) -> String {
        let mut parts: Vec<String> = Vec::new();
        for v in rsp.headers().get_all("set-cookie").iter() {
            if let Ok(s) = v.to_str() {
                if let Some(pair) = s.split(';').next() {
                    let pair = pair.trim();
                    if !pair.is_empty() {
                        parts.push(pair.to_string());
                    }
                }
            }
        }
        parts.join("; ")
    }

    /// 跟随重定向最多 8 次，收集全部 set-cookie，返回拼好的 Cookie。
    /// 每次请求都带当前 Cookie（`_v()` 的做法）。
    async fn follow_redirects(&self, mut url: String, mut cookie: String) -> String {
        for _ in 0..MAX_REDIRECTS {
            let rsp = match self
                .rs_headers(self.client.get(&url), &cookie)
                .timeout(API_TIMEOUT)
                .send()
                .await
            {
                Ok(r) => r,
                Err(_) => break,
            };
            let new_cookie = Self::collect_set_cookie(&rsp);
            if !new_cookie.is_empty() {
                cookie = merge_cookie(&cookie, &new_cookie);
            }
            let Some(loc) = rsp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string())
            else {
                break;
            };
            url = resolve_url(&url, &loc);
        }
        cookie
    }

    // ---------- 扫码登录（A） ----------

    /// 扫码登录第一步：入口 URL → 两次 location → lt/reqId → appConf →
    /// getUUID。返回 `(taskId, qrContent, qrImage)`，qrContent 就是 `uuid`
    /// 本身（bundle 直接把它当二维码内容返回），qrImage 是渲染好的 SVG。
    pub async fn start_login(&self, login: &Pan189Login) -> Result<(String, String, String)> {
        let browser_id = random_hex(16);
        let entry = format!(
            "https://cloud.189.cn/api/portal/loginUrl.action?redirectURL=https%3A%2F%2Fcloud.189.cn%2Fweb%2Fredirect.html&defaultSaveName=3&defaultSaveNameCheck=uncheck&browserId={browser_id}"
        );
        let loc1 = self.get_location(&entry, "").await?;
        let index = self.get_location(&loc1, "").await?;
        let lt = query_param(&index, "lt")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("189 二维码登录参数获取失败（无 lt）"))?;
        let req_id = query_param(&index, "reqId")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("189 二维码登录参数获取失败（无 reqId）"))?;
        // appConf
        let extra = [
            ("Referer", index.clone()),
            ("lt", lt.clone()),
            ("reqId", req_id.clone()),
        ];
        let rsp = self
            .post_form(
                "https://open.e.189.cn/api/logbox/oauth2/appConf.do",
                &[("version", "2.0".to_string()), ("appKey", "cloud".to_string())],
                "",
                &extra,
            )
            .await?;
        let text = rsp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| invalid(format!("189 appConf 返回无效 JSON：{}", truncate_error(&text))))?;
        let data = v.get("data").unwrap_or(&v);
        let return_url = data
            .get("returnUrl")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let param_id = data
            .get("paramId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let app_key = data
            .get("appKey")
            .and_then(Value::as_str)
            .unwrap_or("cloud")
            .to_string();
        let client_type = data
            .get("clientType")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        // getUUID
        let rsp = self
            .post_form(
                "https://open.e.189.cn/api/logbox/oauth2/getUUID.do",
                &[],
                "",
                &extra,
            )
            .await?;
        let text = rsp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| invalid(format!("189 getUUID 返回无效 JSON：{}", truncate_error(&text))))?;
        let data = v.get("data").unwrap_or(&v);
        let encryuuid = data
            .get("encryuuid")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let uuid = data
            .get("uuid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("189 二维码获取失败（无 uuid）"))?
            .to_string();
        let task_id = uuid::Uuid::new_v4().to_string();
        login.tasks.lock().unwrap().insert(
            task_id.clone(),
            QrSession {
                lt,
                req_id,
                index,
                return_url,
                param_id,
                app_key,
                client_type,
                encryuuid,
                uuid: uuid.clone(),
            },
        );
        let qr_image = qr_svg_data_url(&uuid)?;
        Ok((task_id, uuid, qr_image))
    }

    /// 扫码轮询：`qrcodeLoginState.do`。status == "0" 时先把本次响应
    /// set-cookie 存为 refreshCookie，再跟 redirectUrl/toUrl 收集 Cookie。
    /// 返回 `(状态, Option<(cookie, refresh_cookie)>)`。
    pub async fn poll_login(
        &self,
        login: &Pan189Login,
        task_id: &str,
    ) -> Result<(LoginPoll, Option<(String, String)>)> {
        let session = {
            let tasks = login.tasks.lock().unwrap();
            tasks.get(task_id).map(|s| QrSession {
                lt: s.lt.clone(),
                req_id: s.req_id.clone(),
                index: s.index.clone(),
                return_url: s.return_url.clone(),
                param_id: s.param_id.clone(),
                app_key: s.app_key.clone(),
                client_type: s.client_type.clone(),
                encryuuid: s.encryuuid.clone(),
                uuid: s.uuid.clone(),
            })
        };
        let Some(s) = session else {
            return Ok((LoginPoll::Error, None));
        };
        let now = now_ms();
        let extra = [
            ("Referer", s.index.clone()),
            ("reqId", s.req_id.clone()),
        ];
        let form: Vec<(&str, String)> = vec![
            ("appId", s.app_key.clone()),
            ("encryuuid", s.encryuuid.clone()),
            ("date", format_date(now)),
            ("uuid", s.uuid.clone()),
            ("returnUrl", s.return_url.clone()),
            ("clientType", s.client_type.clone()),
            ("timeStamp", now.to_string()),
            ("state", String::new()),
            ("isOauth2", "false".to_string()),
            ("cb_SaveName", "0".to_string()),
            ("paramId", s.param_id.clone()),
        ];
        let rsp = self
            .post_form(
                "https://open.e.189.cn/api/logbox/oauth2/qrcodeLoginState.do",
                &form,
                "",
                &extra,
            )
            .await?;
        let refresh_cookie = Self::collect_set_cookie(&rsp);
        let text = rsp.text().await.unwrap_or_default();
        let v: Value = if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
            parsed
        } else {
            serde_json::from_str(&text)
                .map_err(|_| invalid(format!("189 扫码轮询返回无效 JSON：{}", truncate_error(&text))))?
        };
        let status = v
            .get("status")
            .and_then(|x| x.as_str().map(|s| s.to_string()).or_else(|| x.as_i64().map(|n| n.to_string())))
            .unwrap_or_default();
        if status != "0" {
            return Ok((LoginPoll::Waiting, None));
        }
        let redirect = v
            .get("redirectUrl")
            .or_else(|| v.get("toUrl"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("189 扫码成功，但没有返回跳转地址"))?
            .to_string();
        let cookie = self.follow_redirects(redirect, String::new()).await;
        if cookie.is_empty() {
            return Err(invalid("189 扫码成功，但没有拿到 Cookie"));
        }
        login.tasks.lock().unwrap().remove(task_id);
        Ok((LoginPoll::Success, Some((cookie, refresh_cookie))))
    }

    pub fn cancel_login(&self, login: &Pan189Login, task_id: &str) {
        login.tasks.lock().unwrap().remove(task_id);
    }

    /// 取一次 `location` 响应头（不跟随重定向）。
    async fn get_location(&self, url: &str, cookie: &str) -> Result<String> {
        let rsp = self
            .rs_headers(self.client.get(url), cookie)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("189 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        rsp.headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("189 未拿到跳转地址"))
    }

    // ---------- 账号密码登录（B） + 短信二验（C） ----------

    /// 账号密码登录：udb 入口页 → autoLogin → appConf → RSA 公钥 →
    /// loginSubmit。成功返回 `Success(cookie)`；需要短信二验时返回
    /// `NeedsSms`（已先发过短信码），调用方让用户输码后走 `submit_sms`。
    pub async fn account_login(
        &self,
        account: &str,
        password: &str,
    ) -> Result<AccountLoginOutcome> {
        let udb = "https://m.cloud.189.cn/udb/udb_login.jsp?pageId=1&pageKey=default&clientType=wap&redirectURL=https://m.cloud.189.cn/zhuanti/2021/shakeLottery/index.html";
        let html = self
            .client
            .get(udb)
            .header("User-Agent", PAN189_UA)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| invalid(format!("189 请求失败：{}", truncate_error(&e.to_string()))))?
            .text()
            .await
            .unwrap_or_default();
        let re = regex::Regex::new(
            r#"https://open\.e\.189\.cn/api/logbox/oauth2/(?:wap/)?autoLogin\.do\?[^"'\s<>]+"#,
        )
        .map_err(|_| invalid("189 正则编译失败"))?;
        let auto_login = re
            .find(&html)
            .map(|m| m.as_str().to_string())
            .ok_or_else(|| invalid("189 未获取到自动登录地址"))?;
        // 跟随 autoLogin 拿临时 Cookie。
        let temp_cookie = self.follow_redirects(auto_login.clone(), String::new()).await;
        // autoLogin → appConf，读 lt / returnUrl / paramId。
        let app_conf_url = auto_login.replacen("autoLogin", "appConf", 1);
        let v = self
            .rs_headers(self.client.get(&app_conf_url), &temp_cookie)
            .header("Referer", udb)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| invalid(format!("189 请求失败：{}", truncate_error(&e.to_string()))))?
            .text()
            .await
            .unwrap_or_default();
        let v: Value = serde_json::from_str(&v)
            .map_err(|_| invalid(format!("189 appConf 返回无效 JSON：{}", truncate_error(&v))))?;
        let data = v.get("data").unwrap_or(&v);
        let lt = data
            .get("lt")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("189 登录参数缺失（lt）"))?
            .to_string();
        let return_url = data
            .get("returnUrl")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let param_id = data
            .get("paramId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        // RSA 公钥。
        let rsp = self
            .post_form(
                "https://open.e.189.cn/api/logbox/config/encryptConf.do",
                &[],
                "",
                &[("Referer", "https://open.e.189.cn/".to_string())],
            )
            .await?;
        let text = rsp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| invalid(format!("189 encryptConf 返回无效 JSON：{}", truncate_error(&text))))?;
        let data = v.get("data").unwrap_or(&v);
        let pub_key = data
            .get("pubKey")
            .or_else(|| data.get("publicKey"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("189 登录参数缺失（RSA 公钥）"))?
            .to_string();
        let enc_account = format!("{{NRP}}\n{}", rsa_encrypt_hex(&pub_key, account)?);
        let enc_password = format!("{{NRP}}\n{}", rsa_encrypt_hex(&pub_key, password)?);
        // loginSubmit。
        let form: Vec<(&str, String)> = vec![
            ("appKey", "cloud".to_string()),
            ("accountType", "01".to_string()),
            ("userName", enc_account.clone()),
            ("password", enc_password.clone()),
            ("validateCode", String::new()),
            ("captchaToken", String::new()),
            ("returnUrl", return_url.clone()),
            ("cb_SaveName", "3".to_string()),
            ("mailSuffix", "@189.cn".to_string()),
            ("version", "v2.0".to_string()),
            ("paramId", param_id.clone()),
        ];
        let rsp = self
            .post_form(
                "https://open.e.189.cn/api/logbox/oauth2/loginSubmit.do",
                &form,
                "",
                &[
                    ("Referer", "https://open.e.189.cn/".to_string()),
                    ("lt", lt.clone()),
                ],
            )
            .await?;
        let loc = rsp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let text = rsp.text().await.unwrap_or_default();
        let v: Value = if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&text).unwrap_or(json!({}))
        };
        let ok = v
            .get("result")
            .and_then(|x| x.as_str().map(|s| s.to_string()).or_else(|| x.as_i64().map(|n| n.to_string())))
            .or_else(|| v.get("code").and_then(|x| x.as_str().map(|s| s.to_string()).or_else(|| x.as_i64().map(|n| n.to_string()))))
            .map(|s| s == "0")
            .unwrap_or(false);
        if ok {
            let redirect = v
                .get("toUrl")
                .or_else(|| v.get("redirectUrl"))
                .and_then(Value::as_str)
                .map(|s| s.to_string())
                .or(loc)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| invalid("189 登录成功，但没有返回跳转地址"))?;
            let cookie = self.follow_redirects(redirect, String::new()).await;
            if cookie.is_empty() {
                return Err(invalid("189 登录成功，但没有拿到 Cookie"));
            }
            return Ok(AccountLoginOutcome::Success(cookie));
        }
        // 需要短信二验：先发短信码。
        if let Some(mobile) = v.get("mobile").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let mobile = mobile.to_string();
            let rsp = self
                .post_form(
                    "https://open.e.189.cn/api/logbox/oauth2/sendSmsCodeForSecondAuth.do",
                    &[("mobile", mobile.clone()), ("appKey", "cloud".to_string())],
                    "",
                    &[],
                )
                .await?;
            let text = rsp.text().await.unwrap_or_default();
            let v: Value = serde_json::from_str(&text).unwrap_or(json!({}));
            let sent = v
                .get("result")
                .or_else(|| v.get("code"))
                .and_then(|x| x.as_str().map(|s| s.to_string()).or_else(|| x.as_i64().map(|n| n.to_string())))
                .map(|s| s == "0")
                .unwrap_or(false);
            if !sent {
                return Err(invalid("189 短信验证码发送失败"));
            }
            let pending = SmsPending {
                mobile: mobile.clone(),
                enc_account,
                enc_password,
                return_url,
                param_id,
            };
            *self.sms_pending.lock().unwrap() = Some(SmsPending {
                mobile: pending.mobile.clone(),
                enc_account: pending.enc_account.clone(),
                enc_password: pending.enc_password.clone(),
                return_url: pending.return_url.clone(),
                param_id: pending.param_id.clone(),
            });
            return Ok(AccountLoginOutcome::NeedsSms(pending));
        }
        let msg = v
            .get("msg")
            .or_else(|| v.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("189 登录失败");
        Err(invalid(msg.to_string()))
    }

    /// 短信二验提交：密码字段是 `epd`（短信码的 RSA 加密），不是 `password`。
    pub async fn submit_sms(&self, mobile: &str, code: &str) -> Result<String> {
        let pending = self
            .sms_pending
            .lock()
            .unwrap()
            .take()
            .filter(|p| p.mobile == mobile)
            .ok_or_else(|| invalid("189 短信验证任务不存在或已过期，请重新登录"))?;
        // 短信码也要 RSA 加密（公钥已在 account_login 里取过，这里重新取一次）。
        let rsp = self
            .post_form(
                "https://open.e.189.cn/api/logbox/config/encryptConf.do",
                &[],
                "",
                &[("Referer", "https://open.e.189.cn/".to_string())],
            )
            .await?;
        let text = rsp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| invalid(format!("189 encryptConf 返回无效 JSON：{}", truncate_error(&text))))?;
        let data = v.get("data").unwrap_or(&v);
        let pub_key = data
            .get("pubKey")
            .or_else(|| data.get("publicKey"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("189 登录参数缺失（RSA 公钥）"))?
            .to_string();
        let enc_code = format!("{{NRP}}\n{}", rsa_encrypt_hex(&pub_key, code)?);
        let form: Vec<(&str, String)> = vec![
            ("mobile", mobile.to_string()),
            ("appKey", "cloud".to_string()),
            ("accountType", "01".to_string()),
            ("userName", pending.enc_account.clone()),
            ("epd", enc_code),
            ("returnUrl", pending.return_url.clone()),
            ("cb_SaveName", "1".to_string()),
            ("isOauth2", "false".to_string()),
            ("state", String::new()),
            ("paramId", pending.param_id.clone()),
        ];
        let rsp = self
            .post_form(
                "https://open.e.189.cn/api/logbox/oauth2/submitForSecondAuth.do",
                &form,
                "",
                &[("Referer", "https://open.e.189.cn/".to_string())],
            )
            .await?;
        let loc = rsp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let text = rsp.text().await.unwrap_or_default();
        let v: Value = if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&text).unwrap_or(json!({}))
        };
        let redirect = v
            .get("toUrl")
            .or_else(|| v.get("redirectUrl"))
            .and_then(Value::as_str)
            .map(|s| s.to_string())
            .or(loc)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("189 短信验证失败（无跳转地址）"))?;
        let cookie = self.follow_redirects(redirect, String::new()).await;
        if cookie.is_empty() {
            return Err(invalid("189 短信验证成功，但没有拿到 Cookie"));
        }
        Ok(cookie)
    }

    // ---------- Cookie 有效性与刷新（D） ----------

    /// `isCookieValid`：getUserBriefInfo 能读到 sessionKey 即有效。
    pub async fn is_cookie_valid(&self, cookie: &str) -> bool {
        if cookie.trim().is_empty() {
            return false;
        }
        match self.get_session_key(cookie).await {
            Ok(Some(_)) => true,
            _ => false,
        }
    }

    /// `check_cookie`（供状态页用）：只校验当前 Cookie，不自动刷新/重登。
    pub async fn check_cookie(&self, cookie: &str) -> bool {
        self.is_cookie_valid(cookie).await
    }

    /// 取 sessionKey（`m.cloud.189.cn/v2/getUserBriefInfo.action`）。
    async fn get_session_key(&self, cookie: &str) -> Result<Option<String>> {
        let v = self
            .get_json("https://m.cloud.189.cn/v2/getUserBriefInfo.action", cookie)
            .await?;
        let key = v
            .get("sessionKey")
            .or_else(|| v.pointer("/data/sessionKey"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        Ok(key)
    }

    /// `refreshCookie()`：loginUrl.action（写死 browserId）→ 取一次
    /// location（带旧 Cookie）→ 再用 refreshCookie 取一次 location →
    /// 跟随重定向收集 Cookie → 用新 Cookie 里的 JSESSIONID、
    /// COOKIE_LOGIN_USER 两项覆盖旧 Cookie 对应项。任一步失败返回 None
    ///（静默失败，交给上层）。
    async fn refresh_cookie(&self, cookie: &str, refresh_cookie: &str) -> Option<String> {
        if refresh_cookie.trim().is_empty() {
            return None;
        }
        let entry = format!(
            "https://cloud.189.cn/api/portal/loginUrl.action?redirectURL=https%3A%2F%2Fcloud.189.cn%2Fweb%2Fredirect.html&defaultSaveName=3&defaultSaveNameCheck=uncheck&browserId={REFRESH_BROWSER_ID}"
        );
        let loc1 = self.get_location(&entry, cookie).await.ok()?;
        let loc2 = self.get_location(&loc1, refresh_cookie).await.ok()?;
        let new_cookie = self.follow_redirects(loc2, cookie.to_string()).await;
        if new_cookie.is_empty() {
            return None;
        }
        let merged = merge_cookie(cookie, &new_cookie);
        // 用新 Cookie 里的 JSESSIONID、COOKIE_LOGIN_USER 覆盖旧 Cookie。
        let mut out = merged;
        for name in ["JSESSIONID", "COOKIE_LOGIN_USER"] {
            if let Some(val) = cookie_value(&new_cookie, name) {
                out = set_cookie_value(&out, name, &val);
            }
        }
        Some(out)
    }

    /// `ensureCookie()`：现 Cookie 有效 → 直接用；否则 refreshCookie →
    /// 校验通过则用（并清空内存 accessToken）；否则若存有账号密码 →
    /// 自动走账号密码登录（失败且需要短信时抛“自动登录需要短信验证，
    /// 请到配置中心完成登录”，不自动发短信）；否则按有无旧 Cookie 抛错。
    /// 返回 `(cookie, 是否换了新 cookie)`，调用方在换了时存回文件。
    pub async fn ensure_cookie(
        &self,
        entry: &PanProviderTokens,
    ) -> Result<(String, bool)> {
        let cookie = entry.cookie.clone().unwrap_or_default();
        if self.is_cookie_valid(&cookie).await {
            return Ok((cookie, false));
        }
        if let Some(refresh) = entry.refresh_cookie.as_ref().filter(|s| !s.trim().is_empty()) {
            if let Some(new_cookie) = self.refresh_cookie(&cookie, refresh).await {
                if self.is_cookie_valid(&new_cookie).await {
                    *self.access_token.lock().unwrap() = None;
                    return Ok((new_cookie, true));
                }
            }
        }
        let (Some(account), Some(password)) = (
            entry.account.as_ref().filter(|s| !s.trim().is_empty()),
            entry.password.as_ref().filter(|s| !s.trim().is_empty()),
        ) else {
            return Err(if cookie.trim().is_empty() {
                invalid("请先配置扫码登录或账号密码登录")
            } else {
                invalid("Cookie 已失效，请重新配置")
            });
        };
        match self.account_login(account, password).await? {
            AccountLoginOutcome::Success(new_cookie) => {
                *self.access_token.lock().unwrap() = None;
                Ok((new_cookie, true))
            }
            AccountLoginOutcome::NeedsSms(_) => {
                Err(invalid("自动登录需要短信验证，请到配置中心完成登录"))
            }
        }
    }

    // ---------- Cookie → sessionKey → accessToken（1.2） ----------

    /// `fetchAccessToken()`：同 Cookie 下内存复用；否则
    /// getUserBriefInfo 取 sessionKey → MD5 签名换 accessToken。
    pub async fn get_access_token(&self, cookie: &str) -> Result<String> {
        if let Some((cached_cookie, token)) = self.access_token.lock().unwrap().clone() {
            if cached_cookie == cookie && !token.is_empty() {
                return Ok(token);
            }
        }
        let session_key = self
            .get_session_key(cookie)
            .await?
            .ok_or_else(|| invalid("189 sessionKey 获取失败，请重新配置 Cookie"))?;
        let ts = now_ms();
        let sig = md5_hex(&format!(
            "AppKey={APP_KEY}&Timestamp={ts}&sessionKey={session_key}"
        ));
        let url = format!(
            "https://api.cloud.189.cn/open/oauth2/getAccessTokenBySsKey.action?sessionKey={}",
            url_encode(&session_key)
        );
        let rsp = self
            .rs_headers(self.client.get(&url), cookie)
            .header("Signature", sig)
            .header("Timestamp", ts.to_string())
            .header("AppKey", APP_KEY)
            .header("Sign-Type", "1")
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("189 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let text = rsp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| invalid(format!("189 换 accessToken 返回无效 JSON：{}", truncate_error(&text))))?;
        let token = v
            .get("accessToken")
            .or_else(|| v.pointer("/data/accessToken"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                let msg = v
                    .get("message")
                    .or_else(|| v.get("res_message"))
                    .and_then(Value::as_str)
                    .unwrap_or("189 accessToken 获取失败");
                invalid(msg.to_string())
            })?
            .to_string();
        *self.access_token.lock().unwrap() = Some((cookie.to_string(), token.clone()));
        Ok(token)
    }

    // ---------- 分享链解析（1.3） ----------

    /// 分享链直解析：shareInfo（匿名）→ 列目录找首个可播文件 →
    /// loadOriginal 取直链。无 Cookie 时 loadOriginal 跑不了，返回
    /// Err，调用方回落到猫源 push 站 / 应用内浏览器。
    pub async fn resolve_share(&self, share_url: &str, cookie: &str) -> Result<ResolvedPlay> {
        let started = std::time::Instant::now();
        let (share_id, pass_code) = parse_share_url(share_url)
            .ok_or_else(|| invalid("不是天翼云盘分享链"))?;
        let info = self.share_info(&share_id, &pass_code).await?;
        let file_id = info
            .get("fileId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .or_else(|| {
                info.get("fileId")
                    .and_then(Value::as_i64)
                    .map(|n| n.to_string())
            })
            .ok_or_else(|| invalid("189 分享信息缺 fileId"))?;
        let share_id = info
            .get("shareId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| share_id.clone());
        let is_folder = info
            .get("isFolder")
            .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n == 1)))
            .unwrap_or(false)
            || info
                .get("fileType")
                .and_then(Value::as_str)
                .map(|s| s == "folder")
                .unwrap_or(false);
        let file_name = info
            .get("fileName")
            .or_else(|| info.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let target_file_id = if !is_folder && is_video_name(&file_name) {
            file_id.clone()
        } else {
            self.collect_first_playable(&share_id, &pass_code, &file_id, &info, 0, started)
                .await?
                .ok_or_else(|| invalid("189 分享里没有可播文件"))?
        };
        let url = self
            .load_original(&share_id, &target_file_id, cookie)
            .await?;
        let headers = json!({ "User-Agent": PAN189_UA });
        Ok(ResolvedPlay {
            play_url: None,
            download_url: Some(url),
            headers,
        })
    }

    /// `shareInfo`：`getShareInfoByCodeV2.action`，匿名（只用 browser-id +
    /// Referer），有访问码时加 `Cookie: share_<id>=<码>`。
    async fn share_info(&self, share_id: &str, pass_code: &str) -> Result<Value> {
        let share_code = if pass_code.is_empty() {
            share_id.to_string()
        } else {
            format!("{share_id}（访问码：{pass_code}）")
        };
        let url = format!(
            "https://cloud.189.cn/api/open/share/getShareInfoByCodeV2.action?noCache={}&shareCode={}",
            random_u32(),
            url_encode(&share_code)
        );
        let rsp = self
            .share_headers(self.client.get(&url), &share_code, share_id, pass_code)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("189 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let text = rsp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| invalid(format!("189 分享信息返回无效 JSON：{}", truncate_error(&text))))?;
        let code = v
            .get("res_code")
            .or_else(|| v.get("code"))
            .and_then(|x| x.as_str().map(|s| s.to_string()).or_else(|| x.as_i64().map(|n| n.to_string())))
            .unwrap_or_default();
        if !(code.is_empty() || code == "0" || code == "200") {
            let msg = v
                .get("res_message")
                .or_else(|| v.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("");
            return Err(map_share_error(&code, msg));
        }
        // 读字段：取 fileId||shareId 的那层，否则 data || file。
        let layer = if v.get("fileId").is_some() || v.get("shareId").is_some() {
            v.clone()
        } else if let Some(d) = v.get("data").filter(|d| d.is_object()) {
            d.clone()
        } else if let Some(f) = v.get("file").filter(|f| f.is_object()) {
            f.clone()
        } else {
            v.clone()
        };
        Ok(layer)
    }

    /// 递归列分享目录，找第一个可播文件。
    async fn collect_first_playable(
        &self,
        share_id: &str,
        pass_code: &str,
        dir_file_id: &str,
        info: &Value,
        depth: u32,
        started: std::time::Instant,
    ) -> Result<Option<String>> {
        if depth > LIST_MAX_DEPTH || started.elapsed() > RESOLVE_TIMEOUT {
            return Ok(None);
        }
        let share_mode = info
            .get("shareMode")
            .or_else(|| info.get("shareModeStr"))
            .and_then(|v| v.as_str().map(|s| s.to_string()).or_else(|| v.as_i64().map(|n| n.to_string())))
            .unwrap_or_default();
        for page in 1..=LIST_MAX_PAGE {
            let url = format!(
                "https://cloud.189.cn/api/open/share/listShareDir.action?noCache={}&pageNum={}&pageSize={}&fileId={}&shareDirFileId={}&isFolder={}&shareId={}&shareMode={}&iconOption=5&orderBy=filename&descending=false&accessCode={}",
                random_u32(),
                page,
                LIST_PAGE_SIZE,
                url_encode(dir_file_id),
                url_encode(dir_file_id),
                depth == 0,
                url_encode(share_id),
                url_encode(&share_mode),
                url_encode(pass_code),
            );
            let share_code = if pass_code.is_empty() {
                share_id.to_string()
            } else {
                format!("{share_id}（访问码：{pass_code}）")
            };
            let rsp = self
                .share_headers(self.client.get(&url), &share_code, share_id, pass_code)
                .timeout(API_TIMEOUT)
                .send()
                .await
                .map_err(|e| {
                    if e.is_timeout() {
                        PluginError::timeout()
                    } else {
                        invalid(format!("189 请求失败：{}", truncate_error(&e.to_string())))
                    }
                })?;
            let text = rsp.text().await.unwrap_or_default();
            let v: Value = serde_json::from_str(&text)
                .map_err(|_| invalid(format!("189 分享目录返回无效 JSON：{}", truncate_error(&text))))?;
            let ao = v
                .get("fileListAO")
                .or_else(|| v.pointer("/data/fileListAO"))
                .or_else(|| v.get("fileList"))
                .or_else(|| v.pointer("/data/fileList"))
                .cloned()
                .unwrap_or(json!({}));
            let files = ao
                .get("fileList")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let folders = ao
                .get("folderList")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for f in &files {
                let name = f
                    .get("name")
                    .or_else(|| f.get("fileName"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if is_video_name(name) {
                    let fid = f
                        .get("id")
                        .or_else(|| f.get("fileId"))
                        .and_then(|x| x.as_str().map(|s| s.to_string()).or_else(|| x.as_i64().map(|n| n.to_string())))
                        .unwrap_or_default();
                    if !fid.is_empty() {
                        return Ok(Some(fid));
                    }
                }
            }
            for folder in &folders {
                let fid = folder
                    .get("id")
                    .or_else(|| folder.get("fileId"))
                    .and_then(|x| x.as_str().map(|s| s.to_string()).or_else(|| x.as_i64().map(|n| n.to_string())))
                    .unwrap_or_default();
                if fid.is_empty() {
                    continue;
                }
                if let Some(found) = Box::pin(self.collect_first_playable(
                    share_id,
                    pass_code,
                    &fid,
                    info,
                    depth + 1,
                    started,
                ))
                .await?
                {
                    return Ok(Some(found));
                }
            }
            if (files.len() + folders.len()) as u32 <= LIST_PAGE_SIZE {
                break;
            }
        }
        Ok(None)
    }

    /// `loadOriginal`：accessToken → MD5 签名 → getFileDownloadUrl →
    /// 再跟一次重定向取 location 做最终 URL。
    async fn load_original(&self, share_id: &str, file_id: &str, cookie: &str) -> Result<String> {
        let access_token = self.get_access_token(cookie).await?;
        let ts = now_ms();
        let sig = md5_hex(&format!(
            "AccessToken={access_token}&Timestamp={ts}&dt=1&fileId={file_id}&shareId={share_id}"
        ));
        let url = format!(
            "https://api.cloud.189.cn/open/file/getFileDownloadUrl.action?fileId={}&dt=1&shareId={}",
            url_encode(file_id),
            url_encode(share_id)
        );
        let rsp = self
            .rs_headers(self.client.get(&url), cookie)
            .header("Signature", sig)
            .header("Timestamp", ts.to_string())
            .header("Sign-Type", "1")
            .header("accessToken", &access_token)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("189 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let text = rsp.text().await.unwrap_or_default();
        let mut download_url = extract_file_download_url(&text)
            .ok_or_else(|| invalid("189 取播放地址失败（回包无 fileDownloadUrl）"))?;
        download_url = download_url.replace("amp;", "");
        // 再 GET 一次取响应头 location 做最终 URL（拿不到就用原地址）。
        if let Ok(rsp2) = self
            .client
            .get(&download_url)
            .header("User-Agent", PAN189_UA)
            .timeout(API_TIMEOUT)
            .send()
            .await
        {
            if let Some(loc) = rsp2
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
            {
                download_url = resolve_url(&download_url, &loc);
            }
        }
        Ok(download_url)
    }
}

/// 解析 189 分享链：shareId + 访问码。
/// 识别：`https?://(cloud.189.cn|content.21cn.com)/`。shareId 从
/// `cloud.189.cn/t/<码>` 取，否则 `?code=` / `?shareCode=`；访问码从
/// `(?:访问码|提取码|pwd|accessCode)[:：=\s]*([A-Za-z0-9]+)` 取。
fn parse_share_url(share_url: &str) -> Option<(String, String)> {
    let decoded = percent_decode(share_url);
    let re_host = regex::Regex::new(r"(?i)https?://(?:cloud\.189\.cn|content\.21cn\.com)/").ok()?;
    if !re_host.is_match(&decoded) {
        return None;
    }
    let re_t = regex::Regex::new(r"cloud\.189\.cn/t/([A-Za-z0-9]+)").ok()?;
    let share_id = re_t
        .captures(&decoded)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .or_else(|| {
            query_param(&decoded, "code").or_else(|| query_param(&decoded, "shareCode"))
        })?;
    let re_pwd =
        regex::Regex::new(r"(?:访问码|提取码|pwd|accessCode)[:：=\s]*([A-Za-z0-9]+)").ok()?;
    let pass_code = re_pwd
        .captures(&decoded)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    Some((share_id, pass_code))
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

/// 从 URL query 取参数（已做过 percent_decode 的串上用）。
fn query_param(url: &str, name: &str) -> Option<String> {
    let q = url.split('?').nth(1)?;
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == name {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// 分享错误映射 `Ks0()`。
fn map_share_error(code: &str, msg: &str) -> PluginError {
    let msg = if msg.is_empty() { "189 分享解析失败" } else { msg };
    match code {
        "ShareInfoNotFound" | "-1" | "ShareNotFound" => {
            invalid("189 分享链接失效或已取消")
        }
        "AccessCodeError" | "InvalidAccessCode" | "SharePwdError" => {
            invalid("189 访问码错误或缺失")
        }
        "InvalidSessionKey" | "InvalidAccessToken" | "401" => {
            invalid("189 Cookie 失效，请重新配置")
        }
        _ => invalid(msg.to_string()),
    }
}

/// 从 getFileDownloadUrl 回包取 fileDownloadUrl：先按 JSON 读，
//  再按 `<fileDownloadUrl>...</fileDownloadUrl>` 正则抠（字符串化数据）。
fn extract_file_download_url(text: &str) -> Option<String> {
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        if let Some(u) = v
            .get("fileDownloadUrl")
            .or_else(|| v.pointer("/data/fileDownloadUrl"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Some(u.to_string());
        }
    }
    let re = regex::Regex::new(r"<fileDownloadUrl>([^<]+)</fileDownloadUrl>").ok()?;
    re.captures(text)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

/// 是否视频文件名（后缀表，不区分大小写）。
fn is_video_name(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    PLAYABLE_EXTS.contains(&ext.as_str())
}

/// RSA 加密（`MH()`）：公钥不足 `BEGIN PUBLIC KEY` 时按 64 字符折行补
/// PEM 头尾；`publicEncrypt({padding: RSA_PKCS1_PADDING})`，输出 hex。
/// rsa 0.10 的高层 `encrypt` 要 `TryCryptoRng`，`ThreadRng` 不满足，
/// 这里手工做 PKCS#1 v1.5 填充（`0x00 || 0x02 || PS(随机非零) || 0x00 || M`）
/// 再走 hazmat 裸模幂，与 115 的做法一致。
fn rsa_encrypt_hex(pub_key: &str, plaintext: &str) -> Result<String> {
    use crypto_bigint::BoxedUint;
    use rsa::{hazmat::rsa_encrypt, PublicKey};
    use rsa::traits::PublicKeyParts as _;
    let pem = wrap_pem(pub_key);
    let key = {
        use rsa::pkcs8::DecodePublicKey;
        PublicKey::from_public_key_pem(&pem)
            .or_else(|_| {
                use rsa::pkcs1::DecodeRsaPublicKey;
                PublicKey::from_pkcs1_pem(&pem)
            })
            .map_err(|_| invalid("189 RSA 公钥解析失败"))?
    };
    let k = key.size();
    let msg = plaintext.as_bytes();
    if msg.len() + 11 > k {
        return Err(invalid("189 RSA 明文过长"));
    }
    let ps_len = k - msg.len() - 3;
    let mut em = vec![0u8; k];
    em[1] = 0x02;
    use rand::Rng;
    let mut rng = rand::thread_rng();
    let mut i = 2;
    while i < 2 + ps_len {
        let b: u8 = rng.gen();
        if b != 0 {
            em[i] = b;
            i += 1;
        }
    }
    em[2 + ps_len] = 0x00;
    em[3 + ps_len..].copy_from_slice(msg);
    let m = BoxedUint::from_be_slice(&em, (k * 8) as u32)
        .map_err(|_| invalid("189 RSA 明文无效"))?;
    let c = rsa_encrypt(&key, &m).map_err(|_| invalid("189 RSA 加密失败"))?;
    let mut bytes = c.to_be_bytes().into_vec();
    // 左补零到 k 字节。
    if bytes.len() < k {
        let mut padded = vec![0u8; k - bytes.len()];
        padded.append(&mut bytes);
        bytes = padded;
    }
    Ok(hex_encode(&bytes))
}

/// 公钥补 PEM 头尾（64 字符折行）。
fn wrap_pem(pub_key: &str) -> String {
    let compact: String = pub_key
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if compact.contains("BEGINPUBLICKEY") || compact.contains("BEGINRSAPUBLICKEY") {
        return pub_key.to_string();
    }
    let mut out = String::from("-----BEGIN PUBLIC KEY-----\n");
    for chunk in compact.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push('\n');
    }
    out.push_str("-----END PUBLIC KEY-----");
    out
}

fn random_hex(n_bytes: usize) -> String {
    let mut bytes = vec![0u8; n_bytes];
    use rand::RngCore;
    rand::thread_rng().fill_bytes(&mut bytes);
    hex_encode(&bytes)
}

fn random_u32() -> u32 {
    rand::random::<u32>()
}

/// 把 `new_cookie` 的项合并进 `cookie`（同名覆盖，保留其余项）。
fn merge_cookie(cookie: &str, new_cookie: &str) -> String {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for part in cookie.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((k, v)) = part.split_once('=') {
            pairs.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    for part in new_cookie.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((k, v)) = part.split_once('=') {
            let k = k.trim().to_string();
            let v = v.trim().to_string();
            if let Some(slot) = pairs.iter_mut().find(|(ek, _)| *ek == k) {
                slot.1 = v;
            } else {
                pairs.push((k, v));
            }
        }
    }
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// 从 Cookie 串取某项的值。
fn cookie_value(cookie: &str, name: &str) -> Option<String> {
    for part in cookie.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            if k.trim() == name {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// 设置 Cookie 串里某项的值（不存在则追加）。
fn set_cookie_value(cookie: &str, name: &str, value: &str) -> String {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut found = false;
    for part in cookie.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((k, v)) = part.split_once('=') {
            let k = k.trim().to_string();
            if k == name {
                pairs.push((k, value.to_string()));
                found = true;
            } else {
                pairs.push((k, v.trim().to_string()));
            }
        }
    }
    if !found {
        pairs.push((name.to_string(), value.to_string()));
    }
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// 相对 Location 解析成绝对 URL。
fn resolve_url(base: &str, loc: &str) -> String {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    if let Ok(base_url) = url::Url::parse(base) {
        if let Ok(joined) = base_url.join(loc) {
            return joined.to_string();
        }
    }
    loc.to_string()
}

fn url_encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// 二维码内容渲染成 SVG data URL（与夸克/UC/百度/115 的做法相同）。
fn qr_svg_data_url(content: &str) -> Result<String> {
    use qrcode::QrCode;
    let code = QrCode::new(content.as_bytes())
        .map_err(|e| invalid(format!("生成二维码失败：{e}")))?;
    let svg = code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(240, 240)
        .dark_color(qrcode::render::svg::Color("#000000"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build();
    use base64::Engine;
    Ok(format!(
        "data:image/svg+xml;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(svg.as_bytes())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_share_url_cases() {
        let (id, code) = parse_share_url("https://cloud.189.cn/t/abc123").unwrap();
        assert_eq!(id, "abc123");
        assert_eq!(code, "");
        let (id, code) =
            parse_share_url("https://cloud.189.cn/t/abc123?pwd=xy12").unwrap();
        assert_eq!(id, "abc123");
        assert_eq!(code, "xy12");
        let (id, code) =
            parse_share_url("https://cloud.189.cn/web/share?code=zz99&accessCode=ab12").unwrap();
        assert_eq!(id, "zz99");
        assert_eq!(code, "ab12");
        assert!(parse_share_url("https://pan.quark.cn/s/abc").is_none());
        assert!(parse_share_url("https://cloud.189.cn/t/").is_none());
    }

    #[test]
    fn format_date_cases() {
        // 2026-11-30 09:36:00.123 UTC → 注意日期与时间之间没有空格。
        assert_eq!(format_date(1796031360123), "2026-11-3009:36:00.123");
        assert_eq!(format_date(0), "1970-01-0100:00:00.000");
    }

    #[test]
    fn md5_hex_cases() {
        // 已知向量：MD5("") = d41d8cd98f00b204e9800998ecf8427e
        assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
        let sig = md5_hex("AppKey=600100422&Timestamp=1&sessionKey=x");
        assert_eq!(sig.len(), 32);
        assert!(sig.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn cookie_merge_cases() {
        assert_eq!(
            merge_cookie("a=1; b=2", "b=3; c=4"),
            "a=1; b=3; c=4"
        );
        assert_eq!(cookie_value("a=1; JSESSIONID=xyz; b=2", "JSESSIONID"), Some("xyz".to_string()));
        assert_eq!(
            set_cookie_value("a=1; b=2", "b", "9"),
            "a=1; b=9"
        );
        assert_eq!(
            set_cookie_value("a=1", "JSESSIONID", "xyz"),
            "a=1; JSESSIONID=xyz"
        );
    }

    #[test]
    fn extract_download_url_cases() {
        let j = r#"{"fileDownloadUrl":"https://dl.example.com/a.mp4"}"#;
        assert_eq!(
            extract_file_download_url(j).as_deref(),
            Some("https://dl.example.com/a.mp4")
        );
        let x = "<fileDownloadUrl>https://dl.example.com/b.mp4</fileDownloadUrl>";
        assert_eq!(
            extract_file_download_url(x).as_deref(),
            Some("https://dl.example.com/b.mp4")
        );
        assert!(extract_file_download_url("{}").is_none());
    }

    #[test]
    fn video_name_cases() {
        assert!(is_video_name("movie.MKV"));
        assert!(is_video_name("a.iso"));
        assert!(!is_video_name("doc.pdf"));
        assert!(!is_video_name("dir"));
    }

    #[test]
    fn wrap_pem_cases() {
        let raw = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA";
        let pem = wrap_pem(raw);
        assert!(pem.starts_with("-----BEGIN PUBLIC KEY-----\n"));
        assert!(pem.contains(raw));
        assert!(pem.ends_with("-----END PUBLIC KEY-----"));
        let already = "-----BEGIN PUBLIC KEY-----\nABCD\n-----END PUBLIC KEY-----";
        assert_eq!(wrap_pem(already), already);
    }
}
