//! 光雅网盘客户端（WebHome 网盘，宿主侧实现，不走猫源）。
//!
//! 依据研究文档 `docs/research/webhome-pan-drives-research.md` §四 3.1–3.4
//! （牛二 bundle 的光雅客户端，配置对象、认证类 `Zy`、播放类 `A7`、
//! 短信登录 `n9r/i9r`、扫码登录 `startGuangYa/pollGuangYa`，全部静态抠代码，
//! 未用真实请求验证——设备上以真实账号跑通之前都是“未验证”）。
//!
//! 登录两条路：OAuth2 device_code 扫码（最标准，只有 2 个接口），或
//! 短信 4 步（captcha 初始化 → 发码 → 校验 → 登录）。token 是一段 JSON
//! 字符串，存在 `webhome-pan-tokens.json` 的 guangya 项 `cookie` 字段
//! （字段名只是沿用，存的是 token JSON），Wexfnw 目录的 fileId 也回填
//! 进 token 的 `kaiser_folder` 字段。
//!
//! 分享解析与夸克同构（**必须转存**）：shareToken → 列表 → 转存到
//! Wexfnw → 等任务 → signedURL → 60 秒后删除转存件。播放地址优先极速，
//! 没有再用原画；播放头只有 UA + authorization，无 referer。
//!
//! 短信登录的中间态只存在进程内（10 分钟 TTL），配置中心重启/重进页面
//! 会丢——须在同一次会话内完成发码与输码。文件名黑名单 `b7()` 的规则
//! 未展开，这里不做黑名单过滤。

use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::error::{PluginError, Result};

fn invalid(msg: impl Into<String>) -> PluginError {
    PluginError::invalid(msg.into())
}

fn map_send_err(e: wreq::Error) -> PluginError {
    if e.is_timeout() {
        PluginError::timeout()
    } else {
        invalid(format!("光雅请求失败：{e}"))
    }
}

const CLIENT_ID: &str = "aMe-8VSlkrbQXpUR";
const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36";
const ACCOUNT_BASE: &str = "https://account.guangyapan.com";
const API_BASE: &str = "https://api.guangyapan.com";
const REFERER: &str = "https://www.guangyapan.com/";
/// token 刷新提前量（5 分钟，秒）。
const REFRESH_EARLY_SECS: i64 = 300;
/// 短信任务 TTL（10 分钟，秒）。
const SMS_TASK_TTL_SECS: i64 = 600;
/// 转存任务轮询：最多 10 次 × 500ms。
const MAX_TASK_RETRY: usize = 10;
const TASK_RETRY_MS: u64 = 500;
/// 转存件删除延时（60 秒）。
const DELETE_DELAY_SECS: u64 = 60;

/// 视频后缀（与夸克/139 同表）。
const VIDEO_EXTS: [&str; 13] = [
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "ts", "m2ts", "webm", "mpg", "mpeg", "rmvb",
    "iso",
];

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------- token ----------

/// 光雅 token（JSON 字符串，存 `cookie` 字段；`kaiser_folder` 是
/// Wexfnw 目录的 fileId，由 ensureSaveDir 回填）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GuangyaToken {
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub sub: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub kaiser_folder: String,
}

impl GuangyaToken {
    pub fn from_json(s: &str) -> Option<Self> {
        serde_json::from_str(s).ok()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// 鉴权头值（`SH()`）：`<token_type> <access_token>`。
    pub fn auth_value(&self) -> String {
        let t = if self.token_type.is_empty() {
            "Bearer"
        } else {
            &self.token_type
        };
        format!("{t} {}", self.access_token)
    }

    /// 过期判定（`$Dt()`）：access_token 按 JWT 解第二段取 exp，
    /// 过期当且仅当 `exp <= 现在（秒）+ 300`；非 JWT / 无 exp /
    /// 解码失败 → 返回 false（视为未过期）。
    pub fn is_expired(&self) -> bool {
        let segs: Vec<&str> = self.access_token.split('.').collect();
        if segs.len() != 3 {
            return false;
        }
        let Ok(raw) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(segs[1]) else {
            return false;
        };
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw) else {
            return false;
        };
        let Some(exp) = v.get("exp").and_then(|e| e.as_i64()) else {
            return false;
        };
        exp <= now_secs() + REFRESH_EARLY_SECS
    }
}

// ---------- 扫码登录任务 ----------

/// 扫码登录轮询状态。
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

struct QrSession {
    device_code: String,
}

#[derive(Default)]
pub struct GuangyaLogin {
    tasks: Mutex<HashMap<String, QrSession>>,
}

impl GuangyaLogin {
    pub fn insert(&self, task_id: String, device_code: String) {
        if let Ok(mut g) = self.tasks.lock() {
            g.insert(task_id, QrSession { device_code });
        }
    }

    pub fn take(&self, task_id: &str) -> Option<String> {
        let mut g = self.tasks.lock().ok()?;
        g.remove(task_id).map(|s| s.device_code)
    }

