//! 139 移动云盘客户端（WebHome 网盘，宿主侧实现，不走猫源）。
//!
//! 依据研究文档 `docs/research/webhome-pan-drives-research.md` §四 2.1–2.4
//! （牛二 bundle 的 139 客户端，配置对象与 `Gd/HH` 类，全部静态抠代码，
//! 未用真实请求验证——设备上以真实账号跑通之前都是“未验证”）。
//!
//! 登录只有手机号短信一条路（无账号密码、无扫码），分两条路：
//! - 免滑块：发码与登录都走 AES 加密（发码 AES-CBC，登录 AES-128-ECB +
//!   密文末 5 字节前移），四把 key 全写死在 bundle。
//! - 滑块：发码返回 captchaUrl，前端在 WebView 里打开
//!   `yun.139.com/fe/captcha/` 让人滑完，再把滑块页的三个头
//!   （x-DeviceInfo / x-yun-client-info / x-NationCode）回传给登录接口。
//!   宿主侧的滑块发码与滑块登录函数已写好，但 WebView 里收头这一步
//!   目前没有实现——滑块路在设备上还走不通，见 `SmsOutcome::Captcha`。
//!
//! 设备是随机生成的假 Android 机型（40 组表 + 16 字节随机 deviceId），
//! 一旦生成就不能换，否则 session 作废；存在 `webhome-pan-tokens.json`
//! 的 139 项 `device` 字段里。
//!
//! 分享解析：列表与极速地址匿名可跑；原画要登录（`redrUrl`），无转存。
//! 原画地址在 bundle 里是经自建代理返回的（`proxy:true`）；宿主侧没有
//! 那个代理，这里直接把 `redrUrl` 交给播放器（带极速同款播放头），
//! 设备上若播不动再处理。
//!
//! `ydyp_` 加密形分享链的 `J2e()` 解码被混淆、静态抠不出算法——
//! 这类链接目前不解析，调用方回落猫源 push / 浏览器。

use std::sync::Mutex;

use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::error::{PluginError, Result};

fn invalid(msg: impl Into<String>) -> PluginError {
    PluginError::invalid(msg.into())
}

/// wreq 发送失败映射（超时单独拎出来，其余包成 invalid）。
fn map_send_err(e: wreq::Error) -> PluginError {
    if e.is_timeout() {
        PluginError::timeout()
    } else {
        invalid(format!("139 请求失败：{e}"))
    }
}

// ---------- 常量（全部照抄 bundle，缺一把登录就走不通） ----------

/// 免滑块发码 AES key（24 字节 → aes-192-cbc）。
const NO_SLIDER_API_KEY: &str = "2olBaQGYnEKoStYomsd1n7ax";
/// 免滑块 puzzle 解密 AES key（16 字节 → aes-128-cbc）。
const NO_SLIDER_PUZZLE_KEY: &str = "CREATPUZZLE03F9A";
/// 免滑块登录 AES key（16 字节 → aes-128-ecb）。
const NO_SLIDER_LOGIN_KEY: &str = "gB^gGdQHX1l+XteY";
/// 滑块路登录响应解密 AES key（16 字节 → aes-128-ecb）。
const LOGIN_AES_KEY: &str = "qPqDw263XgFgL3u8";

const APP_VERSION: &str = "13.1.0";
const LOGIN_VERSION: &str = "30131040";
const APP_CHANNEL: &str = "10000023";
const CLIENT_TYPE: &str = "414";
/// token 刷新提前量（5 分钟）。
const REFRESH_EARLY_MS: i64 = 300_000;
/// 发码模式记录 TTL（30 分钟）。
const LOGIN_ATTEMPT_TTL_MS: i64 = 1_800_000;

/// 假机型表（bundle `q2e`，40 组：品牌、型号、Android 版本、屏幕分辨率）。
const DEVICE_TABLE: [(&str, &str, &str, &str); 40] = [
    ("OPPO", "PMT110", "android 16", "1080X2252"),
    ("OPPO", "PKH110", "android 15", "1240X2772"),
    ("OPPO", "PHZ110", "android 14", "1080X2412"),
    ("OPPO", "PGEM10", "android 13", "1440X3216"),
    ("OPPO", "CPH2521", "android 14", "1080X2400"),
    ("vivo", "V2303A", "android 15", "1260X2800"),
    ("vivo", "V2324A", "android 14", "1260X2800"),
    ("vivo", "V2241A", "android 13", "1080X2400"),
    ("vivo", "V2405A", "android 15", "1260X2800"),
    ("vivo", "V2338A", "android 14", "1080X2400"),
    ("iQOO", "V2304A", "android 14", "1260X2800"),
    ("iQOO", "V2329A", "android 15", "1440X3200"),
    ("iQOO", "V2232A", "android 13", "1080X2400"),
    ("Xiaomi", "2211133C", "android 14", "1220X2712"),
    ("Xiaomi", "23116PN5BC", "android 15", "1440X3200"),
    ("Xiaomi", "24031PN0DC", "android 14", "1200X2670"),
    ("Xiaomi", "2304FPN6DC", "android 13", "1080X2400"),
    ("Xiaomi", "2210132C", "android 13", "1080X2400"),
    ("Redmi", "23078RKD5C", "android 14", "1220X2712"),
    ("Redmi", "2311DRK48C", "android 14", "1080X2400"),
    ("Redmi", "22041216C", "android 13", "1080X2400"),
    ("Redmi", "24069RA21C", "android 15", "1220X2712"),
    ("HONOR", "PGT-AN10", "android 14", "1312X2848"),
    ("HONOR", "BVL-AN16", "android 15", "1280X2800"),
    ("HONOR", "MAG-AN00", "android 13", "1200X2664"),
    ("HONOR", "REA-AN00", "android 14", "1224X2700"),
    ("HONOR", "CLK-AN00", "android 13", "1080X2400"),
    ("HUAWEI", "BRA-AL00", "android 12", "1260X2800"),
    ("HUAWEI", "ALN-AL00", "android 12", "1212X2616"),
    ("HUAWEI", "ADY-AL00", "android 12", "1080X2388"),
    ("HUAWEI", "MNA-AL00", "android 12", "1200X2652"),
    ("OnePlus", "PJD110", "android 15", "1240X2772"),
    ("OnePlus", "PHB110", "android 14", "1240X2772"),
    ("OnePlus", "CPH2449", "android 13", "1440X3216"),
    ("realme", "RMX3708", "android 14", "1240X2772"),
    ("realme", "RMX3820", "android 13", "1080X2412"),
    ("realme", "RMX3852", "android 14", "1080X2400"),
    ("Meizu", "M2392", "android 14", "1080X2400"),
    ("Meizu", "M381Q", "android 13", "1080X2400"),
    ("ZTE", "A2024P", "android 13", "1116X2480"),
];

/// 视频后缀（bundle `jPt()`）。
const VIDEO_EXTS: [&str; 14] = [
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "ts", "m2ts", "iso", "mpg",
    "mpeg", "rmvb",
];

// ---------- AES（aes crate 手工 CBC/ECB + PKCS7；ecb crate 未引入） ----------

fn pkcs7_pad(data: &[u8]) -> Vec<u8> {
    let pad = 16 - (data.len() % 16);
    let mut out = data.to_vec();
    out.extend(std::iter::repeat(pad as u8).take(pad));
    out
}

fn pkcs7_unpad(mut data: Vec<u8>) -> Result<Vec<u8>> {
    let n = *data
        .last()
        .ok_or_else(|| invalid("139 AES 解密失败（空数据）"))? as usize;
    if n == 0
        || n > 16
        || data.len() < n
        || !data[data.len() - n..].iter().all(|&b| b as usize == n)
    {
        return Err(invalid("139 AES 解密失败（填充无效）"));
    }
    data.truncate(data.len() - n);
    Ok(data)
}

