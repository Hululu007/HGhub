//! 迅雷网盘客户端（WebHome 网盘，宿主侧实现，不走猫源）。
//!
//! 依据研究文档 `docs/research/webhome-pan-drives-research.md` §四 4.1–4.6
//! （牛二 bundle 的迅雷客户端，配置 `Qt`、认证 `Q1`、分享 `S7`，全部静态
//! 抠代码，未用真实请求验证——设备上以真实账号跑通之前都是“未验证”）。
//!
//! 登录只有短信一条路（sequenceNo `1000003` 发码 / `1000004` 登录，
//! 再换一次 `access_token`）。config 存的是“设备三元组 + token”
//! （JSON 串，存在 `webhome-pan-tokens.json` 的 thunder 项 `cookie` 字段），
//! 不是账号密码。设备三元组（deviceId / peerId / deviceSign）本地生成
//! 一次就固定下来，存在 config 里；`authVersion/authPackage/authClientId`
//! 必须与 `Qt` 常量逐字相等，否则视为未配置（bundle 升级改常量就作废旧 config）。
//!
//! 几乎每个业务请求都要先换一个 `captcha_token`（MD5 链签名，
//! `captcha_sign` = 种子串 + 10 个算法串逐个 MD5，前加 `"1."`；
//! 10 个算法串从 bundle 的 `Qt.captchaAlgorithms` 原样抄录）。
//!
//! 分享解析**必须转存 + 播后删除**：列表匿名 → 转存到 Wexfnw →
//! 等就绪 → `web_content_link` → 播完（取到地址后）删除转存件。
//! 每次播放都重新转存；成功地址缓存 10 分钟，失败 15 秒内直接拒绝重试。

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::error::{PluginError, Result};

fn invalid(msg: impl Into<String>) -> PluginError {
    PluginError::invalid(msg.into())
}

fn map_send_err(e: wreq::Error) -> PluginError {
    if e.is_timeout() {
        PluginError::timeout()
    } else {
        invalid(format!("迅雷请求失败：{e}"))
    }
}

const CLIENT_ID: &str = "Xp6vsxz_7IYVw2BB";
const CLIENT_SECRET: &str = "Xp6vsy4tN9toTVdMSpomVdXpRmES";
const APP_ID: &str = "40";
const APP_NAME: &str = "ANDROID-com.xunlei.downloadprovider";
const PACKAGE_NAME: &str = "com.xunlei.downloadprovider";
const CLIENT_VERSION: &str = "25.0.6.30";
const SDK_VERSION: &str = "513006";
const PROTOCOL_VERSION: &str = "301";
const PLATFORM_VERSION: &str = "10";
const DEVICE_SIGN_APP_KEY: &str = "34a062aaa22f906fca4fefe9fb3a3021";
const AUTH_VERSION: &str = "downloadprovider-25.0.6.30";
const AUTH_PACKAGE: &str = "com.xunlei.downloadprovider";
const AUTH_CLIENT_ID: &str = "Xp6vsxz_7IYVw2BB";
const LOGIN_UA: &str = "android-ok-http-client/xl-acc-sdk/version-5.1.3.513006";
const PAN_UA: &str = "ANDROID-com.xunlei.downloadprovider/25.0.6.30 netWorkType/WIFI appid/40 deviceName/Android_Android deviceModel/Android OSVersion/10 protocolVersion/301 platformVersion/10 sdkVersion/513006 Oauth2Client/0.9 (Linux 4_14_186-g844fd19c60e0) (JAVA 0)";
const PLAY_UA: &str = "AndroidDownloadManager/10 (Linux; U; Android 10; Android Build/unknown)";
const XLUSER_BASE: &str = "https://xluser-ssl.xunlei.com";
const API_PAN_BASE: &str = "https://api-pan.xunlei.com";
/// token 刷新提前量（5 分钟，毫秒）。
const REFRESH_EARLY_MS: i64 = 300_000;
/// 成功地址缓存 TTL（10 分钟，秒）。
const PLAY_URL_TTL_SECS: i64 = 600;
/// 失败缓存 TTL（15 秒，秒）。
const FAIL_CACHE_TTL_SECS: i64 = 15;

/// captcha 签名的 10 个算法串（`Qt.captchaAlgorithms`，原样抄录）。
const CAPTCHA_ALGORITHMS: [&str; 10] = [
    "XhvXbDCsIpHOv",
    "+8",
    "S7s6eqNZaaFAfmWw79yKhnctfmtMb3M875rUy4OT",
    "7Hp2AiQpMHhGDO9v89zFCGmf7WMUC7yhZgqVfH6+t0X",
    "zgPPNt1SkGhjYzjKTUsS5QI",
    "b4dYDYcuIU3Q8ve",
    "bA74zKOF",
    "R9vJzmmY3L3CPNxHSErgwlRWyQwIhkCi/CxaFmzPb2MPN9y0IrljJQB",
    "k70w",
    "OFurbEp2lN54uNXMUp1xj4DFTtqYNj0Fgnn5xT2ckco/eLvy",
];