    pub fn get(&self, task_id: &str) -> Option<String> {
        let g = self.tasks.lock().ok()?;
        g.get(task_id).map(|s| s.device_code.clone())
    }

    pub fn remove(&self, task_id: &str) {
        if let Ok(mut g) = self.tasks.lock() {
            g.remove(task_id);
        }
    }
}

/// 短信登录中间态（进程内，10 分钟 TTL；重启就丢）。
struct SmsTask {
    verification_id: String,
    device_id: String,
    wdi10: String,
    captcha_token: String,
    created_at: i64,
}

// ---------- 分享解析结果 ----------

#[derive(Debug, Clone)]
struct ShareFile {
    id: String,
    name: String,
}

pub struct ResolvedPlay {
    pub play_url: String,
    pub download_url: String,
    pub headers: serde_json::Value,
}

// ---------- 客户端 ----------

#[derive(Clone)]
pub struct GuangyaClient {
    client: wreq::Client,
    sms_tasks: std::sync::Arc<Mutex<HashMap<String, SmsTask>>>,
}

impl GuangyaClient {
    pub fn new() -> Result<Self> {
        let client = wreq::Client::builder()
            .no_proxy()
            .build()
            .map_err(|e| invalid(format!("光雅客户端创建失败：{e}")))?;
        Ok(Self {
            client,
            sms_tasks: std::sync::Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// 基础头（`y7()`）：UA + referer + content-type。
    fn base_headers(&self) -> Vec<(String, String)> {
        vec![
            ("User-Agent".into(), UA.into()),
            ("Referer".into(), REFERER.into()),
            ("Content-Type".into(), "application/json".into()),
        ]
    }

    /// 鉴权头（`authHeader()`）：基础头 + authorization。
    fn auth_headers(&self, token: &GuangyaToken) -> Vec<(String, String)> {
        let mut h = self.base_headers();
        h.push(("authorization".into(), token.auth_value()));
        h
    }

    /// 短信头（`yDe()`）：基础头 + x-captcha-token + x-device-id +
    /// x-device-sign（wdi10）。
    fn sms_headers(&self, task: &SmsTask) -> Vec<(String, String)> {
        let mut h = self.base_headers();
        h.push(("x-captcha-token".into(), task.captcha_token.clone()));
        h.push(("x-device-id".into(), task.device_id.clone()));
        h.push(("x-device-sign".into(), task.wdi10.clone()));
        h
    }

    fn headers(&self, req: wreq::RequestBuilder, headers: &[(String, String)]) -> wreq::RequestBuilder {
        let mut r = req;
        for (k, v) in headers {
            r = r.header(k.as_str(), v.as_str());
        }
        r
    }

    async fn post_json(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let resp = self
            .headers(self.client.post(url).json(&body), headers)
            .send()
            .await
            .map_err(map_send_err)?;
        let status = resp.status();
        let text = resp.text().await.map_err(map_send_err)?;
        if !status.is_success() {
            return Err(map_error(&text, status.as_u16()));
        }
        serde_json::from_str(&text).map_err(|_| invalid(format!("光雅返回无效 JSON：{text}")))
    }

    async fn get_text(&self, url: &str, headers: &[(String, String)]) -> Result<(u16, String)> {
        let resp = self
            .headers(self.client.get(url), headers)
            .send()
            .await
            .map_err(map_send_err)?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(map_send_err)?;
        Ok((status, text))
    }

    // ---------- 扫码登录 ----------

    /// 扫码登录第一步（`startGuangYa`）：取 device_code，
    /// 返回 (task_id, qr_url, qr_image)。qr_url 就是 `verification_uri_complete`，
    /// 直接可扫；qr_image 是把它画成的二维码 SVG（data URL，前端直接展示）。
    pub async fn start_login(&self, login: &GuangyaLogin) -> Result<(String, String, String)> {
        let v = self
            .post_json(
                &format!("{ACCOUNT_BASE}/v1/auth/device/code"),
                &self.base_headers(),
                serde_json::json!({ "scope": "user", "client_id": CLIENT_ID }),
            )
            .await?;
        let qr_url = v
            .get("verification_uri_complete")
            .and_then(|u| u.as_str())
            .ok_or_else(|| invalid("光雅二维码获取失败"))?
            .to_string();
        let device_code = v
            .get("device_code")
            .and_then(|d| d.as_str())
            .ok_or_else(|| invalid("光雅二维码获取失败"))?
            .to_string();
        let qr_image = qr_svg_data_url(&qr_url)?;
        let task_id = format!("guangya_qr_{}", uuid::Uuid::new_v4().simple());
        login.insert(task_id.clone(), device_code);
        Ok((task_id, qr_url, qr_image))
    }

    /// 扫码登录轮询（`pollGuangYa`）：有 access_token 即成功，保存为
    /// token（含 device_code 接口返回的字段）；无 access_token 或任何
    /// 报错 → 只返回等待，由外层继续轮询。
    pub async fn poll_login(
        &self,
        login: &GuangyaLogin,
        task_id: &str,
    ) -> (LoginPoll, Option<GuangyaToken>, String) {
        let Some(device_code) = login.get(task_id) else {
            return (LoginPoll::Expired, None, "扫码任务不存在或已过期".into());
        };
        let v = match self
            .post_json(
                &format!("{ACCOUNT_BASE}/v1/auth/token"),
                &self.base_headers(),
                serde_json::json!({
                    "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
                    "device_code": device_code,
                    "client_id": CLIENT_ID,
                }),
            )
            .await
        {
            Ok(v) => v,
            Err(_) => return (LoginPoll::Waiting, None, "等待光雅 App 扫码确认".into()),
        };
        let Some(access_token) = v.get("access_token").and_then(|a| a.as_str()) else {
            return (LoginPoll::Waiting, None, "等待光雅 App 扫码确认".into());
        };
        let token = GuangyaToken {
            access_token: access_token.to_string(),
            token_type: v
                .get("token_type")
                .and_then(|t| t.as_str())
                .unwrap_or("Bearer")
                .to_string(),
            refresh_token: v
                .get("refresh_token")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            sub: v
                .get("sub")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            phone: String::new(),
            kaiser_folder: String::new(),
        };
        login.remove(task_id);
        (LoginPoll::Success, Some(token), "登录成功".into())
    }

    pub fn cancel_login(&self, login: &GuangyaLogin, task_id: &str) {
        login.remove(task_id);
    }

    // ---------- 短信登录 ----------

    /// 短信登录发码（`n9r` 前两步）：captcha 初始化 → 发码。
    /// 成功把中间态存进程内（按手机号 key，10 分钟 TTL），返回 Ok。
    pub async fn send_sms(&self, phone: &str) -> Result<()> {
        let phone = phone.trim();
        if !is_valid_phone(phone) {
            return Err(invalid("光雅手机号格式不正确"));
        }
        let full = format!("+86 {phone}");
        let device_id = uuid::Uuid::new_v4().to_string();
        let wdi10 = format!("wdi10.{}{}", device_id, "x".repeat(32));
        // 1）captcha 初始化。
        let v1 = self
            .post_json(
                &format!("{ACCOUNT_BASE}/v1/shield/captcha/init"),
                &self.base_headers(),
                serde_json::json!({
                    "client_id": CLIENT_ID,
                    "action": "POST:/v1/auth/verification",
                    "device_id": device_id,
                    "meta": { "phone_number": full },
                }),
            )
            .await?;
        let captcha_token = v1
            .get("captcha_token")
            .and_then(|c| c.as_str())
            .ok_or_else(|| invalid("光雅短信发码失败（无 captcha_token）"))?
            .to_string();
        // 2）发码。
        let task = SmsTask {
            verification_id: String::new(),
            device_id: device_id.clone(),
            wdi10: wdi10.clone(),
            captcha_token: captcha_token.clone(),
            created_at: now_secs(),
        };
        let v2 = self
            .post_json(
                &format!("{ACCOUNT_BASE}/v1/auth/verification"),
                &self.sms_headers(&task),
                serde_json::json!({
                    "phone_number": full,
                    "target": "ANY",
                    "client_id": CLIENT_ID,
                }),
            )
            .await?;
        let verification_id = v2
            .get("verification_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| invalid("光雅短信发码失败（无 verification_id）"))?
            .to_string();
        let mut task = task;
        task.verification_id = verification_id;
        if let Ok(mut g) = self.sms_tasks.lock() {
            g.insert(phone.to_string(), task);
        }
        Ok(())
    }

    /// 短信登录后两步（`i9r`）：校验 → 登录。成功返回 token。
    pub async fn login_sms(&self, phone: &str, code: &str) -> Result<GuangyaToken> {
        let phone = phone.trim();
        let code = code.trim();
        if !is_valid_phone(phone) {
            return Err(invalid("光雅手机号格式不正确"));
        }
        if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            return Err(invalid("光雅短信验证码是 6 位数字"));
        }
        let task = {
            let mut g = self
                .sms_tasks
                .lock()
                .map_err(|_| invalid("光雅短信任务读取失败"))?;
            let Some(task) = g.remove(phone) else {
                return Err(invalid("请先发送验证码（10 分钟内有效）"));
            };
            task
        };
        if now_secs() - task.created_at > SMS_TASK_TTL_SECS {
            return Err(invalid("验证码已过期，请重新发送"));
        }
        let full = format!("+86 {phone}");
        // 3）校验。
        let v3 = self
            .post_json(
                &format!("{ACCOUNT_BASE}/v1/auth/verification/verify"),
                &self.sms_headers(&task),
                serde_json::json!({
                    "verification_id": task.verification_id,
                    "verification_code": code,
                    "client_id": CLIENT_ID,
                }),
            )
            .await?;
        let verification_token = v3
            .get("verification_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| invalid("光雅短信校验失败（无 verification_token）"))?
            .to_string();
        // 4）登录。
        let v4 = self
            .post_json(
                &format!("{ACCOUNT_BASE}/v1/auth/signin"),
                &self.sms_headers(&task),
                serde_json::json!({
                    "verification_code": code,
                    "verification_token": verification_token,
                    "username": full,
                    "client_id": CLIENT_ID,
                }),
            )
            .await?;
        let Some(access_token) = v4.get("access_token").and_then(|a| a.as_str()) else {
            return Err(invalid("光雅短信登录失败（无 access_token）"));
        };
        Ok(GuangyaToken {
            access_token: access_token.to_string(),
            token_type: v4
                .get("token_type")
                .and_then(|t| t.as_str())
                .unwrap_or("Bearer")
                .to_string(),
            refresh_token: v4
                .get("refresh_token")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            sub: v4
                .get("sub")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            phone: phone.to_string(),
            kaiser_folder: String::new(),
        })
    }

    // ---------- token 有效性与刷新 ----------

    /// 登录态检查（`checkLogin()`）：`GET /v1/user/me`，2xx 且返回 JSON
    /// 文本含 `"phone_number"` 即登录态有效。
    pub async fn check_login(&self, token: &GuangyaToken) -> bool {
        let headers = self.auth_headers(token);
        let Ok((status, text)) = self
            .get_text(&format!("{ACCOUNT_BASE}/v1/user/me"), &headers)
            .await
        else {
            return false;
        };
        (200..300).contains(&status) && text.contains("phone_number")
    }

    /// 刷新 token：无 refresh_token 则不发请求，直接返回旧 token；
    /// 否则 POST 换新，保留旧 token_type/sub（新值优先）。
    pub async fn refresh_token(&self, token: &GuangyaToken) -> Result<GuangyaToken> {
        if token.refresh_token.is_empty() {
            return Ok(token.clone());
        }
        let v = self
            .post_json(
                &format!("{ACCOUNT_BASE}/v1/auth/token"),
                &self.base_headers(),
                serde_json::json!({
                    "client_id": CLIENT_ID,
                    "grant_type": "refresh_token",
                    "refresh_token": token.refresh_token,
                }),
            )
            .await?;
        let Some(access_token) = v.get("access_token").and_then(|a| a.as_str()) else {
            return Err(invalid("光雅刷新 token 失败（无 access_token）"));
        };
        let mut new_token = token.clone();
        new_token.access_token = access_token.to_string();
        if let Some(t) = v.get("token_type").and_then(|x| x.as_str()) {
            new_token.token_type = t.to_string();
        }
        if let Some(t) = v.get("refresh_token").and_then(|x| x.as_str()) {
            new_token.refresh_token = t.to_string();
        }
        if let Some(t) = v.get("sub").and_then(|x| x.as_str()) {
            new_token.sub = t.to_string();
        }
        Ok(new_token)
    }

    /// 播放前的新鲜 token（`requireFreshUser()`）：未过期直接用；过期且
    /// 无 refresh_token 时抛“Token 已过期且无法刷新，请重新登录光雅”；
    /// 否则先刷新。
    pub async fn ensure_fresh_token(&self, token: &GuangyaToken) -> Result<GuangyaToken> {
        if !token.is_expired() {
            return Ok(token.clone());
        }
        if token.refresh_token.is_empty() {
            return Err(invalid("Token 已过期且无法刷新，请重新登录光雅"));
        }
        self.refresh_token(token).await
    }

    // ---------- 分享解析 ----------

    /// 解析光雅分享链，返回可播地址与用过的 token（ensure_save_dir 可能
    /// 回填了 kaiser_folder，调用方把 token 存回文件）。**必须转存**：
    /// shareToken → 列表 → 转存到 Wexfnw → 等任务 → signedURL →
    /// 60 秒后删除转存件。播放地址优先极速，没有再用原画；转存件删除
    /// 在后台任务里做。
    pub async fn resolve_share(
        &self,
        share_url: &str,
        token: &GuangyaToken,
    ) -> Result<(ResolvedPlay, GuangyaToken)> {
        let (share_id, code) = parse_share_url(share_url)
            .ok_or_else(|| invalid("不支持的光雅分享链接"))?;
        // 1）shareToken（匿名）。
        let access_token = self.share_token(&share_id, &code).await?;
        // 2）列表（匿名），取首个可播文件。
        let files = self.list_share_files(&access_token).await?;
        let file = files
            .into_iter()
            .next()
            .ok_or_else(|| invalid("光雅分享里没有可播文件"))?;
        // 3）新鲜 token + Wexfnw 目录。
        let fresh = self.ensure_fresh_token(token).await?;
        let (fresh, save_dir) = self.ensure_save_dir(&fresh).await?;
        // 4）转存。
        let task_id = self.restore_share(&fresh, &access_token, &file.id, &save_dir).await?;
        if !self.wait_task(&fresh, &task_id).await {
            return Err(invalid("光雅转存任务超时"));
        }
        // 5）找转存后的文件。
        let saved = self
            .find_saved_file(&fresh, &save_dir, &file.name)
            .await?
            .ok_or_else(|| invalid("光雅转存后未找到文件"))?;
        // 6）取地址：极速优先，原画兜底。
        let speed = self.speed_url(&fresh, &saved.id).await;
        let original = self.original_url(&fresh, &saved.id).await?;
        let play_url = speed.filter(|u| !u.is_empty()).unwrap_or_else(|| original.clone());
        // 7）60 秒后删除转存件（后台任务，失败忽略）。
        let client = self.clone();
        let token2 = fresh.clone();
        let file_id = saved.id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(DELETE_DELAY_SECS)).await;
            let _ = client.delete_file(&token2, &file_id).await;
            let _ = client.clear_recycle_bin(&token2).await;
        });
        Ok((
            ResolvedPlay {
                play_url: play_url.clone(),
                download_url: original,
                headers: play_headers(&fresh),
            },
            fresh,
        ))
    }

    /// shareToken（匿名）：`POST get_share_access_token`。
    async fn share_token(&self, share_id: &str, code: &str) -> Result<String> {
        let mut body = serde_json::json!({ "shareId": share_id });
        if !code.is_empty() {
            body["code"] = serde_json::Value::String(code.to_string());
        }
        let v = self
            .post_json(
                &format!("{API_BASE}/nd.bizuserres.s/v1/get_share_access_token"),
                &self.base_headers(),
                body,
            )
            .await?;
        v.get("data")
            .and_then(|d| d.get("accessToken"))
            .and_then(|t| t.as_str())
            .filter(|t| !t.is_empty())
            .map(|t| t.to_string())
            .ok_or_else(|| invalid("光雅分享换 accessToken 失败"))
    }

    /// 分享列表（匿名）：递归列目录（深度 ≤3，每目录 ≤20 页，每页 50 条）。
    async fn list_share_files(&self, access_token: &str) -> Result<Vec<ShareFile>> {
        let mut out = Vec::new();
        let fut = self.list_share_recursive(access_token, "", 0, &mut out);
        Box::pin(fut).await?;
        Ok(out)
    }

    async fn list_share_recursive(
        &self,
        access_token: &str,
        parent_id: &str,
        depth: usize,
        out: &mut Vec<ShareFile>,
    ) -> Result<()> {
        if depth > 3 {
            return Ok(());
        }
        let mut page = 1;
        loop {
            let v = self
                .post_json(
                    &format!("{API_BASE}/nd.bizuserres.s/v1/get_share_page_files_list"),
                    &self.base_headers(),
                    serde_json::json!({
                        "page": page,
                        "pageSize": 50,
                        "accessToken": access_token,
                        "parentId": parent_id,
                        "orderBy": 0,
                        "sortType": 0,
                    }),
                )
                .await?;
            let list = v
                .get("data")
                .and_then(|d| d.get("list"))
                .and_then(|l| l.as_array())
                .cloned()
                .unwrap_or_default();
            let n = list.len();
            for item in &list {
                let is_folder = item
                    .get("resType")
                    .and_then(|r| r.as_i64())
                    == Some(2);
                let id = item
                    .get("fileId")
                    .or_else(|| item.get("id"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let name = item
                    .get("fileName")
                    .or_else(|| item.get("name"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if is_folder {
                    if !id.is_empty() {
                        // 递归进子目录（depth+1）。
                        let fut = self.list_share_recursive(access_token, &id, depth + 1, out);
                        Box::pin(fut).await?;
                    }
                    continue;
                }
                let file_type = item.get("fileType").and_then(|x| x.as_i64()).unwrap_or(0);
                if file_type == 2 || file_type == 3 || is_video_name(&name) {
                    if !id.is_empty() {
                        out.push(ShareFile { id, name });
                    }
                }
            }
            if n < 50 || page >= 20 {
                break;
            }
            page += 1;
        }
        Ok(())
    }

    /// 转存（`restoreShare`）：返回 taskId。
    async fn restore_share(
        &self,
        token: &GuangyaToken,
        access_token: &str,
        file_id: &str,
        save_dir: &str,
    ) -> Result<String> {
        let v = self
            .post_json(
                &format!("{API_BASE}/nd.bizuserres.s/v1/restore_share"),
                &self.auth_headers(token),
                serde_json::json!({
                    "accessToken": access_token,
                    "fileIds": [file_id],
                    "parentId": save_dir,
                }),
            )
            .await?;
        v.get("data")
            .and_then(|d| d.get("taskId"))
            .and_then(|t| t.as_str())
            .filter(|t| !t.is_empty())
            .map(|t| t.to_string())
            .ok_or_else(|| invalid("光雅转存失败（无 taskId）"))
    }

    /// 等转存任务完成（`waitTask`）：最多 10 次 × 500ms，status==2 为完成。
    async fn wait_task(&self, token: &GuangyaToken, task_id: &str) -> bool {
        for _ in 0..MAX_TASK_RETRY {
            let v = self
                .post_json(
                    &format!("{API_BASE}/nd.bizuserres.s/v1/get_task_status"),
                    &self.auth_headers(token),
                    serde_json::json!({ "taskId": task_id }),
                )
                .await;
            if let Ok(v) = v {
                if v.get("data")
                    .and_then(|d| d.get("status"))
                    .and_then(|s| s.as_i64())
                    == Some(2)
                {
                    return true;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(TASK_RETRY_MS)).await;
        }
        false
    }

    /// 列个人文件（`folderList`）：返回 data.list。
    async fn folder_list(&self, token: &GuangyaToken, parent_id: &str) -> Result<Vec<serde_json::Value>> {
        let v = self
            .post_json(
                &format!("{API_BASE}/nd.bizuserres.s/v1/file/get_file_list"),
                &self.auth_headers(token),
                serde_json::json!({
                    "parentId": parent_id,
                    "pageSize": 50,
                    "orderBy": 3,
                    "sortType": 1,
                    "fileTypes": [],
                }),
            )
            .await?;
        Ok(v
            .get("data")
            .and_then(|d| d.get("list"))
            .and_then(|l| l.as_array())
            .cloned()
            .unwrap_or_default())
    }

    /// 找转存后的文件（`findSavedFile`）：先精确匹配文件名，再子串匹配，
    /// 再取第一项。
    async fn find_saved_file(
        &self,
        token: &GuangyaToken,
        save_dir: &str,
        name: &str,
    ) -> Result<Option<ShareFile>> {
        let list = self.folder_list(token, save_dir).await?;
        let file_name = |item: &serde_json::Value| {
            item.get("fileName")
                .or_else(|| item.get("name"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string()
        };
        let file_id = |item: &serde_json::Value| {
            item.get("fileId")
                .or_else(|| item.get("id"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string()
        };
        let found = list
            .iter()
            .find(|o| file_name(o) == name)
            .or_else(|| list.iter().find(|o| !name.is_empty() && file_name(o).contains(name)))
            .or_else(|| list.first());
        Ok(found.map(|o| ShareFile {
            id: file_id(o),
            name: file_name(o),
        }))
    }

    /// 原画地址（`originalDownloadUrl`）：`POST get_res_download_url`。
    async fn original_url(&self, token: &GuangyaToken, file_id: &str) -> Result<String> {
        let v = self
            .post_json(
                &format!("{API_BASE}/nd.bizuserres.s/v1/get_res_download_url"),
                &self.auth_headers(token),
                serde_json::json!({ "fileId": file_id }),
            )
            .await?;
        v.get("data")
            .and_then(|d| d.get("signedURL"))
            .and_then(|u| u.as_str())
            .filter(|u| !u.is_empty())
            .map(|u| u.to_string())
            .ok_or_else(|| invalid("光雅原画地址获取失败"))
    }

    /// 极速地址（`speedDownloadUrl`）：`POST get_file_detail` 取
    /// videoResource[]，按 FDt/ws0 选最优 gcid，再 `POST
    /// get_vod_download_url`。失败返回 ""（不抛错，调用方用原画兜底）。
    async fn speed_url(&self, token: &GuangyaToken, file_id: &str) -> Option<String> {
        let v = self
            .post_json(
                &format!("{API_BASE}/nd.bizuserres.s/v1/file/get_file_detail"),
                &self.auth_headers(token),
                serde_json::json!({ "fileId": file_id }),
            )
            .await
            .ok()?;
        let resources = v
            .get("data")
            .and_then(|d| d.get("videoResource"))
            .and_then(|r| r.as_array())
            .cloned()
            .unwrap_or_default();
        let best = pick_best_resource(&resources)?;
        let gcid = best.get("gcid").and_then(|g| g.as_str()).unwrap_or("");
        if gcid.is_empty() {
            return None;
        }
        let v2 = self
            .post_json(
                &format!("{API_BASE}/nd.bizuserres.s/v1/file/get_vod_download_url"),
                &self.auth_headers(token),
                serde_json::json!({ "fileId": file_id, "gcid": gcid }),
            )
            .await
            .ok()?;
        v2.get("data")
            .and_then(|d| d.get("signedURL"))
            .and_then(|u| u.as_str())
            .filter(|u| !u.is_empty())
            .map(|u| u.to_string())
    }

    /// Wexfnw 目录（`ensureSaveDir`）：先看 token 里回填的 kaiser_folder；
    /// 否则列根目录找名为 Wexfnw 的项；没有则新建。返回 (更新后的 token, 目录 fileId)。
    pub async fn ensure_save_dir(
        &self,
        token: &GuangyaToken,
    ) -> Result<(GuangyaToken, String)> {
        if !token.kaiser_folder.is_empty() {
            return Ok((token.clone(), token.kaiser_folder.clone()));
        }
        let list = self.folder_list(token, "").await?;
        for item in &list {
            let name = item
                .get("fileName")
                .or_else(|| item.get("name"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            if name == "Wexfnw" {
                let id = item
                    .get("fileId")
                    .or_else(|| item.get("id"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if !id.is_empty() {
                    let mut new_token = token.clone();
                    new_token.kaiser_folder = id.clone();
                    return Ok((new_token, id));
                }
            }
        }
        let v = self
            .post_json(
                &format!("{API_BASE}/nd.bizuserres.s/v1/file/create_dir"),
                &self.auth_headers(token),
                serde_json::json!({ "parentId": "", "dirName": "Wexfnw" }),
            )
            .await?;
        let id = v
            .get("data")
            .and_then(|d| d.get("fileId"))
            .and_then(|x| x.as_str())
            .filter(|x| !x.is_empty())
            .map(|x| x.to_string())
            .ok_or_else(|| invalid("光雅 Wexfnw 目录创建失败"))?;
        let mut new_token = token.clone();
        new_token.kaiser_folder = id.clone();
        Ok((new_token, id))
    }

    /// 删转存件（`delete_file`）。
    async fn delete_file(&self, token: &GuangyaToken, file_id: &str) -> Result<()> {
        self.post_json(
            &format!("{API_BASE}/nd.bizuserres.s/v1/file/delete_file"),
            &self.auth_headers(token),
            serde_json::json!({ "fileIds": [file_id] }),
        )
        .await?;
        Ok(())
    }

    /// 清空回收站（`clear_recycle_bin`，空 body，Content-Type: text/plain）。
    async fn clear_recycle_bin(&self, token: &GuangyaToken) -> Result<()> {
        let mut headers = self.auth_headers(token);
        for (k, v) in headers.iter_mut() {
            if k == "Content-Type" {
                *v = "text/plain".to_string();
            }
        }
        let resp = self
            .headers(
                self.client
                    .post(format!("{API_BASE}/nd.bizuserres.s/v1/file/clear_recycle_bin"))
                    .body(""),
                &headers,
            )
            .send()
            .await
            .map_err(map_send_err)?;
        let status = resp.status();
        let _ = resp.text().await.map_err(map_send_err)?;
        if !status.is_success() {
            return Err(invalid(format!("光雅清空回收站失败（HTTP {status}）")));
        }
        Ok(())
    }
}

// ---------- 工具 ----------

/// 二维码 SVG（data URL）：把内容画成 240×240 的黑白二维码，
/// 前端直接当图片展示（与夸克/189 的做法一致）。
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
    Ok(format!(
        "data:image/svg+xml;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(svg.as_bytes())
    ))
}

fn is_valid_phone(phone: &str) -> bool {
    phone.len() == 11 && phone.starts_with('1') && phone.chars().all(|c| c.is_ascii_digit())
}

fn is_video_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    VIDEO_EXTS.contains(&ext)
}

/// 播放头（`playHeader()`）：Mac Chrome 147 UA + authorization，无 referer。
fn play_headers(token: &GuangyaToken) -> serde_json::Value {
    serde_json::json!({
        "User-Agent": UA,
        "authorization": token.auth_value(),
    })
}

/// 错误映射（`EH()`）：401/403 或文案含 token/登录 → Token 已失效；
/// 文案含提取码/code → 分享链接需要或检查提取码；文案匹配
/// “分享.*（失效|不存在|取消|过期）”→ 分享链接失效或已取消；否则接口异常。
fn map_error(text: &str, status: u16) -> PluginError {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or(serde_json::Value::Null);
    let msg = v
        .get("msg")
        .or_else(|| v.get("message"))
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    if status == 401 || status == 403 || msg.contains("token") || msg.contains("登录") {
        return invalid("Token 已失效，请重新登录光雅");
    }
    if msg.contains("提取码") || msg.contains("code") {
        return invalid("光雅分享链接需要或检查提取码");
    }
    if msg.contains("分享") && (msg.contains("失效") || msg.contains("不存在") || msg.contains("取消") || msg.contains("过期")) {
        return invalid("光雅分享链接失效或已取消");
    }
    invalid(format!("光雅接口异常：{msg}"))
}

/// 选最优转码资源（`FDt/ws0`）：按分辨率数字/4K/1080/720、码率、大小
/// 打分，取最高分。分数 = max(分辨率数字, 档位) * 1e9 + 码率 * 1e3 + 大小。
fn pick_best_resource(resources: &[serde_json::Value]) -> Option<&serde_json::Value> {
    resources
        .iter()
        .filter(|r| !r.is_null())
        .max_by_key(|r| resource_score(r))
}

/// 资源打分（`ws0()`）。
fn resource_score(r: &serde_json::Value) -> i64 {
    let mut n: i64 = 0;
    for key in ["width", "height", "resolution", "quality", "name", "label"] {
        if let Some(s) = r.get(key).and_then(|v| v.as_str()) {
            n = n.max(first_3_4_digit(s));
        } else if let Some(num) = r.get(key).and_then(|v| v.as_i64()) {
            n = n.max(num);
        }
    }
    let json_lower = serde_json::to_string(r).unwrap_or_default().to_lowercase();
    let o: i64 = if json_lower.contains("2160") || json_lower.contains("4k") {
        2160
    } else if json_lower.contains("1080") {
        1080
    } else if json_lower.contains("720") {
        720
    } else {
        0
    };
    let c: i64 = r
        .get("bitrate")
        .or_else(|| r.get("bitRate"))
        .or_else(|| r.get("videoBitrate"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let l: i64 = r
        .get("size")
        .or_else(|| r.get("fileSize"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    n.max(o) * 1_000_000_000 + c * 1_000 + l
}

/// 取字符串里第一个 3–4 位数字，没有返回 0。
fn first_3_4_digit(s: &str) -> i64 {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let len = j - i;
            if (3..=4).contains(&len) {
                if let Ok(n) = s[i..j].parse::<i64>() {
                    return n;
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    0
}

/// 解析光雅分享链（`WDt()`）：`https://(www.)?guangyapan.com/s/<shareId>`，
/// shareId 为 `#`、`?`、空白之前的部分；提取码 `code` 从 query 参数 `code=`
/// 取（4 个字符，参数名叫 `code` 不是 `pwd`），无则 ""。
pub fn parse_share_url(url: &str) -> Option<(String, String)> {
    let re = regex::Regex::new(r"(?i)https?://(?:www\.)?guangyapan\.com/s/([^#?\s]+)").ok()?;
    let share_id = re
        .captures(url)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())?;
    if share_id.is_empty() {
        return None;
    }
    let code = {
        let re2 = regex::Regex::new(r"(?:[?&#]code=)([A-Za-z0-9]{4})").ok()?;
        re2.captures(url)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default()
    };
    Some((share_id, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_share_url_cases() {
        assert_eq!(
            parse_share_url("https://www.guangyapan.com/s/abc123"),
            Some(("abc123".to_string(), "".to_string()))
        );
        assert_eq!(
            parse_share_url("https://guangyapan.com/s/xyz789?code=Ab12"),
            Some(("xyz789".to_string(), "Ab12".to_string()))
        );
        assert_eq!(parse_share_url("https://example.com/s/abc"), None);
    }

    #[test]
    fn resource_score_cases() {
        // 4K > 1080p；同分辨率码率高的胜。
        let r4k = serde_json::json!({ "gcid": "a", "resolution": "3840x2160", "bitrate": 8000 });
        let r1080 = serde_json::json!({ "gcid": "b", "resolution": "1920x1080", "bitrate": 12000 });
        let r720 = serde_json::json!({ "gcid": "c", "name": "720p", "bitrate": 5000 });
        assert!(resource_score(&r4k) > resource_score(&r1080));
        assert!(resource_score(&r1080) > resource_score(&r720));
        let list = vec![r720.clone(), r1080.clone(), r4k.clone()];
        assert_eq!(pick_best_resource(&list).unwrap()["gcid"], "a");
        // name 里带 4k 字样也认。
        let r4k_name = serde_json::json!({ "gcid": "d", "name": "movie 4K", "bitrate": 1000 });
        assert!(resource_score(&r4k_name) > resource_score(&r1080));
    }

    #[test]
    fn first_3_4_digit_cases() {
        assert_eq!(first_3_4_digit("1920x1080"), 1920);
        assert_eq!(first_3_4_digit("720p"), 720);
        assert_eq!(first_3_4_digit("4K"), 0);
        assert_eq!(first_3_4_digit("abc"), 0);
    }

    #[test]
    fn token_expiry_cases() {
        // 非 JWT → 未过期；exp 在未来 → 未过期；exp 已过 → 过期。
        let mut t = GuangyaToken::default();
        assert!(!t.is_expired());
        t.access_token = "header.eyJleHAiOjQwMDAwMDAwMDB9.sig".to_string();
        assert!(!t.is_expired());
        t.access_token = "header.eyJleHAiOjEwMDB9.sig".to_string();
        assert!(t.is_expired());
        // auth_value 默认 Bearer。
        assert_eq!(t.auth_value(), "Bearer header.eyJleHAiOjEwMDB9.sig");
    }

    #[test]
    fn phone_validation_cases() {
        assert!(is_valid_phone("13812345678"));
        assert!(!is_valid_phone("1381234567"));
        assert!(!is_valid_phone("23812345678"));
    }
}