fn encrypt_block(key: &[u8], block: &mut [u8; 16]) {
    use aes::cipher::{BlockEncrypt, KeyInit};
    match key.len() {
        16 => {
            let c = aes::Aes128::new_from_slice(key).expect("139 AES key 长度无效");
            c.encrypt_block(block.into());
        }
        24 => {
            let c = aes::Aes192::new_from_slice(key).expect("139 AES key 长度无效");
            c.encrypt_block(block.into());
        }
        32 => {
            let c = aes::Aes256::new_from_slice(key).expect("139 AES key 长度无效");
            c.encrypt_block(block.into());
        }
        _ => panic!("139 AES key 长度无效"),
    }
}

fn decrypt_block(key: &[u8], block: &mut [u8; 16]) {
    use aes::cipher::{BlockDecrypt, KeyInit};
    match key.len() {
        16 => {
            let c = aes::Aes128::new_from_slice(key).expect("139 AES key 长度无效");
            c.decrypt_block(block.into());
        }
        24 => {
            let c = aes::Aes192::new_from_slice(key).expect("139 AES key 长度无效");
            c.decrypt_block(block.into());
        }
        32 => {
            let c = aes::Aes256::new_from_slice(key).expect("139 AES key 长度无效");
            c.decrypt_block(block.into());
        }
        _ => panic!("139 AES key 长度无效"),
    }
}

/// AES-CBC 加密（PKCS7 填充）。
fn aes_cbc_encrypt(key: &[u8], iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    let padded = pkcs7_pad(plaintext);
    let mut out = Vec::with_capacity(padded.len());
    let mut prev = *iv;
    for chunk in padded.chunks_exact(16) {
        let mut block = [0u8; 16];
        for i in 0..16 {
            block[i] = chunk[i] ^ prev[i];
        }
        encrypt_block(key, &mut block);
        out.extend_from_slice(&block);
        prev = block;
    }
    out
}

/// AES-CBC 解密（PKCS7 去填充）。
fn aes_cbc_decrypt(key: &[u8], iv: &[u8; 16], ciphertext: &[u8]) -> Result<Vec<u8>> {
    if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
        return Err(invalid("139 AES 解密失败（长度不是 16 的倍数）"));
    }
    let mut out = Vec::with_capacity(ciphertext.len());
    let mut prev = *iv;
    for chunk in ciphertext.chunks_exact(16) {
        let mut block = [0u8; 16];
        block.copy_from_slice(chunk);
        let orig = block;
        decrypt_block(key, &mut block);
        for i in 0..16 {
            block[i] ^= prev[i];
        }
        out.extend_from_slice(&block);
        prev = orig;
    }
    pkcs7_unpad(out)
}

/// AES-ECB 加密（PKCS7 填充）。
fn aes_ecb_encrypt(key: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let padded = pkcs7_pad(plaintext);
    let mut out = Vec::with_capacity(padded.len());
    for chunk in padded.chunks_exact(16) {
        let mut block = [0u8; 16];
        block.copy_from_slice(chunk);
        encrypt_block(key, &mut block);
        out.extend_from_slice(&block);
    }
    out
}

/// AES-ECB 解密（PKCS7 去填充）。
fn aes_ecb_decrypt(key: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>> {
    if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
        return Err(invalid("139 AES 解密失败（长度不是 16 的倍数）"));
    }
    let mut out = Vec::with_capacity(ciphertext.len());
    for chunk in ciphertext.chunks_exact(16) {
        let mut block = [0u8; 16];
        block.copy_from_slice(chunk);
        decrypt_block(key, &mut block);
        out.extend_from_slice(&block);
    }
    pkcs7_unpad(out)
}

/// 免滑块发码的加密体（`mx0()`）：AES-CBC，随机 16 字节 IV 前置，
/// `base64(IV + 密文)`；key 长度决定 128/192/256。
fn encrypt_sms_body(key: &str, plaintext: &[u8]) -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    let mut iv = [0u8; 16];
    rng.fill(&mut iv);
    let ct = aes_cbc_encrypt(key.as_bytes(), &iv, plaintext);
    let mut blob = iv.to_vec();
    blob.extend_from_slice(&ct);
    base64::engine::general_purpose::STANDARD.encode(blob)
}

/// 免滑块发码的响应解密（`gx0()`）：响应体本身是加密串（去引号后
/// base64 解码，前 16 字节是 IV）。
fn decrypt_sms_body(key: &str, body: &str) -> Result<serde_json::Value> {
    let s = body.trim().trim_matches('"');
    let raw = base64::engine::general_purpose::STANDARD
        .decode(s)
        .map_err(|_| invalid("139 短信响应解密失败（base64）"))?;
    if raw.len() <= 16 {
        return Err(invalid("139 短信响应解密失败（过短）"));
    }
    let mut iv = [0u8; 16];
    iv.copy_from_slice(&raw[..16]);
    let plain = aes_cbc_decrypt(key.as_bytes(), &iv, &raw[16..])?;
    serde_json::from_slice(&plain).map_err(|_| invalid("139 短信响应解密失败（JSON）"))
}

/// 登录加密（`CPt/NPt`）：AES-128-ECB，密文末 5 字节移到最前面，再转 hex。
fn encrypt_login_body(plaintext: &[u8]) -> String {
    let ct = aes_ecb_encrypt(NO_SLIDER_LOGIN_KEY.as_bytes(), plaintext);
    let n = ct.len();
    let mut moved = ct[n - 5..].to_vec();
    moved.extend_from_slice(&ct[..n - 5]);
    hex_encode(&moved)
}

/// 登录响应解密（`OPt/RPt`）：hex 解码，前 5 字节移到最后，AES-128-ECB 解密。
fn decrypt_login_body(hex_str: &str) -> Result<serde_json::Value> {
    let raw = hex_to_bytes(hex_str).ok_or_else(|| invalid("139 登录响应解密失败（hex）"))?;
    if raw.len() < 5 {
        return Err(invalid("139 登录响应解密失败（过短）"));
    }
    let mut moved = raw[5..].to_vec();
    moved.extend_from_slice(&raw[..5]);
    let plain = aes_ecb_decrypt(NO_SLIDER_LOGIN_KEY.as_bytes(), &moved)?;
    serde_json::from_slice(&plain).map_err(|_| invalid("139 登录响应解密失败（JSON）"))
}

/// 滑块路登录响应解密（`UPt()`）：密文是 hex，AES-128-ECB 解密。
fn decrypt_slider_login_body(hex_str: &str) -> Result<serde_json::Value> {
    let raw = hex_to_bytes(hex_str).ok_or_else(|| invalid("139 滑块登录响应解密失败（hex）"))?;
    let plain = aes_ecb_decrypt(LOGIN_AES_KEY.as_bytes(), &raw)?;
    serde_json::from_slice(&plain).map_err(|_| invalid("139 滑块登录响应解密失败（JSON）"))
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

fn hex_to_bytes(hex: &str) -> Option<Vec<u8>> {
    let bytes = hex.as_bytes();
    if bytes.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i + 1 < bytes.len() {
        let hi = (bytes[i] as char).to_digit(16)? as u8;
        let lo = (bytes[i + 1] as char).to_digit(16)? as u8;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Some(out)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn random_letters(n: usize) -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..n)
        .map(|_| (b'a' + rng.gen_range(0..26)) as char)
        .collect()
}

// ---------- 设备 ----------

/// 139 的假 Android 设备（`ix0()` 生成；一旦生成就不能换，否则 session 作废）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pan139Device {
    pub brand: String,
    pub model: String,
    pub os: String,
    pub screen: String,
    #[serde(rename = "appVersion")]
    pub app_version: String,
    #[serde(rename = "deviceId")]
    pub device_id: String,
    #[serde(rename = "deviceInfo")]
    pub device_info: String,
    #[serde(rename = "userAgent")]
    pub user_agent: String,
    #[serde(rename = "createdAt")]
    pub created_at: i64,
}