/// 视频后缀（与各盘同表）。
const VIDEO_EXTS: [&str; 13] = [
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "ts", "m2ts", "webm", "mpg", "mpeg", "rmvb",
    "iso",
];

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn md5_hex(data: &[u8]) -> String {
    use md5::Digest;
    let mut h = md5::Md5::new();
    h.update(data);
    let out = h.finalize();
    out.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha1_hex(data: &[u8]) -> String {
    use sha1::Digest;
    let mut h = sha1::Sha1::new();
    h.update(data);
    let out = h.finalize();
    out.iter().map(|b| format!("{b:02x}")).collect()
}

/// 32 位小写 hex（`QH(32)`：UUID 去横线后拼接/截断）。
fn random_hex_32() -> String {
    let mut s = String::new();
    while s.len() < 32 {
        s.push_str(&uuid::Uuid::new_v4().simple().to_string());
    }
    s[..32].to_lowercase()
}

/// 设备签名（`a6e()`）：`"div101." + deviceId +
/// MD5hex(SHA1hex(deviceId + packageName + appId + deviceSignAppKey))`。
fn device_sign(device_id: &str) -> String {
    let sha = sha1_hex(format!("{device_id}{PACKAGE_NAME}{APP_ID}{DEVICE_SIGN_APP_KEY}").as_bytes());
    format!("div101.{device_id}{}", md5_hex(sha.as_bytes()))
}

/// captcha 签名（`wBt()`）：种子串为
/// `clientId + clientVersion + packageName + deviceId + timestamp`，
/// 然后对 10 个算法串逐个做 `n = MD5(n + 算法串)`，结果前加 `"1."`。
fn captcha_sign(device_id: &str, timestamp: &str) -> String {
    let mut n = format!("{CLIENT_ID}{CLIENT_VERSION}{PACKAGE_NAME}{device_id}{timestamp}");
    for alg in CAPTCHA_ALGORITHMS {
        n = md5_hex(format!("{n}{alg}").as_bytes());
    }
    format!("1.{n}")
}

fn is_valid_phone(phone: &str) -> bool {
    phone.len() == 11 && phone.starts_with('1') && phone.chars().all(|c| c.is_ascii_digit())
}

fn is_video_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    VIDEO_EXTS.contains(&ext)
}

// ---------- config ----------

/// 迅雷 config（JSON 串，存 thunder 项的 `cookie` 字段）。
/// 设备三元组（deviceId / peerId / deviceSign）本地生成一次就固定；
/// token/SMS 字段由登录流程填写；`authVersion/authPackage/authClientId`
/// 必须与 `Qt` 常量逐字相等，否则视为未配置。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ThunderConfig {
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub expire_time: i64,
    #[serde(default)]
    pub auth_version: String,
    #[serde(default)]
    pub auth_package: String,
    #[serde(default)]
    pub auth_client_id: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub device_sign: String,
    #[serde(default)]
    pub peer_id: String,
    #[serde(default)]
    pub captcha_token: String,
    #[serde(default)]
    pub mobile: String,
    #[serde(default)]
    pub sms_credit_key: String,
    #[serde(default)]
    pub sms_token: String,
    #[serde(default)]
    pub sms_device_id: String,
    #[serde(default)]
    pub sms_time: i64,
}

