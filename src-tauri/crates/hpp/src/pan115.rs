//! 115 网盘客户端（WebHome 网盘，宿主侧实现，不走猫源）。
//!
//! 依据 `docs/research/webhome-pan-drives-research.md` §三 1.1–1.3
//!（牛二 bundle 的 115 客户端类）。登录是标准三段式扫码
//!（取参 → 查状态 → 换 Cookie），分享解析**不需要转存**（列目录 →
//! downurl 取直链）。最难的是 downurl 的请求/响应要过 RSA-1024 加解密，
//! 见 `pan115_crypto.rs`（`NH` / `OH` 已用 Node 跑 bundle 原函数逐项
//! 核对，`NH` 全量单测通过；`OH` 没有真实服务端回包，尚未验过全程）。
//!
//! 115 独有的坑（研究文档 §三 1.3）：
//! - Cookie 只有 UID/CID/SEID/KID 四项，没有刷新接口，过期只能重扫。
//! - 扫码在牛二前端是手动确认（点“扫码后点我”才调一次 poll），HGhub
//!   前端照夸克/UC 的做法每 1500 ms 自动轮询。
//! - 列目录（`115cdn.com`，带 Referer/Origin）与取直链（`proapi.115.com`，
//!   不带 Referer/Origin）的请求头不一样；直链响应 `set-cookie` 的第一项
//!   要截断后追加进播放 Cookie。
//! - 换 Cookie 的接口形态（`passportapi.115.com/app/1.0/alipaymini/1.0/login/qrcode/`，
//!   表单 `account=<uid>&app=web`）按研究文档的表抄录，尚未实测；若真机
//!   扫码后换不到 Cookie，优先核对这一步。

use crate::pan115_crypto::{nh_encrypt, oh_decrypt};
use crate::{PluginError, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 115 浏览器 UA（全流程统一，必须照抄，带 `115Browser/26.0.7.2` 后缀）。
pub const PAN115_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/111.0.0.0 Safari/537.36 115Browser/26.0.7.2";
/// 登录流程的 Referer / Origin。
const LOGIN_REFERER: &str = "https://cdnassets.115.com/";
/// 分享列目录 / 播放的 Referer / Origin。
const SHARE_REFERER: &str = "https://115.com";

const API_TIMEOUT: Duration = Duration::from_secs(15);
/// 扫码登录任务有效期（5 分钟，牛二服务端 `C0t = 300s`）。
const LOGIN_TASK_TTL: Duration = Duration::from_secs(300);
/// 解析整体超时（35 秒）。
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(35);
/// 分享列目录每页条数。
const LIST_PAGE_SIZE: u32 = 40;
/// 分享列目录最多翻页数。
const LIST_MAX_PAGE: u32 = 50;
/// 分享列目录最大递归深度。
const LIST_MAX_DEPTH: u32 = 3;

/// 可播放的扩展名（研究文档 §三 1.2 的 `XDt` 表）。
const PLAYABLE_EXTS: &[&str] = &[
    "mp4", "webm", "avi", "wmv", "flv", "mov", "mkv", "mpeg", "mpg", "3gp", "ts", "m2ts",
    "mp3", "wav", "aac", "flac", "m4a", "iso",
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

/// 扫码登录任务（内存里，`taskId` → 任务）。
#[derive(Clone)]
struct LoginTask {
    uid: String,
    time: String,
    sign: String,
    created_at: Instant,
}

#[derive(Default)]
pub struct Pan115Login {
    tasks: Mutex<HashMap<String, LoginTask>>,
}

/// 轮询返回的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginPoll {
    Waiting,
    Expired,
    Error,
    Success,
}

impl LoginPoll {
    pub fn as_str(&self) -> &'static str {
        match self {
            LoginPoll::Waiting => "waiting",
            LoginPoll::Expired => "expired",
            LoginPoll::Error => "error",
            LoginPoll::Success => "success",
        }
    }
}

/// 分享解析结果（115 只给原画直链，不转码）。
pub struct ResolvedPlay {
    /// 转码地址（115 没有转码，恒为 None）。
    pub play_url: Option<String>,
    /// 原文件下载地址（原画直链）。
    pub download_url: Option<String>,
    /// 随播放地址带的请求头（UA + Referer/Origin + Cookie）。
    pub headers: Value,
}

pub struct Pan115Client {
    client: wreq::Client,
}