impl Pan139Device {
    /// 随机生成一台设备（40 组表随机挑 + 16 字节随机 deviceId，大写 hex）。
    pub fn generate() -> Self {
        use rand::Rng;
        let mut rng = rand::thread_rng();
        let (brand, model, os, screen) =
            DEVICE_TABLE[rng.gen_range(0..DEVICE_TABLE.len())];
        let mut id_bytes = [0u8; 16];
        rng.fill(&mut id_bytes);
        let device_id = hex_encode(&id_bytes).to_uppercase();
        let device_info = [
            "1",
            "127.0.0.1",
            "1",
            APP_VERSION,
            brand,
            model,
            &device_id,
            "02-00-00-00-00-00",
            os,
            screen,
            "zh",
            "",
            "",
            "",
            "000",
            "0",
            "",
        ]
        .join("|");
        let user_agent = format!("android|{model}|{os}|mCloud{APP_VERSION}-000");
        Self {
            brand: brand.to_string(),
            model: model.to_string(),
            os: os.to_string(),
            screen: screen.to_string(),
            app_version: APP_VERSION.to_string(),
            device_id,
            device_info,
            user_agent,
            created_at: now_ms(),
        }
    }

    pub fn from_json(s: &str) -> Option<Self> {
        serde_json::from_str(s).ok()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// 通用头（`WH()`）：x-NationCode、x-yun-net-type、x-yun-user-agent、
    /// x-DeviceInfo、x-yun-client-info、x-yun-app-channel、x-huawei-channelSrc、
    /// Content-Type、x-MM-Source 000、Accept-Language、x-SvcType。
    fn wh_headers(&self) -> Vec<(String, String)> {
        vec![
            ("x-NationCode".into(), "+86".into()),
            ("x-yun-net-type".into(), "1".into()),
            ("x-yun-user-agent".into(), self.user_agent.clone()),
            ("Connection".into(), "keep-alive".into()),
            ("x-NetType".into(), "1".into()),
            ("x-DeviceInfo".into(), self.device_info.clone()),
            ("x-yun-client-info".into(), self.device_info.clone()),
            ("x-yun-app-channel".into(), APP_CHANNEL.into()),
            ("x-huawei-channelSrc".into(), APP_CHANNEL.into()),
            ("Content-Type".into(), "application/json; charset=utf-8".into()),
            ("x-MM-Source".into(), "000".into()),
            ("Accept-Language".into(), "zh-CN".into()),
            ("x-SvcType".into(), "1".into()),
        ]
    }

    /// 短信/登录头（`zR()`）：在 WH 基础上把 deviceInfo 里的 `|000|0|` 换成
    /// `|032|0|`、userAgent 里 `-000` 换成 `-032`，x-MM-Source 改 032，
    /// 加 hcy-cool-flag、User-Agent okhttp、Content-Type 大写 UTF-8。
    fn zr_headers(&self) -> Vec<(String, String)> {
        let di = self.device_info.replace("|000|0|", "|032|0|");
        let ua = self.user_agent.replace("-000", "-032");
        let mut h = self.wh_headers();
        for (k, v) in h.iter_mut() {
            match k.as_str() {
                "x-DeviceInfo" | "x-yun-client-info" => *v = di.clone(),
                "x-yun-user-agent" => *v = ua.clone(),
                "x-MM-Source" => *v = "032".into(),
                "Content-Type" => *v = "application/json; charset=UTF-8".into(),
                _ => {}
            }
        }
        h.push(("hcy-cool-flag".into(), "1".into()));
        h.push(("User-Agent".into(), "okhttp/4.12.0".into()));
        h
    }
}

// ---------- session ----------

/// 139 登录 session（存 `webhome-pan-tokens.json` 的 139 项 `cookie` 字段，
/// 是一段 JSON 字符串；`cookie` 字段名只是沿用，其它盘存 Cookie、139 存 session）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pan139Session {
    pub account: String,
    pub phone: String,
    #[serde(rename = "userDomainId")]
    pub user_domain_id: String,
    pub token: String,
    /// `Authorization: Basic base64("mobile:<手机号>:<token>")`
    #[serde(rename = "authorization")]
    pub authorization: String,
    /// x-yun-uni = userDomainId
    #[serde(rename = "x-yun-uni")]
    pub x_yun_uni: String,
    /// 解密后的登录返回全量。
    #[serde(default, rename = "loginData")]
    pub login_data: serde_json::Value,
    #[serde(rename = "savedAt")]
    pub saved_at: i64,
    #[serde(default, rename = "refreshedAt")]
    pub refreshed_at: Option<i64>,
    #[serde(default, rename = "tokenExpireTime")]
    pub token_expire_time: Option<i64>,
}

impl Pan139Session {
    fn from_login(phone: &str, login: &serde_json::Value) -> Result<Self> {
        let token = login
            .get("token")
            .or_else(|| login.get("authToken"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| invalid("139 登录成功但缺少 token"))?
            .to_string();
        let user_domain_id = login
            .get("userDomainId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| invalid("139 登录成功但缺少 userDomainId"))?
            .to_string();
        let account = login
            .get("account")
            .and_then(|v| v.as_str())
            .unwrap_or(phone)
            .to_string();
        let authorization = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("mobile:{phone}:{token}"))
        );
        Ok(Self {
            account,
            phone: phone.to_string(),
            user_domain_id: user_domain_id.clone(),
            token,
            authorization,
            x_yun_uni: user_domain_id,
            login_data: login.clone(),
            saved_at: now_ms(),
            refreshed_at: None,
            token_expire_time: None,
        })
    }

    pub fn from_json(s: &str) -> Option<Self> {
        serde_json::from_str(s).ok()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// 有效判定（`Y1()`）：Authorization 与 x-yun-uni 都非空。
    pub fn is_valid(&self) -> bool {
        !self.authorization.trim().is_empty() && !self.x_yun_uni.trim().is_empty()
    }

    /// 快过期判定（`QR()`）：过期时间 ≤ 现在 + 5 分钟。算不出过期时间时
    /// 返回 false（默认未过期，靠请求失败再说）。
    pub fn is_near_expiry(&self) -> bool {
        let Some(exp_ms) = self.expire_ms() else {
            return false;
        };
        exp_ms <= now_ms() + REFRESH_EARLY_MS
    }

    /// 过期时间（毫秒）：先看 expiresAt/expireAt/tokenExpiresAt（毫秒/秒自适应），
    /// 再看 tokenExpireTime/expireTime（>1e9 当绝对毫秒，否则当秒数加
    /// refreshedAt/savedAt），再看 token 按竖线切的第 4 段，最后 JWT 解 exp。
    fn expire_ms(&self) -> Option<i64> {
        let login = &self.login_data;
        for key in ["expiresAt", "expireAt", "tokenExpiresAt"] {
            if let Some(v) = login.get(key).and_then(|v| v.as_i64()) {
                return Some(if v < 100_000_000_000 { v * 1000 } else { v });
            }
        }
        if let Some(v) = self.token_expire_time {
            return Some(v);
        }
        for key in ["tokenExpireTime", "expireTime"] {
            if let Some(v) = login.get(key).and_then(|v| v.as_i64()) {
                if v > 1_000_000_000 {
                    return Some(v);
                }
                let base = self.refreshed_at.unwrap_or(self.saved_at);
                return Some(base + v * 1000);
            }
        }
        // token 按竖线切，第 4 段是时间戳。
        let parts: Vec<&str> = self.token.split('|').collect();
        if parts.len() > 3 {
            if let Ok(v) = parts[3].parse::<i64>() {
                return Some(if v < 100_000_000_000 { v * 1000 } else { v });
            }
        }
        // JWT 解 exp。
        let segs: Vec<&str> = self.token.split('.').collect();
        if segs.len() == 3 {
            if let Ok(raw) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(segs[1]) {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw) {
                    if let Some(exp) = v.get("exp").and_then(|e| e.as_i64()) {
                        return Some(exp * 1000);
                    }
                }
            }
        }
        None
    }
}