impl ThunderConfig {
    pub fn from_json(s: &str) -> Option<Self> {
        serde_json::from_str(s).ok()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// 有效性（`i6e()`）：`authVersion/authPackage/authClientId` 必须
    /// 与当前 `Qt` 常量逐字相等。
    pub fn is_valid_device(&self) -> bool {
        self.auth_version == AUTH_VERSION
            && self.auth_package == AUTH_PACKAGE
            && self.auth_client_id == AUTH_CLIENT_ID
            && !self.device_id.is_empty()
            && !self.device_sign.is_empty()
            && !self.peer_id.is_empty()
    }

    /// 是否已配置（`isConfigured()`）：有 accessToken 与 refreshToken，
    /// 且设备有效。
    pub fn is_configured(&self) -> bool {
        !self.access_token.is_empty() && !self.refresh_token.is_empty() && self.is_valid_device()
    }

    /// 重置登录设备（`resetLoginDevice()`）：清空全部 token/SMS 字段，
    /// 重新生成设备三元组并回填三个 auth 常量。
    pub fn reset_device(&mut self) {
        self.access_token.clear();
        self.refresh_token.clear();
        self.token_type.clear();
        self.user_id.clear();
        self.expire_time = 0;
        self.captcha_token.clear();
        self.mobile.clear();
        self.sms_credit_key.clear();
        self.sms_token.clear();
        self.sms_device_id.clear();
        self.sms_time = 0;
        self.device_id = random_hex_32();
        self.peer_id = random_hex_32();
        self.device_sign = device_sign(&self.device_id);
        self.auth_version = AUTH_VERSION.to_string();
        self.auth_package = AUTH_PACKAGE.to_string();
        self.auth_client_id = AUTH_CLIENT_ID.to_string();
    }
}

// ---------- 分享解析结果 ----------

#[derive(Debug, Clone)]
struct ShareFile {
    id: String,
    parent_id: String,
}

pub struct ResolvedPlay {
    pub play_url: String,
    pub download_url: String,
    pub headers: serde_json::Value,
}

// ---------- 客户端 ----------

#[derive(Clone)]
pub struct ThunderClient {
    client: wreq::Client,
    /// 成功地址缓存：键 `shareId#shareFileId` → (url, 过期秒)。
    play_cache: std::sync::Arc<Mutex<HashMap<String, (String, i64)>>>,
    /// 失败缓存：键 `shareId#shareFileId` → 失败秒。
    fail_cache: std::sync::Arc<Mutex<HashMap<String, i64>>>,
}

impl ThunderClient {
    pub fn new() -> Result<Self> {
        let client = wreq::Client::builder()
            .no_proxy()
            .build()
            .map_err(|e| invalid(format!("迅雷客户端创建失败：{e}")))?;
        Ok(Self {
            client,
            play_cache: std::sync::Arc::new(Mutex::new(HashMap::new())),
            fail_cache: std::sync::Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn headers(&self, req: wreq::RequestBuilder, headers: &[(String, String)]) -> wreq::RequestBuilder {
        let mut r = req;
        for (k, v) in headers {
            r = r.header(k.as_str(), v.as_str());
        }
        r
    }

    /// 登录头（`loginHeaders()`）。
    fn login_headers() -> Vec<(String, String)> {
        vec![
            ("Content-Type".into(), "application/json;charset=utf-8".into()),
            ("User-Agent".into(), LOGIN_UA.into()),
        ]
    }

    /// token 头（`tokenHeaders()`）。
    fn token_headers(config: &ThunderConfig) -> Vec<(String, String)> {
        vec![
            ("Content-Type".into(), "application/json;charset=utf-8".into()),
            ("User-Agent".into(), PAN_UA.into()),
            ("x-device-id".into(), config.device_id.clone()),
            ("x-client-id".into(), CLIENT_ID.into()),
        ]
    }

    /// 业务头（`apiHeaders(captchaToken)`）。
    fn api_headers(&self, config: &ThunderConfig) -> Vec<(String, String)> {
        let mut h = vec![
            ("Content-Type".into(), "application/json;charset=utf-8".into()),
            ("User-Agent".into(), PAN_UA.into()),
            (
                "authorization".into(),
                format!("Bearer {}", config.access_token),
            ),
            ("x-client-id".into(), CLIENT_ID.into()),
            ("x-device-id".into(), config.device_id.clone()),
        ];
        if !config.captcha_token.is_empty() {
            h.push(("x-captcha-token".into(), config.captcha_token.clone()));
        }
        h
    }

    /// 匿名业务头（`anonymousApiHeaders()`）：同款但无 authorization。
    fn anonymous_api_headers(&self, config: &ThunderConfig) -> Vec<(String, String)> {
        let mut h = vec![
            ("Content-Type".into(), "application/json;charset=utf-8".into()),
            ("User-Agent".into(), PAN_UA.into()),
            ("x-client-id".into(), CLIENT_ID.into()),
            ("x-device-id".into(), config.device_id.clone()),
        ];
        if !config.captcha_token.is_empty() {
            h.push(("x-captcha-token".into(), config.captcha_token.clone()));
        }
        h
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
            return Err(invalid(format!("迅雷请求失败（HTTP {status}）：{text}")));
        }
        serde_json::from_str(&text).map_err(|_| invalid(format!("迅雷返回无效 JSON：{text}")))
    }

    async fn get_json(
        &self,
        url: &str,
        headers: &[(String, String)],
    ) -> Result<serde_json::Value> {
        let resp = self
            .headers(self.client.get(url), headers)
            .send()
            .await
            .map_err(map_send_err)?;
        let status = resp.status();
        let text = resp.text().await.map_err(map_send_err)?;
        if !status.is_success() {
            return Err(invalid(format!("迅雷请求失败（HTTP {status}）：{text}")));
        }
        serde_json::from_str(&text).map_err(|_| invalid(format!("迅雷返回无效 JSON：{text}")))
    }

    // ---------- 登录 ----------

    /// 通用登录 body（`loginBase(sequenceNo)`）。
    fn login_base(config: &ThunderConfig, sequence_no: &str) -> serde_json::Value {
        serde_json::json!({
            "protocolVersion": PROTOCOL_VERSION,
            "sequenceNo": sequence_no,
            "platformVersion": PLATFORM_VERSION,
            "isCompressed": "0",
            "appid": APP_ID,
            "clientVersion": CLIENT_VERSION,
            "peerID": config.peer_id,
            "appName": APP_NAME,
            "sdkVersion": SDK_VERSION,
            "devicesign": config.device_sign,
            "netWorkType": "WIFI",
            "providerName": "NONE",
            "deviceModel": "Android",
            "deviceName": "Android_Android",
            "OSVersion": "10",
            "hl": "zh-CN",
            "creditkey": "",
        })
    }

    /// 登录接口的成功判定（`Gx0()`）：`errorCode（或 error_code）== 0`，
    /// 否则抛 `errorDesc/errorMessage/error`。
    fn check_login_error(v: &serde_json::Value) -> Result<()> {
        let code = v
            .get("errorCode")
            .or_else(|| v.get("error_code"))
            .and_then(|c| c.as_i64())
            .unwrap_or(0);
        if code != 0 {
            let msg = v
                .get("errorDesc")
                .or_else(|| v.get("errorMessage"))
                .or_else(|| v.get("error"))
                .and_then(|m| m.as_str())
                .unwrap_or("迅雷登录失败")
                .to_string();
            return Err(invalid(msg));
        }
        Ok(())
    }

    /// 发码（sequenceNo `1000003`）：把 `creditkey/token/deviceid`
    /// 三个中间值写回 config（调用方存文件），返回更新后的 config。
    pub async fn send_sms(&self, config: &ThunderConfig, phone: &str) -> Result<ThunderConfig> {
        let phone = phone.trim();
        if !is_valid_phone(phone) {
            return Err(invalid("迅雷手机号格式不正确"));
        }
        let mut body = Self::login_base(config, "1000003");
        body["mobile"] = serde_json::Value::String(phone.to_string());
        body["register"] = serde_json::Value::String("0".to_string());
        let v = self
            .post_json(
                &format!("{XLUSER_BASE}/xluser.core.login/v3/sendsms"),
                &Self::login_headers(),
                body,
            )
            .await?;
        Self::check_login_error(&v)?;
        let data = v.get("data").cloned().unwrap_or(serde_json::Value::Null);
        let mut new_config = config.clone();
        new_config.mobile = phone.to_string();
        new_config.sms_credit_key = data
            .get("creditkey")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string();
        new_config.sms_token = data
            .get("token")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        new_config.sms_device_id = data
            .get("deviceid")
            .or_else(|| data.get("deviceId"))
            .and_then(|d| d.as_str())
            .unwrap_or("")
            .to_string();
        new_config.sms_time = now_ms();
        Ok(new_config)
    }

    /// 短信登录（sequenceNo `1000004`）+ 换 token：成功返回更新后的 config。
    pub async fn login_sms(&self, config: &ThunderConfig, phone: &str, code: &str) -> Result<ThunderConfig> {
        let phone = phone.trim();
        let code = code.trim();
        if !is_valid_phone(phone) {
            return Err(invalid("迅雷手机号格式不正确"));
        }
        if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            return Err(invalid("迅雷短信验证码是 6 位数字"));
        }
        if config.sms_credit_key.is_empty() || config.sms_token.is_empty() {
            return Err(invalid("请先发送验证码"));
        }
        let mut body = Self::login_base(config, "1000004");
        body["mobile"] = serde_json::Value::String(phone.to_string());
        body["creditkey"] = serde_json::Value::String(config.sms_credit_key.clone());
        body["token"] = serde_json::Value::String(config.sms_token.clone());
        body["smsCode"] = serde_json::Value::String(code.to_string());
        body["register"] = serde_json::Value::String("0".to_string());
        if !config.sms_device_id.is_empty() {
            body["devicesign"] = serde_json::Value::String(config.sms_device_id.clone());
        }
        let v = self
            .post_json(
                &format!("{XLUSER_BASE}/xluser.core.login/v3/smslogin"),
                &Self::login_headers(),
                body,
            )
            .await?;
        Self::check_login_error(&v)?;
        let session_id = v
            .get("sessionID")
            .or_else(|| v.get("session_id"))
            .and_then(|s| s.as_str())
            .ok_or_else(|| invalid("迅雷登录失败（没有返回登录令牌）"))?
            .to_string();
        // 换 token。
        let v2 = self
            .post_json(
                &format!("{XLUSER_BASE}/v1/auth/signin/token"),
                &Self::token_headers(config),
                serde_json::json!({
                    "client_id": CLIENT_ID,
                    "client_secret": CLIENT_SECRET,
                    "provider": "access_end_point_token",
                    "signin_token": session_id,
                }),
            )
            .await?;
        let data = v2.get("data").cloned().unwrap_or(serde_json::Value::Null);
        if let Some(err) = data.get("error").and_then(|e| e.as_str()) {
            let desc = data
                .get("error_description")
                .and_then(|d| d.as_str())
                .unwrap_or(err);
            return Err(invalid(format!("迅雷换 token 失败：{desc}")));
        }
        let mut new_config = config.clone();
        Self::save_token(&mut new_config, &data);
        Ok(new_config)
    }

    /// 保存 token（`saveToken(data)`）：`expireTime = Date.now() +
    /// Number(expires_in || 7200)*1000`，并回填三个 auth 常量。
    fn save_token(config: &mut ThunderConfig, data: &serde_json::Value) {
        config.access_token = data
            .get("access_token")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        config.refresh_token = data
            .get("refresh_token")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        config.token_type = data
            .get("token_type")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        config.user_id = data
            .get("user_id")
            .or_else(|| data.get("sub"))
            .and_then(|u| u.as_str())
            .unwrap_or("")
            .to_string();
        let expires_in = data
            .get("expires_in")
            .and_then(|e| e.as_i64())
            .unwrap_or(7200);
        config.expire_time = now_ms() + expires_in * 1000;
        config.auth_version = AUTH_VERSION.to_string();
        config.auth_package = AUTH_PACKAGE.to_string();
        config.auth_client_id = AUTH_CLIENT_ID.to_string();
    }

    /// token 刷新（`refresh(force)`）：设备无效 → false；未强制且
    /// `expireTime - 300*1000 > 现在` → 直接 true，不发请求；无
    /// refreshToken → false；否则换 token，失败 → false。
    pub async fn refresh(&self, config: &mut ThunderConfig, force: bool) -> bool {
        if !config.is_valid_device() {
            return false;
        }
        if !force && config.expire_time - REFRESH_EARLY_MS > now_ms() {
            return true;
        }
        if config.refresh_token.is_empty() {
            return false;
        }
        let v = self
            .post_json(
                &format!("{XLUSER_BASE}/v1/auth/token"),
                &Self::token_headers(config),
                serde_json::json!({
                    "client_id": CLIENT_ID,
                    "client_secret": CLIENT_SECRET,
                    "grant_type": "refresh_token",
                    "refresh_token": config.refresh_token,
                }),
            )
            .await;
        let Ok(v) = v else {
            return false;
        };
        let data = v.get("data").cloned().unwrap_or(serde_json::Value::Null);
        if data.get("error").is_some() {
            return false;
        }
        if data.get("access_token").and_then(|t| t.as_str()).is_none() {
            return false;
        }
        Self::save_token(config, &data);
        true
    }

    /// 鉴权头值（`authorization()`）：先刷新，失败抛“迅雷登录已失效，
    /// 请重新进行短信登录”，再返回 `"Bearer <accessToken>"`。
    pub async fn authorization(&self, config: &mut ThunderConfig) -> Result<String> {
        if !self.refresh(config, false).await {
            return Err(invalid("迅雷登录已失效，请重新进行短信登录"));
        }
        if config.access_token.is_empty() {
            return Err(invalid("迅雷登录已失效，请重新进行短信登录"));
        }
        Ok(format!("Bearer {}", config.access_token))
    }

    // ---------- captcha_token ----------

    /// 换 captcha_token（`captchaToken(action, {anonymous})`）：无则
    /// 返回空串且不抛错（调用方继续用空 token 请求）。
    pub async fn captcha_token(&self, config: &mut ThunderConfig, action: &str, anonymous: bool) -> String {
        let timestamp = now_ms().to_string();
        let sign = captcha_sign(&config.device_id, &timestamp);
        let user_id = if anonymous {
            String::new()
        } else {
            config.user_id.clone()
        };
        let body = serde_json::json!({
            "client_id": CLIENT_ID,
            "action": action,
            "device_id": config.device_id,
            "captcha_token": config.captcha_token,
            "meta": {
                "package_name": PACKAGE_NAME,
                "client_version": CLIENT_VERSION,
                "captcha_sign": sign,
                "timestamp": timestamp,
                "user_id": user_id,
            },
            "redirect_uri": "xlaccsdk01://xunlei.com/callback?state=harbor",
        });
        let headers = if anonymous {
            self.anonymous_api_headers(config)
        } else {
            self.api_headers(config)
        };
        let Ok(v) = self
            .post_json(
                &format!("{XLUSER_BASE}/v1/shield/captcha/init"),
                &headers,
                body,
            )
            .await
        else {
            return String::new();
        };
        let token = v
            .get("data")
            .and_then(|d| d.get("captcha_token"))
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        if !token.is_empty() {
            config.captcha_token = token.clone();
        }
        token
    }

    // ---------- 分享解析 ----------

    /// 解析迅雷分享链，返回可播地址。**必须转存 + 播后删除**：
    /// 列表匿名 → 转存到 Wexfnw → 等就绪 → `web_content_link` →
    /// 取到地址后删除转存件。每次播放都重新转存；成功地址缓存 10 分钟，
    /// 失败 15 秒内直接拒绝重试。
    pub async fn resolve_share(
        &self,
        share_url: &str,
        config: &mut ThunderConfig,
    ) -> Result<ResolvedPlay> {
        let (share_id, pass_code) = parse_share_url(share_url)
            .ok_or_else(|| invalid("不支持的迅雷分享链接"))?;
        // 1）缓存：失败 15 秒内直接拒绝；成功 10 分钟内直接用。
        let cache_key = format!("{share_id}#");
        let fail_at = {
            let g = self.fail_cache.lock().map_err(|_| invalid("迅雷缓存读取失败"))?;
            g.get(&cache_key).copied()
        };
        if let Some(t) = fail_at {
            if now_ms() / 1000 - t < FAIL_CACHE_TTL_SECS {
                return Err(invalid("上次转存失败，稍后再试"));
            }
        }
        // 2）登录态（刷新 token）。
        if !config.is_configured() {
            return Err(invalid("还没有登录迅雷，请先去配置中心使用手机号验证码登录"));
        }
        self.authorization(config).await?;
        // 3）列表（匿名），取首个可播文件。
        let (files, pass_code_token) = self.list_share(config, &share_id, &pass_code).await?;
        let file = files
            .into_iter()
            .next()
            .ok_or_else(|| invalid("迅雷分享里没有可播文件"))?;
        let cache_key = format!("{share_id}#{}", file.id);
        if let Some((url, exp)) = {
            let g = self.play_cache.lock().map_err(|_| invalid("迅雷缓存读取失败"))?;
            g.get(&cache_key).cloned()
        } {
            if now_ms() / 1000 < exp {
                return Ok(ResolvedPlay {
                    play_url: url.clone(),
                    download_url: url,
                    headers: play_headers(),
                });
            }
        }
        // 4）转存。
        let result = self
            .load_original(config, &share_id, &pass_code_token, &file)
            .await;
        match result {
            Ok(play_url) => {
                let exp = now_ms() / 1000 + PLAY_URL_TTL_SECS;
                if let Ok(mut g) = self.play_cache.lock() {
                    g.insert(cache_key, (play_url.clone(), exp));
                }
                Ok(ResolvedPlay {
                    play_url: play_url.clone(),
                    download_url: play_url,
                    headers: play_headers(),
                })
            }
            Err(e) => {
                if let Ok(mut g) = self.fail_cache.lock() {
                    g.insert(cache_key, now_ms() / 1000);
                }
                Err(e)
            }
        }
    }

    /// 分享列表（匿名）：取 `title`、`pass_code_token`（必填）、
    /// `files[]`、`next_page_token`，翻页直到无下一页/重复，最多 200 页。
    async fn list_share(
        &self,
        config: &mut ThunderConfig,
        share_id: &str,
        pass_code: &str,
    ) -> Result<(Vec<ShareFile>, String)> {
        let mut all = Vec::new();
        let mut pass_code_token = String::new();
        let mut page_token = String::new();
        let mut pages = 0;
        loop {
            let token = self
                .captcha_token(config, "GET:/drive/v1/share", true)
                .await;
            let mut cfg = config.clone();
            cfg.captcha_token = token;
            let url = format!(
                "{API_PAN_BASE}/drive/v1/share?share_id={}&pass_code={}&limit=999&page_token={}&thumbnail_size=SIZE_SMALL",
                urlencoding(&share_id),
                urlencoding(pass_code),
                urlencoding(&page_token),
            );
            let v = self
                .get_json(&url, &self.anonymous_api_headers(&cfg))
                .await?;
            // share_status 存在且 != "OK" → 抛 share_status_text。
            if let Some(status) = v.get("share_status").and_then(|s| s.as_str()) {
                if status != "OK" {
                    let msg = v
                        .get("share_status_text")
                        .and_then(|t| t.as_str())
                        .unwrap_or("分享链接失效或已取消")
                        .to_string();
                    return Err(invalid(msg));
                }
            }
            if pass_code_token.is_empty() {
                pass_code_token = v
                    .get("pass_code_token")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_string();
                if pass_code_token.is_empty() {
                    return Err(invalid("分享解析失败：没有返回 pass_code_token"));
                }
            }
            let files = v
                .get("files")
                .and_then(|f| f.as_array())
                .cloned()
                .unwrap_or_default();
            for item in &files {
                let kind = item.get("kind").and_then(|k| k.as_str()).unwrap_or("");
                let has_mime = item.get("mime_type").is_some();
                let id = item
                    .get("id")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let name = item
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let parent_id = item
                    .get("parent_id")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if kind == "drive#folder" || (!has_mime && !id.is_empty()) {
                    // 文件夹 → 递归列目录（深度 ≤4）。
                    if !id.is_empty() {
                        let sub = self
                            .list_folder(config, share_id, &pass_code_token, &id, 1)
                            .await?;
                        all.extend(sub);
                    }
                    continue;
                }
                if is_video_name(&name) && !id.is_empty() {
                    all.push(ShareFile {
                        id,
                        parent_id,
                    });
                }
            }
            let next = v
                .get("next_page_token")
                .or_else(|| v.get("page_token"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            pages += 1;
            if next.is_empty() || next == page_token || pages >= 200 {
                break;
            }
            page_token = next;
        }
        Ok((all, pass_code_token))
    }

    /// 分享目录（匿名）：每次先换新的匿名 captchaToken。
    async fn list_folder(
        &self,
        config: &mut ThunderConfig,
        share_id: &str,
        pass_code_token: &str,
        parent_id: &str,
        depth: usize,
    ) -> Result<Vec<ShareFile>> {
        Box::pin(self.list_folder_inner(config, share_id, pass_code_token, parent_id, depth)).await
    }

    async fn list_folder_inner(
        &self,
        config: &mut ThunderConfig,
        share_id: &str,
        pass_code_token: &str,
        parent_id: &str,
        depth: usize,
    ) -> Result<Vec<ShareFile>> {
        let mut out = Vec::new();
        if depth > 4 {
            return Ok(out);
        }
        let mut page_token = String::new();
        loop {
            let token = self
                .captcha_token(config, "GET:/drive/v1/share", true)
                .await;
            let mut cfg = config.clone();
            cfg.captcha_token = token;
            let url = format!(
                "{API_PAN_BASE}/drive/v1/share/detail?share_id={}&parent_id={}&pass_code_token={}&page_token={}&limit=30&scene=NORMAL&order=NAME_ASC_V2&thumbnail_size=SIZE_MEDIUM",
                urlencoding(share_id),
                urlencoding(parent_id),
                urlencoding(pass_code_token),
                urlencoding(&page_token),
            );
            let v = self
                .get_json(&url, &self.anonymous_api_headers(&cfg))
                .await?;
            let files = v
                .get("files")
                .and_then(|f| f.as_array())
                .cloned()
                .unwrap_or_default();
            for item in &files {
                let kind = item.get("kind").and_then(|k| k.as_str()).unwrap_or("");
                let has_mime = item.get("mime_type").is_some();
                let id = item
                    .get("id")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let name = item
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let pid = item
                    .get("parent_id")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if kind == "drive#folder" || (!has_mime && !id.is_empty()) {
                    if !id.is_empty() {
                        let sub = self
                            .list_folder(config, share_id, pass_code_token, &id, depth + 1)
                            .await?;
                        out.extend(sub);
                    }
                    continue;
                }
                if is_video_name(&name) && !id.is_empty() {
                    out.push(ShareFile {
                        id,
                        parent_id: pid,
                    });
                }
            }
            let next = v
                .get("next_page_token")
                .or_else(|| v.get("page_token"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            if next.is_empty() || next == page_token {
                break;
            }
            page_token = next;
        }
        Ok(out)
    }

    /// 播放（`loadOriginal`）：找/建 Wexfnw → 转存 → 等就绪 →
    /// 取 `web_content_link` → 删转存件（后台任务）。
    async fn load_original(
        &self,
        config: &mut ThunderConfig,
        share_id: &str,
        pass_code_token: &str,
        file: &ShareFile,
    ) -> Result<String> {
        // 找/建 Wexfnw 目录。
        let save_dir = self.find_or_create_save_folder(config).await?;
        // 换 USER_SECURITY_TOKEN 的 captchaToken。
        let token = self
            .captcha_token(config, "GET:/drive/v1/privilege/USER_SECURITY_TOKEN", false)
            .await;
        let mut cfg = config.clone();
        cfg.captcha_token = token;
        // 转存。
        let ancestor_ids: Vec<serde_json::Value> = if file.parent_id.is_empty() {
            vec![]
        } else {
            vec![serde_json::Value::String(file.parent_id.clone())]
        };
        let v = self
            .post_json(
                &format!("{API_PAN_BASE}/drive/v1/share/restore"),
                &self.api_headers(&cfg),
                serde_json::json!({
                    "parent_id": save_dir,
                    "share_id": share_id,
                    "pass_code_token": pass_code_token,
                    "ancestor_ids": ancestor_ids,
                    "file_ids": [file.id],
                    "specify_parent_id": true,
                }),
            )
            .await?;
        if let Some(status) = v.get("restore_status").and_then(|s| s.as_str()) {
            if status != "RESTORE_COMPLETE" {
                return Err(invalid(format!("迅雷转存失败：{status}")));
            }
        }
        if let Some(status) = v.get("share_status").and_then(|s| s.as_str()) {
            if status != "OK" {
                let msg = v
                    .get("share_status_text")
                    .and_then(|t| t.as_str())
                    .unwrap_or("分享链接失效或已取消")
                    .to_string();
                return Err(invalid(msg));
            }
        }
        // 转存后文件 id：多路径取，取不到轮询目录反查。
        let saved_id = self
            .extract_saved_file_id(&v)
            .or_else(|| None)
            .unwrap_or_default();
        let saved_id = if saved_id.is_empty() {
            self.poll_saved_file_id(config, &save_dir, share_id, &file.id)
                .await?
        } else {
            saved_id
        };
        // 等转存文件就绪。
        if !self.wait_saved_file_ready(config, &save_dir, &saved_id).await {
            return Err(invalid("迅雷转存文件未就绪"));
        }
        // 取播放地址。
        let play_url = self.file_detail_url(config, &saved_id).await?;
        // 删转存件（后台任务；取到地址后删，URL 是直链）。
        let client = self.clone();
        let mut cfg2 = config.clone();
        let saved_id2 = saved_id.clone();
        tokio::spawn(async move {
            let token = client
                .captcha_token(&mut cfg2, "POST:/drive/v1/files:batchDelete", false)
                .await;
            let mut cfg3 = cfg2.clone();
            cfg3.captcha_token = token;
            let _ = client
                .post_json(
                    &format!("{API_PAN_BASE}/drive/v1/files:batchDelete"),
                    &client.api_headers(&cfg3),
                    serde_json::json!({ "ids": [saved_id2], "space": "" }),
                )
                .await;
        });
        Ok(play_url)
    }

    /// 转存后文件 id 的多路径取（`IBt/Kx0`）：响应里 `para…` /
    /// `trace_file_ids` 或 `file_ids[0]` 等，对象/数组/字符串都兼容。
    fn extract_saved_file_id(&self, v: &serde_json::Value) -> Option<String> {
        // file_ids[0]
        if let Some(id) = v
            .get("file_ids")
            .and_then(|f| f.as_array())
            .and_then(|a| a.first())
            .and_then(|x| x.as_str())
        {
            if !id.is_empty() {
                return Some(id.to_string());
            }
        }
        // trace_file_ids[0]
        if let Some(id) = v
            .get("trace_file_ids")
            .and_then(|f| f.as_array())
            .and_then(|a| a.first())
            .and_then(|x| x.as_str())
        {
            if !id.is_empty() {
                return Some(id.to_string());
            }
        }
        // data.file_ids[0] / data.trace_file_ids[0]
        if let Some(data) = v.get("data") {
            if let Some(id) = data
                .get("file_ids")
                .and_then(|f| f.as_array())
                .and_then(|a| a.first())
                .and_then(|x| x.as_str())
            {
                if !id.is_empty() {
                    return Some(id.to_string());
                }
            }
            if let Some(id) = data
                .get("trace_file_ids")
                .and_then(|f| f.as_array())
                .and_then(|a| a.first())
                .and_then(|x| x.as_str())
            {
                if !id.is_empty() {
                    return Some(id.to_string());
                }
            }
        }
        // para… 开头的键（字符串值）
        if let Some(obj) = v.as_object() {
            for (k, val) in obj {
                if k.starts_with("para") {
                    if let Some(id) = val.as_str() {
                        if !id.is_empty() {
                            return Some(id.to_string());
                        }
                    }
                }
            }
        }
        None
    }

    /// 轮询目录反查转存后文件 id（`pollSavedFileId`）：15 次 × 300ms，
    /// 按 `source_file_id/source_id/original_file_id/file_id == shareFileId`
    /// 且 `source_share_id/share_id == shareId` 匹配；单文件时取唯一一项。
    async fn poll_saved_file_id(
        &self,
        config: &mut ThunderConfig,
        save_dir: &str,
        share_id: &str,
        share_file_id: &str,
    ) -> Result<String> {
        for _ in 0..15 {
            let files = self.list_drive_files(config, save_dir).await.unwrap_or_default();
            for item in &files {
                let fid = item
                    .get("file_id")
                    .or_else(|| item.get("id"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                let src = item
                    .get("source_file_id")
                    .or_else(|| item.get("source_id"))
                    .or_else(|| item.get("original_file_id"))
                    .or_else(|| item.get("file_id"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                let sshare = item
                    .get("source_share_id")
                    .or_else(|| item.get("share_id"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                if src == share_file_id && sshare == share_id && !fid.is_empty() {
                    return Ok(fid.to_string());
                }
            }
            if files.len() == 1 {
                if let Some(fid) = files[0]
                    .get("file_id")
                    .or_else(|| files[0].get("id"))
                    .and_then(|x| x.as_str())
                {
                    if !fid.is_empty() {
                        return Ok(fid.to_string());
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
        Err(invalid("迅雷转存后未找到文件"))
    }

    /// 列保存目录（`listDriveFiles`）。
    async fn list_drive_files(
        &self,
        config: &mut ThunderConfig,
        parent_id: &str,
    ) -> Result<Vec<serde_json::Value>> {
        let token = self
            .captcha_token(config, "GET:/drive/v1/files", false)
            .await;
        let mut cfg = config.clone();
        cfg.captcha_token = token;
        let filters = urlencoding("{\"trashed\":{\"eq\":false}}");
        let url = format!(
            "{API_PAN_BASE}/drive/v1/files?parent_id={}&page_token=&filters={}&with=public_share_tag&with=task&with_audit=true&scene=NORMAL&order=NAME_ASC_V2&thumbnail_size=SIZE_MEDIUM",
            urlencoding(parent_id),
            filters,
        );
        let v = self.get_json(&url, &self.api_headers(&cfg)).await?;
        Ok(v
            .get("files")
            .and_then(|f| f.as_array())
            .cloned()
            .unwrap_or_default())
    }

    /// 等转存文件就绪（`waitSavedFileReady`）：15 次 × 300ms 列保存目录，
    /// 直到转存文件出现。
    async fn wait_saved_file_ready(
        &self,
        config: &mut ThunderConfig,
        save_dir: &str,
        saved_id: &str,
    ) -> bool {
        for _ in 0..15 {
            let files = self.list_drive_files(config, save_dir).await.unwrap_or_default();
            if files.iter().any(|item| {
                item.get("file_id")
                    .or_else(|| item.get("id"))
                    .and_then(|x| x.as_str())
                    == Some(saved_id)
            }) {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
        false
    }

    /// 找/建 Wexfnw 目录（`findOrCreateSaveFolder`）。
    async fn find_or_create_save_folder(&self, config: &mut ThunderConfig) -> Result<String> {
        let token = self
            .captcha_token(config, "get:/drive/v1/files", false)
            .await;
        let mut cfg = config.clone();
        cfg.captcha_token = token;
        let filters = urlencoding("{\"phase\":{\"eq\":\"PHASE_TYPE_COMPLETE\"},\"trashed\":{\"eq\":false}}");
        let url = format!(
            "{API_PAN_BASE}/drive/v1/files?parent_id=&filters={}&with_audit=true&limit=999&page_token=&scene=NORMAL&order=NAME_ASC_V2&thumbnail_size=SIZE_MEDIUM",
            filters,
        );
        let v = self.get_json(&url, &self.api_headers(&cfg)).await?;
        let files = v
            .get("files")
            .and_then(|f| f.as_array())
            .cloned()
            .unwrap_or_default();
        for item in &files {
            let name = item.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let kind = item.get("kind").and_then(|k| k.as_str()).unwrap_or("");
            if name == "Wexfnw" && kind == "drive#folder" {
                if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
                    if !id.is_empty() {
                        return Ok(id.to_string());
                    }
                }
            }
        }
        // 没有则新建。
        let token2 = self
            .captcha_token(config, "POST:/drive/v1/files", false)
            .await;
        let mut cfg2 = config.clone();
        cfg2.captcha_token = token2;
        let v2 = self
            .post_json(
                &format!("{API_PAN_BASE}/drive/v1/files"),
                &self.api_headers(&cfg2),
                serde_json::json!({
                    "parent_id": "",
                    "name": "Wexfnw",
                    "kind": "drive#folder",
                    "space": "",
                }),
            )
            .await?;
        v2.get("file")
            .and_then(|f| f.get("id"))
            .or_else(|| v2.get("id"))
            .and_then(|x| x.as_str())
            .filter(|x| !x.is_empty())
            .map(|x| x.to_string())
            .ok_or_else(|| invalid("迅雷 Wexfnw 目录创建失败"))
    }

    /// 文件详情取播放地址（`fileDetail` + `TBt()`）：
    /// `file.web_content_link`，否则 `file.links["application/octet-stream"].url`。
    async fn file_detail_url(&self, config: &mut ThunderConfig, file_id: &str) -> Result<String> {
        let token = self
            .captcha_token(config, "GET:/drive/v1/files", false)
            .await;
        let mut cfg = config.clone();
        cfg.captcha_token = token;
        let url = format!("{API_PAN_BASE}/drive/v1/files/{file_id}?space&usage=PLAY");
        let v = self.get_json(&url, &self.api_headers(&cfg)).await?;
        let file = v.get("file").cloned().unwrap_or(v);
        if let Some(u) = file.get("web_content_link").and_then(|x| x.as_str()) {
            if !u.is_empty() {
                return Ok(u.to_string());
            }
        }
        if let Some(u) = file
            .get("links")
            .and_then(|l| l.get("application/octet-stream"))
            .and_then(|o| o.get("url"))
            .and_then(|x| x.as_str())
        {
            if !u.is_empty() {
                return Ok(u.to_string());
            }
        }
        Err(invalid("迅雷原画地址为空"))
    }
}

// ---------- 工具 ----------

/// 播放头：只有 UA（`AndroidDownloadManager`）。
fn play_headers() -> serde_json::Value {
    serde_json::json!({
        "User-Agent": PLAY_UA,
    })
}

/// URL 编码（query 参数值）。
fn urlencoding(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// 解析迅雷分享链（`Jx0` + `UBt`）：`(pan|www.pan).xunlei.com/s/<shareId>`
/// 取 shareId（`[A-Za-z0-9_-]+`，不区分大小写）；提取码先找 query 里的
/// `pwd=` 或 `password=`，再找 `提取码/访问码` 后跟的 4–8 位字母数字，
/// `decodeURIComponent`（失败用原值），无则 ""。
pub fn parse_share_url(url: &str) -> Option<(String, String)> {
    let re = regex::Regex::new(r"(?i)https?://(?:pan|www\.pan)\.xunlei\.com/s/([A-Za-z0-9_-]+)").ok()?;
    let share_id = re
        .captures(url)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())?;
    if share_id.is_empty() {
        return None;
    }
    let code = {
        let re2 = regex::Regex::new(r"[?&#](?:pwd|password)=([A-Za-z0-9]{4,8})").ok()?;
        re2.captures(url)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .or_else(|| {
                let re3 = regex::Regex::new(
                    r"(?:提取码|访问码)[:：=\s]*([A-Za-z0-9]{4,8})",
                )
                .ok()?;
                re3.captures(url)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str().to_string())
            })
            .unwrap_or_default()
    };
    // decodeURIComponent（失败用原值）。
    let code = url::form_urlencoded::byte_serialize(code.as_bytes()).collect::<String>();
    let decoded = percent_decode(&code);
    Some((share_id, decoded))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(n) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(n);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_share_url_cases() {
        assert_eq!(
            parse_share_url("https://pan.xunlei.com/s/abc123"),
            Some(("abc123".to_string(), "".to_string()))
        );
        assert_eq!(
            parse_share_url("https://www.pan.xunlei.com/s/xyz789?pwd=Ab12"),
            Some(("xyz789".to_string(), "Ab12".to_string()))
        );
        assert_eq!(
            parse_share_url("https://pan.xunlei.com/s/abc123 提取码：Wxyz"),
            Some(("abc123".to_string(), "Wxyz".to_string()))
        );
        assert_eq!(parse_share_url("https://example.com/s/abc"), None);
    }

    #[test]
    fn device_sign_and_captcha_sign_shape() {
        // deviceSign 形如 div101.<deviceId><32 位 hex>。
        let did = "a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6";
        let sign = device_sign(did);
        assert!(sign.starts_with(&format!("div101.{did}")));
        assert_eq!(sign.len(), "div101.".len() + 32 + 32);
        // captcha_sign 形如 1.<32 位 hex>，且随时间戳变化。
        let s1 = captcha_sign(did, "1760000000000");
        let s2 = captcha_sign(did, "1760000000001");
        assert!(s1.starts_with("1."));
        assert_eq!(s1.len(), 34);
        assert_ne!(s1, s2);
        // 同一输入确定。
        assert_eq!(captcha_sign(did, "1760000000000"), s1);
    }

    #[test]
    fn config_reset_device_shape() {
        let mut c = ThunderConfig::default();
        c.reset_device();
        assert!(c.is_valid_device());
        assert_eq!(c.device_id.len(), 32);
        assert_eq!(c.peer_id.len(), 32);
        assert!(c.device_sign.starts_with("div101."));
        assert!(!c.is_configured());
    }

    #[test]
    fn phone_validation_cases() {
        assert!(is_valid_phone("13812345678"));
        assert!(!is_valid_phone("1381234567"));
        assert!(!is_valid_phone("23812345678"));
    }
}