impl Pan115Client {
    pub fn new() -> Result<Self> {
        let client = wreq::Client::builder()
            .no_proxy()
            .build()
            .map_err(|e| invalid(format!("115 客户端创建失败：{e}")))?;
        Ok(Self { client })
    }

    /// 登录流程通用头：115Browser UA + Referer。
    fn login_headers(&self, req: wreq::RequestBuilder) -> wreq::RequestBuilder {
        req.header("User-Agent", PAN115_UA)
            .header("Referer", LOGIN_REFERER)
    }

    /// 分享流程通用头：115Browser UA + Referer/Origin + Cookie。
    fn share_headers(
        &self,
        req: wreq::RequestBuilder,
        cookie: &str,
    ) -> wreq::RequestBuilder {
        req.header("User-Agent", PAN115_UA)
            .header("Referer", SHARE_REFERER)
            .header("Origin", SHARE_REFERER)
            .header("Cookie", cookie)
    }

    async fn get_json(&self, url: &str, cookie: Option<&str>, share: bool) -> Result<Value> {
        let mut req = self.client.get(url);
        req = if share {
            self.share_headers(req, cookie.unwrap_or_default())
        } else {
            let mut r = self.login_headers(req);
            if let Some(c) = cookie {
                r = r.header("Cookie", c);
            }
            r
        };
        let rsp = req
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("115 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let text = rsp.text().await.unwrap_or_default();
        serde_json::from_str(&text)
            .map_err(|_| invalid(format!("115 返回无效 JSON：{}", truncate_error(&text))))
    }

    /// POST 表单，返回 `(JSON 本体, set-cookie 头列表)`。
    async fn post_form_raw(
        &self,
        url: &str,
        form: &[(&str, String)],
        cookie: Option<&str>,
        share: bool,
    ) -> Result<(Value, Vec<String>)> {
        // 注意：Serializer::finish 是 &mut self，不消费 ser；ser 必须在
        // 块里结束（先于 .send().await 被 drop），否则 Serializer 内含的
        // `&dyn Fn(&str) -> Cow<[u8]>`（非 Sync）会让整个 async future
        // 变成非 Send，Tauri 的 #[tauri::command] 编译失败（E0277，
        // v0.0.164 CI 首轮就是这么挂的）。
        let body = {
            let mut ser = url::form_urlencoded::Serializer::new(String::new());
            for (k, v) in form {
                ser.append_pair(k, v);
            }
            ser.finish()
        };
        let mut req = self.client.post(url);
        req = if share {
            // 取直链：UA + Cookie，不带 Referer/Origin。
            req.header("User-Agent", PAN115_UA)
                .header("Cookie", cookie.unwrap_or_default())
        } else {
            self.login_headers(req)
                .header("Origin", LOGIN_REFERER)
        };
        let rsp = req
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("115 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let set_cookies: Vec<String> = rsp
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok().map(|s| s.to_string()))
            .collect();
        let text = rsp.text().await.unwrap_or_default();
        let v = serde_json::from_str(&text)
            .map_err(|_| invalid(format!("115 返回无效 JSON：{}", truncate_error(&text))))?;
        Ok((v, set_cookies))
    }

    // ---------- 扫码登录 ----------

    /// 第 1 步：取二维码参数。返回 `(task_id, qr_content, qr_image)`。
    pub async fn start_login(&self, login: &Pan115Login) -> Result<(String, String, String)> {
        let url = "https://qrcodeapi.115.com/api/1.0/alipaymini/1.0/token/";
        let v = self.get_json(url, None, false).await?;
        let data = v.get("data").ok_or_else(|| {
            invalid(format!(
                "115 二维码参数获取失败（服务端返回：{}）",
                truncate_error(&v.to_string())
            ))
        })?;
        let uid = data
            .get("uid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("115 二维码参数获取失败（缺 uid）"))?;
        let time = data
            .get("time")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("115 二维码参数获取失败（缺 time）"))?;
        let sign = data
            .get("sign")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("115 二维码参数获取失败（缺 sign）"))?;
        let qrcode = data
            .get("qrcode")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("115 二维码参数获取失败（缺 qrcode）"))?;
        let qr_image = qr_svg_data_url(qrcode)?;
        let task_id = uuid::Uuid::new_v4().to_string();
        login.tasks.lock().unwrap().insert(
            task_id.clone(),
            LoginTask {
                uid: uid.to_string(),
                time: time.to_string(),
                sign: sign.to_string(),
                created_at: Instant::now(),
            },
        );
        Ok((task_id, qrcode.to_string(), qr_image))
    }

    /// 第 2 步：轮询一次扫码状态。成功时返回 `(Success, Some(cookie))`。
    pub async fn poll_login(
        &self,
        login: &Pan115Login,
        task_id: &str,
    ) -> Result<(LoginPoll, Option<String>)> {
        let task = {
            let mut tasks = login.tasks.lock().unwrap();
            match tasks.get(task_id) {
                Some(t) if t.created_at.elapsed() <= LOGIN_TASK_TTL => t.clone(),
                Some(_) => {
                    tasks.remove(task_id);
                    return Ok((LoginPoll::Expired, None));
                }
                None => return Ok((LoginPoll::Error, None)),
            }
        };
        let url = format!(
            "https://qrcodeapi.115.com/get/status/?uid={}&time={}&sign={}&_={}.112",
            url_encode(&task.uid),
            url_encode(&task.time),
            url_encode(&task.sign),
            now_secs()
        );
        let v = self.get_json(&url, None, false).await?;
        // 成功判定：data.version 存在且 data.msg 不存在/为空。
        let data = v.get("data");
        let version_ok = data
            .and_then(|d| d.get("version"))
            .is_some_and(|v| !v.is_null());
        let msg = data
            .and_then(|d| d.get("msg"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !version_ok || !msg.is_empty() {
            return Ok((LoginPoll::Waiting, None));
        }
        let cookie = self.exchange_cookie(&task).await?;
        login.tasks.lock().unwrap().remove(task_id);
        Ok((LoginPoll::Success, Some(cookie)))
    }

    /// 第 3 步：换 Cookie。表单 `account=<uid>&app=web`。
    async fn exchange_cookie(&self, task: &LoginTask) -> Result<String> {
        let url = "https://passportapi.115.com/app/1.0/alipaymini/1.0/login/qrcode/";
        let (v, _) = self
            .post_form_raw(
                url,
                &[("account", task.uid.clone()), ("app", "web".to_string())],
                None,
                false,
            )
            .await?;
        let cookie = v.pointer("/data/cookie").ok_or_else(|| {
            let message = v
                .pointer("/data/message")
                .and_then(Value::as_str)
                .unwrap_or("-");
            invalid(format!("115 登录换取 Cookie 失败（{message}）"))
        })?;
        let mut parts: Vec<String> = Vec::new();
        for key in ["UID", "CID", "SEID", "KID"] {
            if let Some(val) = cookie.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                parts.push(format!("{key}={val}"));
            }
        }
        if parts.is_empty() {
            return Err(invalid("115 登录换取 Cookie 失败（四项全空）"));
        }
        Ok(parts.join(";"))
    }

    pub fn cancel_login(&self, login: &Pan115Login, task_id: &str) {
        login.tasks.lock().unwrap().remove(task_id);
    }

    /// 校验 Cookie：调 `files`（`aid=1&cid=0`），看本体 `state` 是否为真。
    pub async fn check_cookie(&self, cookie: &str) -> bool {
        if cookie.trim().is_empty() {
            return false;
        }
        let url = "https://webapi.115.com/files?aid=1&cid=0&o=user_ptime&asc=0&offset=0&show_dir=1&limit=40&code=&scid=&snap=0&natsort=1&record_open_time=1&count_folders=1&type=&source=&format=json&star=&is_share=&suffix=&custom_order=&fc_mix=&is_q=";
        match self.get_json(url, Some(cookie), true).await {
            Ok(v) => v.get("state").and_then(Value::as_bool).unwrap_or(false),
            Err(_) => false,
        }
    }

    // ---------- 分享链解析（不转存） ----------

    /// 分享链直解析：列目录 → 首个可播文件 → downurl 取直链。
    /// 返回 None 时调用方回落到猫源 push 站 / 应用内浏览器。
    pub async fn resolve_share(
        &self,
        share_url: &str,
        cookie: &str,
    ) -> Result<ResolvedPlay> {
        let started = Instant::now();
        let (share_code, receive_code) = parse_share_url(share_url)
            .ok_or_else(|| invalid("不是 115 分享链"))?;
        let first = self
            .collect_first_playable(&share_code, &receive_code, "0", cookie, 0, started)
            .await?
            .ok_or_else(|| invalid("115 分享里没有可播文件"))?;
        let file_id = first
            .get("fid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("115 分享文件缺 fid"))?;
        let (url, play_cookie) = self
            .downurl(&share_code, &receive_code, file_id, cookie)
            .await?;
        let headers = json!({
            "User-Agent": PAN115_UA,
            "Referer": SHARE_REFERER,
            "Origin": SHARE_REFERER,
            "Cookie": play_cookie,
        });
        Ok(ResolvedPlay {
            play_url: None,
            download_url: Some(url),
            headers,
        })
    }

    /// 递归列分享目录，找第一个可播文件（视频/音频扩展名）。
    async fn collect_first_playable(
        &self,
        share_code: &str,
        receive_code: &str,
        cid: &str,
        cookie: &str,
        depth: u32,
        started: Instant,
    ) -> Result<Option<Value>> {
        if depth > LIST_MAX_DEPTH || started.elapsed() > RESOLVE_TIMEOUT {
            return Ok(None);
        }
        for page in 0..LIST_MAX_PAGE {
            let offset = page * LIST_PAGE_SIZE;
            let url = format!(
                "https://115cdn.com/webapi/share/snap?share_code={}&receive_code={}&cid={}&offset={}&limit={}&asc=1&o=file_name",
                url_encode(share_code),
                url_encode(receive_code),
                url_encode(cid),
                offset,
                LIST_PAGE_SIZE
            );
            let v = self.get_json(&url, Some(cookie), true).await?;
            if !v.get("state").and_then(Value::as_bool).unwrap_or(false) {
                let msg = v
                    .get("error")
                    .or_else(|| v.get("msg"))
                    .and_then(Value::as_str)
                    .unwrap_or("115 分享列目录失败");
                return Err(invalid(msg.to_string()));
            }
            let list = v
                .pointer("/data/list")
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
                // 有 cid 的是文件夹，按 cid 递归。
                if let Some(sub_cid) = item.get("cid").and_then(Value::as_str) {
                    if item.get("fid").is_none() {
                        if let Some(found) = Box::pin(self.collect_first_playable(
                            share_code,
                            receive_code,
                            sub_cid,
                            cookie,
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
            if (list.len() as u32) < LIST_PAGE_SIZE {
                break;
            }
        }
        Ok(None)
    }

    /// 取分享文件直链：`data=NH(JSON)` → 回包 `data` 经 `OH` 解密 → 取 url。
    /// 返回 `(直链, 播放用 Cookie)`：播放 Cookie = 登录 Cookie + 直链响应
    /// `set-cookie` 第一项（按 `;` 截断后追加）。
    async fn downurl(
        &self,
        share_code: &str,
        receive_code: &str,
        file_id: &str,
        cookie: &str,
    ) -> Result<(String, String)> {
        let plain = serde_json::to_string(&json!({
            "share_code": share_code,
            "receive_code": receive_code,
            "file_id": file_id,
        }))
        .map_err(|_| invalid("115 downurl 请求体序列化失败"))?;
        let encrypted = nh_encrypt(&plain)?;
        let url = format!(
            "https://proapi.115.com/app/share/downurl?t={}",
            now_secs()
        );
        let (v, set_cookies) = self
            .post_form_raw(&url, &[("data", encrypted)], Some(cookie), true)
            .await?;
        if !v.get("state").and_then(Value::as_bool).unwrap_or(false) {
            let msg = v
                .get("error")
                .or_else(|| v.get("msg"))
                .and_then(Value::as_str)
                .unwrap_or("115 取直链失败");
            return Err(invalid(msg.to_string()));
        }
        let enc = v
            .get("data")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("115 取直链失败（回包无 data）"))?;
        let dec = oh_decrypt(enc)?;
        let parsed: Value = serde_json::from_str(&dec)
            .map_err(|_| invalid(format!("115 直链解密后不是 JSON：{}", truncate_error(&dec))))?;
        let play_url = extract_play_url(&parsed)
            .ok_or_else(|| invalid("115 播放地址为空"))?;
        // 播放 Cookie：登录 Cookie + 直链响应 set-cookie 第一项（截断到第一个 `;`）。
        let mut play_cookie = cookie.to_string();
        if let Some(first) = set_cookies.first() {
            let first_part = first.split(';').next().unwrap_or("").trim();
            if !first_part.is_empty() {
                play_cookie.push(';');
                play_cookie.push_str(first_part);
            }
        }
        Ok((play_url, play_cookie))
    }
}

/// 解析 115 分享链：分享码 + 提取码。
/// 分享码：`/s/<码>`；提取码：`?password=` / `?pwd=` / `?passcode=` / `?receive_code=`。
fn parse_share_url(share_url: &str) -> Option<(String, String)> {
    // 只认 115 域名（115.com / 115cdn.com / 115vod.com / anxia.com）。
    let re_host =
        regex::Regex::new(r"(?i)https?://(?:[^/]+\.)?(?:115\.com|115cdn\.com|115vod\.com|anxia\.com)/").ok()?;
    if !re_host.is_match(share_url) {
        return None;
    }
    let re_code = regex::Regex::new(r"/s/([A-Za-z0-9_-]+)").ok()?;
    let code = re_code.captures(share_url)?.get(1)?.as_str().to_string();
    let re_pwd =
        regex::Regex::new(r"[?&#](?:password|pwd|passcode|receive_code)=([A-Za-z0-9]+)").ok()?;
    let pwd = re_pwd
        .captures(share_url)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    Some((code, pwd))
}

/// 是否可播：有 `fid`（是文件）且文件名是视频/音频扩展名。
fn is_playable(item: &Value) -> bool {
    if item.get("fid").is_none() {
        return false;
    }
    let name = item.get("n").and_then(Value::as_str).unwrap_or("");
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    PLAYABLE_EXTS.contains(&ext.as_str())
}

/// `ePt()`：按顺序取直链——① 对象本身的 `url` 是字符串；② `url.url`；
/// ③ 任意子对象的 `url.url`。
fn extract_play_url(v: &Value) -> Option<String> {
    if let Some(u) = v.get("url").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        return Some(u.to_string());
    }
    if let Some(u) = v
        .pointer("/url/url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(u.to_string());
    }
    if let Some(obj) = v.as_object() {
        for (_, sub) in obj {
            if let Some(u) = sub
                .get("url")
                .and_then(|x| x.get("url"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Some(u.to_string());
            }
            if let Some(u) = sub.get("url").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                return Some(u.to_string());
            }
        }
    }
    None
}

fn url_encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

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
    fn post_form_raw_future_is_send() {
        // 回归：v0.0.164 CI 因 Serializer 跨 await 导致 future 非 Send
        // （E0277），Tauri command 编译失败。只检查类型，不发请求、
        // 不轮询 future。
        fn assert_send<T: Send>(_: T) {}
        let client = Pan115Client::new().unwrap();
        let fut = client.post_form_raw("https://example.com", &[], None, false);
        assert_send(fut);
    }

    #[test]
    fn parse_share_url_cases() {
        let (code, pwd) = parse_share_url("https://115.com/s/sw123abc").unwrap();
        assert_eq!(code, "sw123abc");
        assert_eq!(pwd, "");
        let (code, pwd) =
            parse_share_url("https://115cdn.com/s/abc123?password=xyz9").unwrap();
        assert_eq!(code, "abc123");
        assert_eq!(pwd, "xyz9");
        let (code, pwd) =
            parse_share_url("https://115.com/s/abc123?pwd=ab12").unwrap();
        assert_eq!(code, "abc123");
        assert_eq!(pwd, "ab12");
        assert!(parse_share_url("https://pan.quark.cn/s/abc").is_none());
    }

    #[test]
    fn playable_detection() {
        assert!(is_playable(&json!({"fid": "1", "n": "movie.mp4"})));
        assert!(is_playable(&json!({"fid": "1", "n": "song.flac"})));
        assert!(!is_playable(&json!({"fid": "1", "n": "doc.pdf"})));
        assert!(!is_playable(&json!({"cid": "2", "n": "folder"})));
        assert!(!is_playable(&json!({"n": "movie.mp4"})));
    }

    #[test]
    fn extract_play_url_cases() {
        assert_eq!(
            extract_play_url(&json!({"url": "https://example.com/a.mp4"})),
            Some("https://example.com/a.mp4".to_string())
        );
        assert_eq!(
            extract_play_url(&json!({"url": {"url": "https://example.com/b.mp4"}})),
            Some("https://example.com/b.mp4".to_string())
        );
        assert_eq!(
            extract_play_url(&json!({"a": {"url": {"url": "https://example.com/c.mp4"}}})),
            Some("https://example.com/c.mp4".to_string())
        );
        assert_eq!(extract_play_url(&json!({"url": ""})), None);
    }
}