// ---------- 发码结果 ----------

/// 发码结果：已发送，或触发滑块（返回滑块页 URL；滑块路在宿主侧目前
/// 只能发码，滑完收头那一步还没实现，见模块头注释）。
pub enum SmsOutcome {
    Sent,
    Captcha { captcha_url: String },
}

// ---------- 分享解析结果 ----------

/// 分享里找到的可播文件。
#[derive(Debug, Clone)]
pub struct Pan139File {
    pub content_id: String,
    pub path: String,
    pub name: String,
    /// 列表时已拿到的四档地址（presentUURL/HURL/URL/LURL）。
    pub present_u: Option<String>,
    pub present_h: Option<String>,
    pub present: Option<String>,
    pub present_l: Option<String>,
}

impl Pan139File {
    /// 取最高档（`wv()`：U > H > 标清 > 流畅）。
    fn best_present(&self) -> Option<String> {
        self.present_u
            .clone()
            .or_else(|| self.present_h.clone())
            .or_else(|| self.present.clone())
            .or_else(|| self.present_l.clone())
    }
}

/// 解析出的播放地址（play_url 与 download_url 同值；139 只给直链）。
pub struct ResolvedPlay {
    pub play_url: String,
    pub download_url: String,
    pub headers: serde_json::Value,
}

// ---------- 客户端 ----------

pub struct Pan139Client {
    client: wreq::Client,
    /// 发码时记的模式（"no_slider" / "slider"）与发码时间（毫秒），
    /// 登录时按此二选一；过期/无记录默认免滑块。
    login_attempt: Mutex<Option<(String, i64)>>,
}

impl Pan139Client {
    pub fn new() -> Self {
        Self {
            client: wreq::Client::builder()
                .no_proxy()
                .build()
                .expect("139 client 构建失败"),
            login_attempt: Mutex::new(None),
        }
    }

    fn headers(&self, req: wreq::RequestBuilder, headers: &[(String, String)]) -> wreq::RequestBuilder {
        let mut r = req;
        for (k, v) in headers {
            r = r.header(k.as_str(), v.as_str());
        }
        r
    }

    fn post_json(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: serde_json::Value,
    ) -> wreq::RequestBuilder {
        self.headers(
            self.client.post(url).json(&body),
            headers,
        )
    }

    async fn ok_text(resp: wreq::Response) -> Result<String> {
        let status = resp.status();
        let text = resp.text().await.map_err(map_send_err)?;
        if !status.is_success() {
            return Err(invalid(format!("139 请求失败（HTTP {status}）：{text}")));
        }
        Ok(text)
    }
}

impl Pan139Client {
    // ---------- 短信发码 ----------

    /// 发短信验证码（`Gd.sendSms`）：先走免滑块（AES-CBC 三步），
    /// 触发风控（code 200059554 / captchaType==2 / 文案含滑块）时
    /// 改走滑块路发码；滑块路仍触发滑块时返回 Captcha（滑块页 URL）。
    pub async fn send_sms(&self, device: &Pan139Device, phone: &str) -> Result<SmsOutcome> {
        let phone = phone.trim();
        if !is_valid_phone(phone) {
            return Err(invalid("139 手机号格式不正确"));
        }
        match self.send_sms_no_slider(device, phone).await {
            Ok(()) => {
                self.record_attempt("no_slider");
                Ok(SmsOutcome::Sent)
            }
            Err(e) if is_risk_error(&e) => {
                // 免滑块被风控，改走滑块路发码。
                match self.send_sms_slider(device, phone).await? {
                    SmsOutcome::Sent => {
                        self.record_attempt("slider");
                        Ok(SmsOutcome::Sent)
                    }
                    SmsOutcome::Captcha { captcha_url } => Ok(SmsOutcome::Captcha { captcha_url }),
                }
            }
            Err(e) => Err(e),
        }
    }

    fn record_attempt(&self, mode: &str) {
        if let Ok(mut g) = self.login_attempt.lock() {
            *g = Some((mode.to_string(), now_ms()));
        }
    }

    fn attempt_mode(&self) -> Option<String> {
        let g = self.login_attempt.lock().ok()?;
        let (mode, at) = g.as_ref()?;
        if now_ms() - *at > LOGIN_ATTEMPT_TTL_MS {
            return None;
        }
        Some(mode.clone())
    }

    /// 免滑块发码（`cx0()`，三步，全部 AES-CBC 加密体）：
    /// 1）预验证发码；2）取 puzzle；3）puzzle 解密后正式发码。
    async fn send_sms_no_slider(&self, device: &Pan139Device, phone: &str) -> Result<()> {
        let headers = device.zr_headers();
        let url = "https://user-njs.yun.139.com/user/sms/getSmsCode";
        // 1）预验证。
        let body1 = serde_json::json!({
            "clientType": CLIENT_TYPE,
            "mode": "0",
            "phoneNumber": phone,
            "random": random_letters(6),
            "reqType": "3",
        });
        let enc1 = encrypt_sms_body(NO_SLIDER_API_KEY, body1.to_string().as_bytes());
        let resp1 = self
            .headers(self.client.post(url), &headers)
            .body(enc1)
            .send()
            .await.map_err(map_send_err)?;
        let text1 = Self::ok_text(resp1).await?;
        let v1 = decrypt_sms_body(NO_SLIDER_API_KEY, &text1)?;
        check_sms_success(&v1)?;
        // 2）取 puzzle。
        let body2 = serde_json::json!({ "account": phone, "type": "2" });
        let enc2 = encrypt_sms_body(NO_SLIDER_API_KEY, body2.to_string().as_bytes());
        let resp2 = self
            .headers(
                self.client
                    .post("https://user-njs.yun.139.com/user/verfycode"),
                &headers,
            )
            .body(enc2)
            .send()
            .await.map_err(map_send_err)?;
        let text2 = Self::ok_text(resp2).await?;
        let v2 = decrypt_sms_body(NO_SLIDER_API_KEY, &text2)?;
        let puzzle_left = v2
            .get("data")
            .and_then(|d| d.get("puzzleLeft"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| invalid("139 接口未返回 puzzleLeft"))?;
        // 3）puzzle 解密（AES-CBC，noSliderPuzzleKey），正式发码。
        let puzzle_plain = {
            let raw = base64::engine::general_purpose::STANDARD
                .decode(puzzle_left)
                .map_err(|_| invalid("139 puzzle 解密失败（base64）"))?;
            if raw.len() <= 16 {
                return Err(invalid("139 puzzle 解密失败（过短）"));
            }
            let mut iv = [0u8; 16];
            iv.copy_from_slice(&raw[..16]);
            let plain = aes_cbc_decrypt(NO_SLIDER_PUZZLE_KEY.as_bytes(), &iv, &raw[16..])?;
            String::from_utf8(plain).map_err(|_| invalid("139 puzzle 解密失败（UTF-8）"))?
        };
        let puzzle_enc = encrypt_sms_body(NO_SLIDER_PUZZLE_KEY, puzzle_plain.as_bytes());
        let body3 = serde_json::json!({
            "clientType": CLIENT_TYPE,
            "mode": "0",
            "phoneNumber": phone,
            "puzzleVerfycode": puzzle_enc,
            "random": random_letters(6),
            "reqType": "3",
        });
        let enc3 = encrypt_sms_body(NO_SLIDER_API_KEY, body3.to_string().as_bytes());
        let resp3 = self
            .headers(self.client.post(url), &headers)
            .body(enc3)
            .send()
            .await.map_err(map_send_err)?;
        let text3 = Self::ok_text(resp3).await?;
        let v3 = decrypt_sms_body(NO_SLIDER_API_KEY, &text3)?;
        check_sms_success(&v3)?;
        Ok(())
    }

    /// 滑块路发码（`sendSliderSms`，明文 JSON）：成功返回 Sent；
    /// 触发滑块返回 Captcha（滑块页 URL）；其它失败抛错。
    async fn send_sms_slider(&self, device: &Pan139Device, phone: &str) -> Result<SmsOutcome> {
        let headers = device.wh_headers();
        let body = serde_json::json!({
            "clientType": CLIENT_TYPE,
            "mode": "0",
            "phoneNumber": phone,
            "random": "pcpuzh",
            "reqType": "3",
        });
        let resp = self
            .post_json(
                "https://user-njs.yun.139.com/user/sms/getSmsCode",
                &headers,
                body,
            )
            .send()
            .await.map_err(map_send_err)?;
        let text = Self::ok_text(resp).await?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| invalid("139 滑块发码响应解析失败"))?;
        if v.get("success").and_then(|x| x.as_bool()).unwrap_or(false) {
            return Ok(SmsOutcome::Sent);
        }
        if is_risk_response(&v) {
            let captcha_url = slider_captcha_url(device, phone);
            return Ok(SmsOutcome::Captcha { captcha_url });
        }
        Err(invalid(format!(
            "139 验证码发送失败：{}",
            v.get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("未知错误")
        )))
    }

    // ---------- 短信登录 ----------

    /// 短信验证码登录（`Gd.login`）：按发码时记的模式二选一
    /// （过期/无记录默认免滑块；传了 login_headers 强制走滑块路）。
    /// 滑块路的 login_headers 是滑块页回传的三个头
    /// （x-DeviceInfo / x-yun-client-info / x-NationCode）。
    pub async fn login(
        &self,
        device: &Pan139Device,
        phone: &str,
        code: &str,
        login_headers: Option<&[(String, String)]>,
    ) -> Result<Pan139Session> {
        let phone = phone.trim();
        let code = code.trim();
        if !is_valid_phone(phone) {
            return Err(invalid("139 手机号格式不正确"));
        }
        if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            return Err(invalid("139 短信验证码是 6 位数字"));
        }
        let mode = if login_headers.is_some() {
            "slider".to_string()
        } else {
            self.attempt_mode().unwrap_or_else(|| "no_slider".to_string())
        };
        let login_value = if mode == "slider" {
            self.login_slider(device, phone, code, login_headers.unwrap_or(&[]))
                .await?
        } else {
            self.login_no_slider(device, phone, code).await?
        };
        let session = Pan139Session::from_login(phone, &login_value)?;
        // 登录成功清掉发码记录。
        if let Ok(mut g) = self.login_attempt.lock() {
            *g = None;
        }
        Ok(session)
    }

    /// 免滑块登录（`ux0()`）：AES-128-ECB + 末 5 字节前移 + hex，
    /// 头是 zR 去掉 hcy-cool-flag。
    async fn login_no_slider(
        &self,
        device: &Pan139Device,
        phone: &str,
        code: &str,
    ) -> Result<serde_json::Value> {
        let mut headers = device.zr_headers();
        headers.retain(|(k, _)| k != "hcy-cool-flag");
        let body = serde_json::json!({
            "clienttype": CLIENT_TYPE,
            "cpid": "58",
            "dycpwd": code,
            "extInfo": { "ifOpenAccount": "1" },
            "loginMode": "1",
            "msisdn": phone,
            "pintype": "8",
            "version": LOGIN_VERSION,
        });
        let enc = encrypt_login_body(body.to_string().as_bytes());
        let resp = self
            .headers(
                self.client
                    .post("https://user-njs.yun.139.com/user/thirdlogin"),
                &headers,
            )
            .body(enc)
            .send()
            .await.map_err(map_send_err)?;
        let text = Self::ok_text(resp).await?;
        let outer: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| invalid("139 登录响应解析失败"))?;
        let data = outer
            .get("data")
            .and_then(|d| d.as_str())
            .ok_or_else(|| invalid("139 登录失败（无 data）"))?;
        let v = decrypt_login_body(data)?;
        check_login_success(&v)?;
        Ok(v)
    }

    /// 滑块路登录（`sliderLogin()`，明文 JSON）：头是 WH + 滑块页回传的
    /// 三个头（`FPt()` 只取 x-DeviceInfo / x-yun-client-info / x-NationCode）。
    async fn login_slider(
        &self,
        device: &Pan139Device,
        phone: &str,
        code: &str,
        login_headers: &[(String, String)],
    ) -> Result<serde_json::Value> {
        let mut headers = device.wh_headers();
        for (k, v) in login_headers {
            if matches!(
                k.as_str(),
                "x-DeviceInfo" | "x-yun-client-info" | "x-NationCode"
            ) {
                headers.retain(|(hk, _)| hk != k);
                headers.push((k.clone(), v.clone()));
            }
        }
        let body = serde_json::json!({
            "clienttype": CLIENT_TYPE,
            "cpid": "58",
            "dycpwd": code,
            "extInfo": { "ifOpenAccount": "1" },
            "loginMode": "1",
            "msisdn": phone,
            "pintype": "8",
            "version": LOGIN_VERSION,
        });
        let resp = self
            .post_json(
                "https://user-njs.yun.139.com/user/thirdlogin",
                &headers,
                body,
            )
            .send()
            .await.map_err(map_send_err)?;
        let text = Self::ok_text(resp).await?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| invalid("139 滑块登录响应解析失败"))?;
        let ok = v.get("success").and_then(|x| x.as_bool()).unwrap_or(false);
        if !ok {
            return Err(invalid(format!(
                "139 登录失败：{}",
                v.get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("未知错误")
            )));
        }
        let data = v
            .get("data")
            .and_then(|d| d.as_str())
            .ok_or_else(|| invalid("139 滑块登录失败（data 不是加密串）"))?;
        let plain = decrypt_slider_login_body(data)?;
        check_login_success(&plain)?;
        Ok(plain)
    }

    // ---------- token 刷新与有效性 ----------

    /// 刷新 token（`refresh()`）：`POST /user/auth/refreshToken`，
    /// 成功用新 token 重拼 session（`tokenExpireTime`、`refreshedAt` 更新）。
    pub async fn refresh(
        &self,
        device: &Pan139Device,
        session: &Pan139Session,
    ) -> Result<Pan139Session> {
        let mut headers = vec![
            ("Content-Type".to_string(), "application/json; charset=UTF-8".to_string()),
            ("x-yun-api-version".to_string(), "v1".to_string()),
            ("x-yun-net-type".to_string(), "1".to_string()),
            ("x-yun-client-info".to_string(), device.device_info.clone()),
            ("x-yun-svc-type".to_string(), "1".to_string()),
            ("x-yun-module-type".to_string(), "100".to_string()),
            ("x-yun-device-id".to_string(), device.device_info.clone()),
            ("x-yun-user-agent".to_string(), device.user_agent.clone()),
            ("x-yun-app-channel".to_string(), APP_CHANNEL.to_string()),
            ("Accept-Language".to_string(), "zh-CN".to_string()),
            ("x-yun-uni".to_string(), session.x_yun_uni.clone()),
            ("Authorization".to_string(), session.authorization.clone()),
        ];
        headers.retain(|(k, _)| k != "x-yun-device-id");
        headers.push(("x-yun-device-id".to_string(), device.device_info.clone()));
        let resp = self
            .post_json(
                "https://user-njs.yun.139.com/user/auth/refreshToken",
                &headers,
                serde_json::json!({ "clientType": CLIENT_TYPE }),
            )
            .send()
            .await.map_err(map_send_err)?;
        let text = Self::ok_text(resp).await?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| invalid("139 刷新 token 响应解析失败"))?;
        let ok = v.get("success").and_then(|x| x.as_bool()).unwrap_or(false);
        let token = v
            .get("data")
            .and_then(|d| d.get("token"))
            .and_then(|t| t.as_str())
            .unwrap_or("");
        if !ok || token.is_empty() {
            return Err(invalid("139 刷新 token 失败"));
        }
        let mut new_session = session.clone();
        new_session.token = token.to_string();
        new_session.authorization = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD
                .encode(format!("mobile:{}:{}", session.phone, token))
        );
        new_session.token_expire_time = v
            .get("data")
            .and_then(|d| d.get("expireTime"))
            .and_then(|e| e.as_i64());
        new_session.refreshed_at = Some(now_ms());
        Ok(new_session)
    }

    /// 登录态检查（`checkLogin()`）：有 session 且有效 → 快过期先尝试刷新
    /// （失败只记不抛，继续用旧 session）→ 返回 true；否则 false。
    pub async fn check_login(&self, device: &Pan139Device, session: &Pan139Session) -> bool {
        if !session.is_valid() {
            return false;
        }
        if session.is_near_expiry() {
            if let Ok(new_session) = self.refresh(device, session).await {
                let _ = new_session;
                return true;
            }
        }
        true
    }

    /// 每次分享原画/个人盘操作前调用（`ensureSession()`）：无 session 抛
    /// “请先登录”；快过期先刷新（失败则用旧 session 再试）；仍无效抛
    /// “登录已失效，请重新登录”。返回可用的 session（刷新过的是新 session）。
    pub async fn ensure_session(
        &self,
        device: &Pan139Device,
        session: Option<&Pan139Session>,
    ) -> Result<Pan139Session> {
        let Some(session) = session else {
            return Err(invalid("请先在配置中心登录移动云盘"));
        };
        if !session.is_valid() {
            return Err(invalid("登录已失效，请重新登录"));
        }
        if session.is_near_expiry() {
            if let Ok(new_session) = self.refresh(device, session).await {
                return Ok(new_session);
            }
        }
        Ok(session.clone())
    }

    // ---------- 分享解析 ----------

    /// 解析 139 分享链，返回可播地址。原画优先（要登录，`redrUrl`）；
    /// 无 session 或原画失败时回落极速（匿名，四档取最高）。
    /// `ydyp_` 加密形链接目前不解析（J2e 未还原），返回 None。
    pub async fn resolve_share(
        &self,
        device: &Pan139Device,
        share_url: &str,
        session: Option<&Pan139Session>,
    ) -> Option<ResolvedPlay> {
        let (share_id, pass_code) = parse_share_url(share_url)?;
        let files = self.list_media_files(&share_id, &pass_code).await.ok()?;
        let file = files.into_iter().next()?;
        // 原画（要登录）。
        if let Some(session) = session {
            if let Ok(session) = self.ensure_session(device, Some(session)).await {
                if let Ok(url) = self
                    .original_url(device, &session, &share_id, &pass_code, &file)
                    .await
                {
                    return Some(ResolvedPlay {
                        play_url: url.clone(),
                        download_url: url,
                        headers: play_headers(),
                    });
                }
            }
        }
        // 极速（匿名）。
        let url = self
            .speed_url(&share_id, &pass_code, &file)
            .await
            .ok()?;
        Some(ResolvedPlay {
            play_url: url.clone(),
            download_url: url,
            headers: play_headers(),
        })
    }

    /// 递归列目录（`listDirectory`，pCaID 从 "root" 开始，深度 ≤4，
    /// 每目录最多 50 页，每页 200 条；列表不需要登录）。
    async fn list_media_files(&self, share_id: &str, pass_code: &str) -> Result<Vec<Pan139File>> {
        let mut out = Vec::new();
        self.list_dir_recursive(share_id, pass_code, "root", 0, &mut out)
            .await?;
        Ok(out)
    }

    async fn list_dir_recursive(
        &self,
        share_id: &str,
        pass_code: &str,
        p_ca_id: &str,
        depth: usize,
        out: &mut Vec<Pan139File>,
    ) -> Result<()> {
        Box::pin(self.list_dir_recursive_inner(share_id, pass_code, p_ca_id, depth, out)).await
    }

    async fn list_dir_recursive_inner(
        &self,
        share_id: &str,
        pass_code: &str,
        p_ca_id: &str,
        depth: usize,
        out: &mut Vec<Pan139File>,
    ) -> Result<()> {
        if depth > 4 {
            return Ok(());
        }
        let mut page = 0;
        loop {
            let (files, dirs) = self
                .load_page(share_id, pass_code, p_ca_id, page)
                .await?;
            let total = files.len() + dirs.len();
            out.extend(files);
            for dir in dirs {
                // 递归进子目录（depth+1）。
                self.list_dir_recursive(share_id, pass_code, &dir, depth + 1, out)
                    .await?;
            }
            if total < 200 || page >= 49 {
                break;
            }
            page += 1;
        }
        Ok(())
    }

    /// 一页分享列表（`loadPage()`）：POST getOutLinkInfoV6，匿名头。
    async fn load_page(
        &self,
        share_id: &str,
        pass_code: &str,
        p_ca_id: &str,
        page: usize,
    ) -> Result<(Vec<Pan139File>, Vec<String>)> {
        let start = (page * 200) as i64;
        let body = serde_json::json!({
            "getOutLinkInfoReq": {
                "account": "",
                "bNum": 1,
                "caSrt": start,
                "coSrt": start,
                "eNum": 200,
                "isPasswd": if pass_code.is_empty() { 0 } else { 1 },
                "linkCodeType": 0,
                "linkID": share_id,
                "passwd": pass_code,
                "pCaID": p_ca_id,
                "srtDr": 1,
            }
        });
        let resp = self
            .post_json(
                "https://share-kd-njs.yun.139.com/yun-share/richlifeApp/devapp/IOutLink/getOutLinkInfoV6",
                &share_headers(),
                body,
            )
            .send()
            .await.map_err(map_send_err)?;
        let text = Self::ok_text(resp).await?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| invalid("139 分享列表响应解析失败"))?;
        check_result_code(&v)?;
        let data = v.get("data").cloned().unwrap_or(serde_json::Value::Null);
        let mut files = Vec::new();
        if let Some(arr) = data.get("coLst").and_then(|a| a.as_array()) {
            for item in arr {
                let name = item
                    .get("coName")
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string();
                if !is_video_name(&name) {
                    continue;
                }
                files.push(Pan139File {
                    content_id: item
                        .get("coID")
                        .and_then(|c| c.as_str())
                        .unwrap_or("")
                        .to_string(),
                    path: item
                        .get("path")
                        .and_then(|p| p.as_str())
                        .unwrap_or("")
                        .to_string(),
                    name,
                    present_u: opt_str(item, "presentUURL"),
                    present_h: opt_str(item, "presentHURL"),
                    present: opt_str(item, "presentURL"),
                    present_l: opt_str(item, "presentLURL"),
                });
            }
        }
        let mut dirs = Vec::new();
        if let Some(arr) = data.get("caLst").and_then(|a| a.as_array()) {
            for item in arr {
                let id = item
                    .get("path")
                    .or_else(|| item.get("caID"))
                    .and_then(|p| p.as_str())
                    .unwrap_or("")
                    .to_string();
                if !id.is_empty() {
                    dirs.push(id);
                }
            }
        }
        Ok((files, dirs))
    }

    /// 原画地址（`original()`）：POST dlFromOutLinkV3，带 Authorization +
    /// x-yun-uni，读 `data.redrUrl`（注意字段名是 redrUrl，不是 redirectUrl）。
    async fn original_url(
        &self,
        _device: &Pan139Device,
        session: &Pan139Session,
        share_id: &str,
        pass_code: &str,
        file: &Pan139File,
    ) -> Result<String> {
        let body = serde_json::json!({
            "dlFromOutLinkReqV3": {
                "linkID": share_id,
                "account": session.account,
                "passwd": pass_code,
                "isPasswd": if pass_code.is_empty() { 0 } else { 1 },
                "coIDLst": { "item": [file.path] },
            }
        });
        let headers = vec![
            ("Authorization".to_string(), session.authorization.clone()),
            ("x-yun-uni".to_string(), session.x_yun_uni.clone()),
            ("Content-Type".to_string(), "application/json; charset=UTF-8".to_string()),
        ];
        let resp = self
            .post_json(
                "https://share-kd-njs.yun.139.com/yun-share/richlifeApp/devapp/IOutLink/dlFromOutLinkV3",
                &headers,
                body,
            )
            .send()
            .await.map_err(map_send_err)?;
        let text = Self::ok_text(resp).await?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| invalid("139 原画响应解析失败"))?;
        check_result_code(&v)?;
        let url = v
            .get("data")
            .and_then(|d| d.get("redrUrl"))
            .and_then(|u| u.as_str())
            .unwrap_or("")
            .to_string();
        if url.is_empty() {
            return Err(invalid("139 原画播放地址为空"));
        }
        Ok(url)
    }

    /// 极速地址（`fast()`）：列表时已拿到四档地址直接取最高；否则
    /// POST getContentInfoFromOutLink（匿名），同样取最高档。
    async fn speed_url(
        &self,
        share_id: &str,
        pass_code: &str,
        file: &Pan139File,
    ) -> Result<String> {
        if let Some(url) = file.best_present() {
            return Ok(url);
        }
        let body = serde_json::json!({
            "getContentInfoFromOutLinkReq": {
                "contentId": file.content_id,
                "linkID": share_id,
                "account": "",
                "passwd": pass_code,
                "isPasswd": if pass_code.is_empty() { 0 } else { 1 },
            },
            "commonAccountInfo": { "account": "", "accountType": 1 },
        });
        let resp = self
            .post_json(
                "https://share-kd-njs.yun.139.com/yun-share/richlifeApp/devapp/IOutLink/getContentInfoFromOutLink",
                &share_headers(),
                body,
            )
            .send()
            .await.map_err(map_send_err)?;
        let text = Self::ok_text(resp).await?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| invalid("139 极速响应解析失败"))?;
        check_result_code(&v)?;
        let data = v.get("data").cloned().unwrap_or(serde_json::Value::Null);
        let info = data
            .get("contentInfo")
            .cloned()
            .or_else(|| {
                data.get("coLst")
                    .and_then(|a| a.as_array())
                    .and_then(|a| a.first().cloned())
            })
            .or_else(|| {
                data.get("contentList")
                    .and_then(|a| a.as_array())
                    .and_then(|a| a.first().cloned())
            })
            .or_else(|| {
                data.get("contentInfoList")
                    .and_then(|a| a.as_array())
                    .and_then(|a| a.first().cloned())
            })
            .unwrap_or(serde_json::Value::Null);
        let file2 = Pan139File {
            content_id: file.content_id.clone(),
            path: file.path.clone(),
            name: file.name.clone(),
            present_u: opt_str(&info, "presentUURL"),
            present_h: opt_str(&info, "presentHURL"),
            present: opt_str(&info, "presentURL"),
            present_l: opt_str(&info, "presentLURL"),
        };
        file2
            .best_present()
            .ok_or_else(|| invalid("139 极速播放地址为空"))
    }
}

// ---------- 工具 ----------

fn is_valid_phone(phone: &str) -> bool {
    phone.len() == 11 && phone.starts_with('1') && phone.chars().all(|c| c.is_ascii_digit())
}

/// 风控触发判定（`ox0()`）：code 200059554 或 data.captchaType==2，
/// 或文案含滑块/图形验证/安全验证/风控。
fn is_risk_response(v: &serde_json::Value) -> bool {
    let code = v
        .get("code")
        .and_then(|c| c.as_str())
        .unwrap_or("")
        .to_string();
    if code == "200059554" {
        return true;
    }
    if v.get("data")
        .and_then(|d| d.get("captchaType"))
        .and_then(|c| c.as_i64())
        == Some(2)
    {
        return true;
    }
    let msg = v
        .get("message")
        .and_then(|m| m.as_str())
        .unwrap_or("");
    msg.contains("滑块") || msg.contains("图形验证") || msg.contains("安全验证") || msg.contains("风控")
}

fn is_risk_error(e: &PluginError) -> bool {
    let s = e.to_string();
    s.contains("200059554") || s.contains("滑块") || s.contains("图形验证") || s.contains("安全验证") || s.contains("风控")
}

/// 发码成功判定：success===true 或 code=="0" 或 resultCode=="0"。
fn check_sms_success(v: &serde_json::Value) -> Result<()> {
    let ok = v
        .get("success")
        .and_then(|x| x.as_bool())
        .unwrap_or(false)
        || v.get("code").and_then(|c| c.as_str()) == Some("0")
        || v.get("resultCode").and_then(|c| c.as_str()) == Some("0")
        || v.get("data")
            .and_then(|d| d.get("success"))
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
    if ok {
        return Ok(());
    }
    if is_risk_response(v) {
        return Err(invalid("139 触发滑块验证（200059554）"));
    }
    Err(invalid(format!(
        "139 验证码发送失败：{}",
        v.get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("未知错误")
    )))
}

/// 登录成功判定（`Y2e()`）：有 data 且无错误文案。
fn check_login_success(v: &serde_json::Value) -> Result<()> {
    if v.get("token").is_some() || v.get("authToken").is_some() {
        return Ok(());
    }
    Err(invalid(format!(
        "139 登录失败：{}",
        v.get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("未知错误")
    )))
}

/// 分享接口成功判定（`K2e()`）：resultCode/code/status 为 0 / 0000 / 200 之一。
fn check_result_code(v: &serde_json::Value) -> Result<()> {
    let ok = [("resultCode", "0"), ("resultCode", "0000"), ("code", "0"), ("code", "0000"), ("status", "200")]
        .iter()
        .any(|(k, want)| {
            v.get(k)
                .map(|x| {
                    x.as_str().unwrap_or("").to_string() == *want
                        || x.as_i64().map(|n| n.to_string() == *want).unwrap_or(false)
                })
                .unwrap_or(false)
        });
    if ok {
        return Ok(());
    }
    Err(invalid(format!(
        "139 分享接口失败：{}",
        v.get("desc")
            .or_else(|| v.get("message"))
            .or_else(|| v.get("msg"))
            .and_then(|m| m.as_str())
            .unwrap_or("未知错误")
    )))
}

/// 滑块页 URL（`rx0()`）：`yun.139.com/fe/captcha/`，query `data` 为
/// base64 编码的 JSON（captchaType:2、params、headers）。
fn slider_captcha_url(device: &Pan139Device, phone: &str) -> String {
    let payload = serde_json::json!({
        "captchaType": 2,
        "params": {
            "clientType": CLIENT_TYPE,
            "nationCode": "+86",
            "phoneNumber": phone,
            "reqType": "3",
        },
        "headers": {
            "x-yun-app-channel": APP_CHANNEL,
            "x-yun-client-info": device.device_info,
        },
    });
    let b64 = base64::engine::general_purpose::STANDARD.encode(payload.to_string());
    format!(
        "https://yun.139.com/fe/captcha/?data={}",
        url::form_urlencoded::byte_serialize(b64.as_bytes()).collect::<String>()
    )
}

/// 分享接口头（`shareHeaders()`，匿名时不带 Authorization/x-yun-uni）。
fn share_headers() -> Vec<(String, String)> {
    vec![
        ("Content-Type".into(), "application/json; charset=UTF-8".into()),
        ("User-Agent".into(), "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/111.0.0.0 Safari/537.36 115Browser/26.0.7.2".into()),
        ("Referer".into(), "https://yun.139.com/".into()),
    ]
}

/// 播放头（`playHeaders()`）：桌面 Chrome 111（后缀 115Browser/26.0.7.2）、
/// Referer https://yun.139.com/。
fn play_headers() -> serde_json::Value {
    serde_json::json!({
        "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/111.0.0.0 Safari/537.36 115Browser/26.0.7.2",
        "Referer": "https://yun.139.com/",
    })
}

fn opt_str(v: &serde_json::Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn is_video_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    VIDEO_EXTS.contains(&ext)
}

/// 解析 139 分享链（`HH`）：yun.139.com / caiyun.139.com 下的 shareweb、
/// w/i、m/i、(w|p)/i 路径，或 share-kd-njs.yun.139.com 的 linkID 形式；
/// linkID 为字母数字下划线连字符组合。`ydyp_` 加密形目前不解析（返回 None）。
/// 提取码：先找“提取码/访问码/密码/pwd/passcode”后跟 4–8 位字母数字，
/// 无则取链接尾部的 4–8 位字母数字，都没有为空串。
pub fn parse_share_url(url: &str) -> Option<(String, String)> {
    // ydyp_ 加密形：J2e 未还原，不解析。
    if url.contains("ydyp_") {
        return None;
    }
    let lower = url.to_lowercase();
    // linkID 形式：share-kd-njs.yun.139.com/.../linkID
    let share_id = {
        let re = regex::Regex::new(
            r"(?i)(?:yun\.139\.com|caiyun\.139\.com|share-kd-njs\.yun\.139\.com)/(?:shareweb|w/i|m/i|p/i|w|p)/?([A-Za-z0-9_-]+)",
        )
        .ok()?;
        re.captures(url)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .or_else(|| {
                // share-kd-njs 下 linkID 参数形式。
                let re2 = regex::Regex::new(r"(?i)linkID=([A-Za-z0-9_-]+)").ok()?;
                re2.captures(url)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str().to_string())
            })
    }?;
    if share_id.is_empty() {
        return None;
    }
    // 提取码：先找关键词后跟 4–8 位字母数字（JPt）；无则取链接尾部
    // 在 `:`/`：`/`=` 或空白之后的 4–8 位字母数字（XPt；裸 URL 末尾
    // 就是 shareId，前面是 `/`，不算提取码）。
    let pass_code = {
        let re = regex::Regex::new(
            r"(?:提取码|访问码|密码|pwd|passcode)\s*[:：=]?\s*([A-Za-z0-9]{4,8})",
        )
        .ok()?;
        re.captures(url)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .or_else(|| {
                let re2 = regex::Regex::new(r"(?:[:：=]\s*|\s+)([A-Za-z0-9]{4,8})\s*$").ok()?;
                re2.captures(url)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str().to_string())
            })
            .unwrap_or_default()
    };
    let _ = lower;
    Some((share_id, pass_code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_share_url_cases() {
        assert_eq!(
            parse_share_url("https://yun.139.com/shareweb/abc123"),
            Some(("abc123".to_string(), "".to_string()))
        );
        assert_eq!(
            parse_share_url("https://yun.139.com/w/i/Abc_123-xyz"),
            Some(("Abc_123-xyz".to_string(), "".to_string()))
        );
        assert_eq!(
            parse_share_url("https://caiyun.139.com/m/i/xyz789?pwd=abcd"),
            Some(("xyz789".to_string(), "abcd".to_string()))
        );
        // ydyp_ 加密形不解析。
        assert_eq!(parse_share_url("https://yun.139.com/shareweb/ydyp_abcdef123456"), None);
        assert_eq!(parse_share_url("https://example.com/share/abc"), None);
    }

    #[test]
    fn phone_validation_cases() {
        assert!(is_valid_phone("13812345678"));
        assert!(!is_valid_phone("1381234567"));
        assert!(!is_valid_phone("23812345678"));
        assert!(!is_valid_phone("1381234567a"));
    }

    #[test]
    fn aes_cbc_roundtrip() {
        // 24 字节 key（aes-192-cbc）与 16 字节 key（aes-128-cbc）各一轮。
        for key in [NO_SLIDER_API_KEY, NO_SLIDER_PUZZLE_KEY] {
            let plain = b"{\"clientType\":\"414\",\"mode\":\"0\"}";
            let mut iv = [0u8; 16];
            iv[0] = 1;
            iv[15] = 7;
            let ct = aes_cbc_encrypt(key.as_bytes(), &iv, plain);
            let back = aes_cbc_decrypt(key.as_bytes(), &iv, &ct).unwrap();
            assert_eq!(back, plain);
        }
    }

    #[test]
    fn aes_ecb_roundtrip_and_np() {
        let plain = b"{\"clienttype\":\"414\",\"cpid\":\"58\"}";
        let ct = aes_ecb_encrypt(NO_SLIDER_LOGIN_KEY.as_bytes(), plain);
        let back = aes_ecb_decrypt(NO_SLIDER_LOGIN_KEY.as_bytes(), &ct).unwrap();
        assert_eq!(back, plain);
        // NPt/OPt 往返：末 5 字节前移再移回。
        let enc = encrypt_login_body(plain);
        let raw = hex_to_bytes(&enc).unwrap();
        assert_eq!(raw.len(), ct.len());
        let v = decrypt_login_body(&enc).unwrap();
        assert_eq!(v["clienttype"], "414");
    }

    #[test]
    fn device_generate_shape() {
        let d = Pan139Device::generate();
        assert_eq!(d.app_version, APP_VERSION);
        assert_eq!(d.device_id.len(), 32);
        assert!(d.device_id.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(d.device_info.starts_with("1|127.0.0.1|1|13.1.0|"));
        assert!(d.device_info.contains("|000|0|"));
        assert!(d.user_agent.ends_with("-000"));
        // zR 头把 000 换成 032。
        let zr = d.zr_headers();
        let di = zr
            .iter()
            .find(|(k, _)| k == "x-DeviceInfo")
            .map(|(_, v)| v.clone())
            .unwrap();
        assert!(di.contains("|032|0|"));
        assert!(zr.iter().any(|(k, v)| k == "hcy-cool-flag" && v == "1"));
    }

    #[test]
    fn session_from_login_and_expiry() {
        let login = serde_json::json!({
            "token": "tok123",
            "userDomainId": "ud123",
            "account": "13812345678",
            "expiresAt": 9999999999999i64,
        });
        let s = Pan139Session::from_login("13812345678", &login).unwrap();
        assert!(s.is_valid());
        assert!(!s.is_near_expiry());
        assert_eq!(s.authorization, format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("mobile:13812345678:tok123")));
        assert_eq!(s.x_yun_uni, "ud123");
    }

    #[test]
    fn video_name_cases() {
        assert!(is_video_name("movie.mp4"));
        assert!(is_video_name("Clip.MKV"));
        assert!(!is_video_name("photo.jpg"));
        assert!(!is_video_name("doc.pdf"));
    }
}
