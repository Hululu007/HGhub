//! 百度网盘（WebHome 网盘，优先级第 3）。
//!
//! 依据 `docs/research/webhome-pan-drives-research.md` 二、百度（牛二 bundle
//! 的百度客户端类 `iZ` / 扫码登录类 `k6` / 分享解析类 `qUe` / 转存类 `rV`）。
//! 只描述行为、不复制 bundle 代码；不照抄 `maxRedirects: 0` 之外的任何
//! 绕过手段（TLS 校验保持系统默认）。
//!
//! 两条链路：
//! - 扫码登录：JSONP 三段式（getqrcode → channel/unicast 轮询 →
//!   qrbdusslogin 换 BDUSS 会话 → auth 补 csrfToken/PANPSC）。无刷新接口，
//!   Cookie 失效只能重扫。
//! - 分享链解析：surl → verify 取 randsk → share/list 列目录 →
//!   share/transfer 转存到自己盘 `Wexfnw` → mediainfo 取 dlink →
//!   10 秒后删转存件 + 清回收站。转存件在用户盘里只存约 10 秒。

use crate::{PluginError, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 百度 PC 客户端指纹（全流程统一，必须照抄）。
pub const BAIDU_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
/// dlink 播放头（只有播放 UA，无 Cookie）。
pub const BAIDU_PLAYER_UA: &str = "netdisk;11.7.0;PC;PC-Windows;10.0.19045;WindowsBaiduYunGuanJia";
/// DLNA 播放头（mediainfo 请求用）。
pub const BAIDU_DLNA_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36;DLNA";

const API_TIMEOUT: Duration = Duration::from_secs(15);
/// 扫码登录任务有效期（5 分钟，与夸克/UC 一致）。
const LOGIN_TASK_TTL: Duration = Duration::from_secs(300);
const SAVE_DIR_NAME: &str = "Wexfnw";
/// 解析整体超时（35 秒，与夸克/UC 一致）。
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(35);
/// 转存后删文件前的等待时间（bundle 做法：10 秒后删）。
const DELETE_DELAY: Duration = Duration::from_secs(10);
/// 递归列目录的最大深度。
const MAX_LIST_DEPTH: u32 = 3;
/// 每页文件数。
const LIST_PAGE_SIZE: u32 = 100;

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

/// 扫码登录任务（内存里，`taskId` → 任务）。
#[derive(Clone)]
struct LoginTask {
    /// getqrcode 返回的 sign（unicast 轮询用 channel_id）。
    sign: String,
    /// 随机 UUID（大写，getqrcode 与 unicast 共用）。
    gid: String,
    /// tangramGuid（秒，unicast 回调名用）。
    tangram_guid: String,
    /// 第 1 步从 imgurl 拿到的 BAIDUID/BFESS（后续步骤的 Cookie 底）。
    initial_cookie: String,
    created_at: Instant,
}

#[derive(Default)]
pub struct BaiduLogin {
    tasks: Mutex<HashMap<String, LoginTask>>,
}

/// 轮询返回的状态。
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

/// 解析出的播放信息。
#[derive(Debug, Clone)]
pub struct ResolvedPlay {
    /// 转码地址（极速模式）。
    pub play_url: Option<String>,
    /// 原文件下载地址（原画模式）。
    pub download_url: Option<String>,
    /// 随播放地址带的请求头（只有播放 UA，无 Cookie）。
    pub headers: Value,
}

/// 百度网盘客户端（`wreq`，不跟随重定向——bundle 全程 `maxRedirects: 0`，
/// 302 靠读 Location 手动处理）。
#[derive(Clone)]
pub struct BaiduClient {
    client: wreq::Client,
}

impl BaiduClient {
    pub fn new() -> Result<Self> {
        // 不用 Chrome149 模拟：百度接口要的是固定的 PC 客户端指纹，
        // 由每次请求手动带 User-Agent；不跟随重定向。
        let client = wreq::Client::builder()
            .no_proxy()
            .redirect(wreq::redirect::Policy::none())
            .build()
            .map_err(|e| PluginError::internal(format!("创建 Baidu 客户端失败：{e}")))?;
        Ok(Self { client })
    }

    /// 登录/解析通用头：UA + Referer/Origin（带 Cookie 时再拼 Cookie）。
    fn app_headers(&self, req: wreq::RequestBuilder, cookie: Option<&str>) -> wreq::RequestBuilder {
        let mut req = req
            .header("User-Agent", BAIDU_UA)
            .header("Referer", "https://pan.baidu.com/")
            .header("Origin", "https://pan.baidu.com");
        if let Some(cookie) = cookie {
            req = req.header("Cookie", cookie);
        }
        req
    }

    /// 播放头：只有播放 UA，无 Cookie。
    fn player_headers(&self) -> Value {
        json!({ "User-Agent": BAIDU_PLAYER_UA })
    }

    /// GET 返回原始文本（JSONP 用，不解析 JSON、不论 HTTP 状态）。
    async fn get_text(&self, url: &str, cookie: Option<&str>) -> Result<String> {
        let req = self.app_headers(self.client.get(url), cookie);
        let rsp = req
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("Baidu 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        Ok(rsp.text().await.unwrap_or_default())
    }

    /// GET 返回状态 + 响应头 + 文本（需要读 Location / set-cookie 时用）。
    async fn get_raw(
        &self,
        url: &str,
        cookie: Option<&str>,
    ) -> Result<(u16, wreq::header::HeaderMap, String)> {
        let req = self.app_headers(self.client.get(url), cookie);
        let rsp = req
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("Baidu 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let status = rsp.status().as_u16();
        let headers = rsp.headers().clone();
        let text = rsp.text().await.unwrap_or_default();
        Ok((status, headers, text))
    }

    /// GET 返回 JSON（解析接口用；先读文本再解析，保留业务错误文案）。
    async fn get_json(&self, url: &str, cookie: Option<&str>) -> Result<Value> {
        let text = self.get_text(url, cookie).await?;
        serde_json::from_str(&text)
            .map_err(|_| invalid(format!("Baidu 返回无效 JSON：{}", truncate_error(&text))))
    }

    /// POST 表单（`application/x-www-form-urlencoded`），返回 JSON。
    /// wreq 未开 `form` 特性，表单体用 `url` 手工拼（不新增依赖）。
    async fn post_form(&self, url: &str, form: &[(&str, String)], cookie: Option<&str>) -> Result<Value> {
        let req = self
            .app_headers(self.client.post(url), cookie)
            .header("Content-Type", "application/x-www-form-urlencoded");
        let body = form_body(form);
        let rsp = req
            .body(body)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("Baidu 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let text = rsp.text().await.unwrap_or_default();
        serde_json::from_str(&text)
            .map_err(|_| invalid(format!("Baidu 返回无效 JSON：{}", truncate_error(&text))))
    }

    // ---------- 扫码登录 ----------

    /// 开始扫码登录：取二维码参数，生成任务，返回 `(task_id, qr_url, qr_image)`。
    /// `qr_image` 是 SVG data URL，前端直接展示。
    pub async fn start_login(&self, login: &BaiduLogin) -> Result<(String, String, String)> {
        let gid = uuid::Uuid::new_v4().to_string().to_uppercase();
        // n = 毫秒*1000（微秒），o = 毫秒。
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let n = now_ms * 1000;
        let o = now_ms;
        let url = format!(
            "https://passport.baidu.com/v2/api/getqrcode?lp=pc&qrloginfrom=pc&gid={gid}&callback=tangram_guid_{n}&apiver=v3&tt={n}&tpl=netdisk&logPage=traceId%3Apc_loginv5_{o}%2ClogPage%3Aloginv5&_={n}"
        );
        let text = self.get_text(&url, None).await?;
        // JSONP 文本里取 sign 与 imgurl（转义引号形式）。
        let sign = capture(&text, r#"\\"sign\\":\\"(.*?)\\""#)
            .or_else(|| capture(&text, r#""sign":"(.*?)""#))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid(format!("百度二维码参数获取失败：{}", truncate_error(&text))))?;
        let imgurl = capture(&text, r#"\\"imgurl\\":\\"(.*?)\\""#)
            .or_else(|| capture(&text, r#""imgurl":"(.*?)""#))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid(format!("百度二维码参数获取失败：{}", truncate_error(&text))))?;
        // tangramGuid = 秒（n/1e6）。
        let tangram_guid = (n / 1_000_000).to_string();
        // imgurl 是无 scheme 的 `passport.baidu.com/.../genimage?...`，
        // 先反转义 `\/` → `/`，再把 query 里 `loginv5_<数字>%` 的数字
        // 改写成秒（floor(数字/1e3)）。
        let imgurl = imgurl.replace("\\/", "/").replace("\\\\", "\\");
        let qr_query = rewrite_login_v5(&imgurl);
        let qr_url = format!(
            "https://wappass.baidu.com/wp/?qrlogin&t={tangram_guid}&error=0&{qr_query}&tpl=netdisk&cmd=login&lp=pc&adapter=3"
        );
        // GET imgurl（maxRedirects: 0）拿 BAIDUID / BAIDUID_BFESS。
        let img_url = format!("https://{imgurl}");
        let (_status, headers, _text) = self.get_raw(&img_url, None).await?;
        let mut initial: Vec<(String, String)> = Vec::new();
        for v in headers.get_all("set-cookie").iter() {
            if let Ok(s) = v.to_str() {
                merge_set_cookie(&mut initial, s);
            }
        }
        let initial_cookie = initial
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";");
        let qr_image = qr_png_data_url(&qr_url)?;
        let task_id = uuid::Uuid::new_v4().to_string();
        login.tasks.lock().unwrap().insert(
            task_id.clone(),
            LoginTask {
                sign,
                gid,
                tangram_guid,
                initial_cookie,
                created_at: Instant::now(),
            },
        );
        Ok((task_id, qr_url, qr_image))
    }

    /// 轮询扫码状态。返回 `(状态, cookie)`；成功时 `cookie` 为完整会话 Cookie。
    pub async fn poll_login(&self, login: &BaiduLogin, task_id: &str) -> Result<(LoginPoll, Option<String>)> {
        let task = {
            let tasks = login.tasks.lock().unwrap();
            tasks.get(task_id).cloned()
        };
        let Some(task) = task else {
            return Ok((LoginPoll::Expired, None));
        };
        if task.created_at.elapsed() > LOGIN_TASK_TTL {
            login.tasks.lock().unwrap().remove(task_id);
            return Ok((LoginPoll::Expired, None));
        }
        // 第 2 步：unicast 轮询（tt = 微秒 + 3000）。
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let tt = now_ms * 1000 + 3000;
        let url = format!(
            "https://passport.baidu.com/channel/unicast?channel_id={}&gid={}&tpl=netdisk&_sdkFrom=1&callback=tangram_guid_{}&apiver=v3&tt={}&_={}",
            url_encode(&task.sign),
            url_encode(&task.gid),
            task.tangram_guid,
            tt,
            tt
        );
        let text = self
            .get_text(&url, Some(&task.initial_cookie))
            .await?;
        // 32 位 hex（转义引号形式优先）。
        let v = capture(&text, r#"\\"v\\":\\"([a-f0-9]{32})\\""#)
            .or_else(|| capture(&text, r#""v":"([a-f0-9]{32})""#));
        let Some(v) = v else {
            return Ok((LoginPoll::Waiting, None));
        };
        // 第 3 步：qrbdusslogin 换 BDUSS 会话。
        let time_sec = now_ms / 1000;
        let url3 = format!(
            "https://passport.baidu.com/v3/login/main/qrbdusslogin?v={tt}&bduss={v}&u=https%3A%2F%2Fpan.baidu.com%252Fdisk%252Fmain%253F_at_%253D1742638146821%2523%252Findex%253Fcategory%253Dall&loginVersion=v5&qrcode=1&tpl=netdisk&maskId=&fileId=&apiver=v3&tt={tt}&traceid=&time={time_sec}&alg=v3&elapsed=1&callback=bd__cbs__tro4ll"
        );
        let (status3, headers3, mut text3) = self
            .get_raw(&url3, Some(&task.initial_cookie))
            .await?;
        // 302 时跟一次 Location。
        if (300..400).contains(&status3) {
            if let Some(loc) = headers3.get("location").and_then(|h| h.to_str().ok()) {
                let (_s, _h, t) = self.get_raw(loc, Some(&task.initial_cookie)).await?;
                text3 = t;
            }
        }
        let session = unescape_jsonp(&text3);
        let v3: Value = serde_json::from_str(&session).map_err(|_| {
            invalid(format!("百度登录换会话失败：{}", truncate_error(&text3)))
        })?;
        let sess = v3.pointer("/data/session").ok_or_else(|| {
            invalid(format!("百度登录换会话失败：{}", truncate_error(&text3)))
        })?;
        let ubi = sess.get("ubi").and_then(Value::as_str).unwrap_or("");
        let stoken = sess.get("stoken").and_then(Value::as_str).unwrap_or("");
        let bduss = sess.get("bduss").and_then(Value::as_str).unwrap_or("");
        let ptoken = sess.get("ptoken").and_then(Value::as_str).unwrap_or("");
        if bduss.is_empty() {
            return Ok((LoginPoll::Waiting, None));
        }
        // 拼完整 Cookie（初始 BAIDUID 底 + 会话字段）。
        let mut merged = parse_cookie(&task.initial_cookie);
        for (k, val) in [
            ("newlogin", "1"),
            ("UBI", ubi),
            ("STOKEN", stoken),
            ("BDUSS", bduss),
            ("PTOKEN", ptoken),
            ("BDUSS_BFESS", bduss),
            ("STOKEN_BFESS", stoken),
            ("PTOKEN_BFESS", ptoken),
            ("UBI_BFESS", ubi),
        ] {
            if val.is_empty() {
                continue;
            }
            if let Some(slot) = merged.iter_mut().find(|(ek, _)| ek == k) {
                slot.1 = val.to_string();
            } else {
                merged.push((k.to_string(), val.to_string()));
            }
        }
        let mut cookie = merged
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";");
        // 第 4 步：auth 补 csrfToken / PANPSC（失败不抛错）。
        let auth_url = "https://passport.baidu.com/v3/login/api/auth/?return_type=5&tpl=netdisk&u=https%3A%2F%2Fpan.baidu.com%2Fdisk%2Fmain";
        if let Ok((status4, headers4, _)) = self.get_raw(auth_url, Some(&cookie)).await {
            let mut loc: Option<String> = None;
            if (300..400).contains(&status4) {
                loc = headers4
                    .get("location")
                    .and_then(|h| h.to_str().ok())
                    .map(|s| s.to_string());
            }
            let mut extra: Vec<(String, String)> = parse_cookie(&cookie);
            for v in headers4.get_all("set-cookie").iter() {
                if let Ok(s) = v.to_str() {
                    merge_set_cookie(&mut extra, s);
                }
            }
            if let Some(loc) = loc {
                if let Ok((_s, h2, _t)) = self.get_raw(&loc, Some(&cookie)).await {
                    for v in h2.get_all("set-cookie").iter() {
                        if let Ok(s) = v.to_str() {
                            merge_set_cookie(&mut extra, s);
                        }
                    }
                }
            }
            cookie = extra
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(";");
        }
        login.tasks.lock().unwrap().remove(task_id);
        Ok((LoginPoll::Success, Some(cookie)))
    }

    /// 取消扫码登录任务。
    pub fn cancel_login(&self, login: &BaiduLogin, task_id: &str) {
        login.tasks.lock().unwrap().remove(task_id);
    }

    /// 校验 Cookie 是否有效：`mbd.baidu.com/userx/v1/info/get`，
    /// 文本里有 `"uid":"<数字>"` 即有效；含 `BDUSS失效` 即失效。
    pub async fn check_cookie(&self, cookie: &str) -> bool {
        let url = "https://mbd.baidu.com/userx/v1/info/get?appname=baiduboxapp&fields=%5B%22bg_image%22,%22member%22,%22uid%22,%22avatar%22,%22avatar_member%22%5D&client&clientfrom&lang=zh-cn&tpl&ttt";
        let Ok(text) = self.get_text(url, Some(cookie)).await else {
            return false;
        };
        if text.contains("BDUSS失效") {
            return false;
        }
        capture(&text, r#""uid":"(\d+)""#).is_some()
    }

    // ---------- 分享链解析 ----------

    /// 解析百度分享链，返回可直接播放的地址。
    /// 链路：surl → verify 取 randsk → share/list 列目录 → share/transfer
    /// 转存到 `Wexfnw` → mediainfo 取 dlink → 10 秒后删转存件 + 清回收站。
    pub async fn resolve_share(&self, share_url: &str, cookie: &str) -> Result<ResolvedPlay> {
        let fut = async {
            let (surl, pwd) = self.parse_share_url(share_url, cookie).await?;
            // tempCookie = 登录 Cookie 去掉 BDCLND；有提取码时 verify 拿 randsk 补上。
            let mut temp: Vec<(String, String)> = parse_cookie(cookie);
            temp.retain(|(k, _)| k != "BDCLND");
            if !pwd.is_empty() {
                let randsk = self.get_randsk(&surl, &pwd, cookie).await?;
                temp.push(("BDCLND".to_string(), randsk));
            }
            let temp_cookie = temp
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(";");
            let root = self.get_root_folder(&surl, &temp_cookie).await?;
            let uk = root
                .get("uk")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("百度分享列表未返回 uk"))?;
            let share_id = root
                .get("share_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("百度分享列表未返回 share_id"))?;
            let list = root
                .get("list")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let file = self
                .collect_first_playable(&list, uk, share_id, &temp_cookie, 0)
                .await?
                .ok_or_else(|| invalid("百度分享中没有可播放的文件"))?;
            let fs_id = file.get("fs_id").and_then(Value::as_u64).ok_or_else(|| {
                invalid("百度分享文件缺少 fs_id")
            })?;
            // 转存到自己盘（先拿 bdstoken，再建 Wexfnw 目录）。
            let bdstoken = self.get_bdstoken(&temp_cookie).await?;
            self.ensure_save_dir(&temp_cookie, &bdstoken).await?;
            let to = self
                .share_transfer(uk, share_id, fs_id, &temp_cookie)
                .await?;
            let dlink = self.mediainfo_download_url(&to, &temp_cookie).await?;
            // dlink 跟一次 302（播放头），取最终地址；失败则直接用 dlink。
            let final_url = self.follow_dlink(&dlink).await.unwrap_or(dlink);
            // 10 秒后删转存件 + 清回收站（后台任务，不阻塞播放）。
            let client = self.clone();
            let bdstoken2 = bdstoken.clone();
            let to2 = to.clone();
            let temp_cookie2 = temp_cookie.clone();
            tokio::spawn(async move {
                tokio::time::sleep(DELETE_DELAY).await;
                let _ = client.delete_saved(&to2, &bdstoken2, &temp_cookie2).await;
            });
            Ok(ResolvedPlay {
                play_url: Some(final_url.clone()),
                download_url: Some(final_url),
                headers: self.player_headers(),
            })
        };
        tokio::time::timeout(RESOLVE_TIMEOUT, fut)
            .await
            .map_err(|_| PluginError::timeout())?
    }

    /// 解析分享链接：跟 302 拿 Location（取 `?surl=`），否则用正则
    /// `/\/s\/1?([A-Za-z0-9_-]+)/`；提取码只从 URL 的 `?pwd=` 取。
    async fn parse_share_url(&self, share_url: &str, cookie: &str) -> Result<(String, String)> {
        let mut url = share_url.to_string();
        if let Ok((status, headers, _)) = self.get_raw(&url, Some(cookie)).await {
            if (300..400).contains(&status) {
                if let Some(loc) = headers.get("location").and_then(|h| h.to_str().ok()) {
                    url = loc.to_string();
                }
            }
        }
        let pwd = capture(&url, r#"[?&]pwd=([A-Za-z0-9_-]+)"#).unwrap_or_default();
        let surl = capture(&url, r#"[?&]surl=([A-Za-z0-9_-]+)"#)
            .or_else(|| capture(&url, r#"/s/1?([A-Za-z0-9_-]+)"#))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("无法解析百度分享链接"))?;
        Ok((surl, pwd))
    }

    /// 有提取码时 `POST share/verify` 拿 randsk。
    async fn get_randsk(&self, surl: &str, pwd: &str, cookie: &str) -> Result<String> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let url = format!(
            "https://pan.baidu.com/share/verify?t={now_ms}&surl={}",
            url_encode(surl)
        );
        let v = self
            .post_form(&url, &[("pwd", pwd.to_string())], Some(cookie))
            .await?;
        let errno = v.get("errno").and_then(Value::as_i64).unwrap_or(-1);
        if errno != 0 {
            return Err(invalid(format!(
                "百度提取码校验失败（errno={}）",
                errno
            )));
        }
        v.pointer("/randsk")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| invalid("百度提取码校验未返回 randsk"))
    }

    /// 取分享根目录：`GET share/list?root=1`，返回整段 JSON（含 uk/share_id/list）。
    async fn get_root_folder(&self, surl: &str, cookie: &str) -> Result<Value> {
        let url = format!(
            "https://pan.baidu.com/share/list?desc=1&showempty=0&page=1&num={}&order=time&shorturl={}&root=1",
            LIST_PAGE_SIZE,
            url_encode(surl)
        );
        let v = self.get_json(&url, Some(cookie)).await?;
        if v.get("errno").and_then(Value::as_i64).unwrap_or(-1) != 0 {
            return Err(invalid(format!(
                "百度分享列表失败：{}",
                truncate_error(&v.to_string())
            )));
        }
        Ok(v)
    }

    /// 递归列目录找第一个可播放文件（深度 ≤3，子目录按 20 页翻）。
    async fn collect_first_playable(
        &self,
        list: &[Value],
        uk: u64,
        share_id: u64,
        cookie: &str,
        depth: u32,
    ) -> Result<Option<Value>> {
        for item in list {
            if is_playable(item) {
                return Ok(Some(item.clone()));
            }
        }
        if depth >= MAX_LIST_DEPTH {
            return Ok(None);
        }
        for item in list {
            let is_dir = item.get("isdir").and_then(Value::as_u64).unwrap_or(0) == 1;
            if !is_dir {
                continue;
            }
            let path = item.get("path").and_then(Value::as_str).unwrap_or("");
            if path.is_empty() {
                continue;
            }
            for page in 1..=20u32 {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                let url = format!(
                    "https://pan.baidu.com/share/list?uk={uk}&shareid={share_id}&order=other&desc=1&showempty=0&page={page}&num={}&dir={}&t={now_ms}",
                    LIST_PAGE_SIZE,
                    url_encode(path)
                );
                let Ok(v) = self.get_json(&url, Some(cookie)).await else {
                    break;
                };
                let sub = v
                    .get("list")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if sub.is_empty() {
                    break;
                }
                if let Some(found) = Box::pin(self.collect_first_playable(
                    &sub,
                    uk,
                    share_id,
                    cookie,
                    depth + 1,
                ))
                .await?
                {
                    return Ok(Some(found));
                }
            }
        }
        Ok(None)
    }

    /// 取 bdstoken：`GET api/loginStatus` → `login_info.bdstoken`。
    async fn get_bdstoken(&self, cookie: &str) -> Result<String> {
        let url = "https://pan.baidu.com/api/loginStatus?clienttype=1&web=1&channel=web&version=0";
        let v = self.get_json(url, Some(cookie)).await?;
        v.pointer("/login_info/bdstoken")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| invalid("百度登录状态未返回 bdstoken"))
    }

    /// 确保 `Wexfnw` 目录存在（根目录查不到就创建）。
    async fn ensure_save_dir(&self, cookie: &str, bdstoken: &str) -> Result<()> {
        let url = "https://pan.baidu.com/api/list?clienttype=0&app_id=250528&web=1&order=time&desc=1&num=100&page=1";
        if let Ok(v) = self.get_json(url, Some(cookie)).await {
            if let Some(list) = v.get("list").and_then(Value::as_array) {
                let exists = list.iter().any(|it| {
                    it.get("server_filename").and_then(Value::as_str) == Some(SAVE_DIR_NAME)
                        && it.get("isdir").and_then(Value::as_u64).unwrap_or(0) == 1
                });
                if exists {
                    return Ok(());
                }
            }
        }
        let url = format!(
            "https://pan.baidu.com/api/create?a=commit&bdstoken={}&clienttype=0&web=1",
            url_encode(bdstoken)
        );
        let v = self
            .post_form(
                &url,
                &[
                    ("path", format!("/{SAVE_DIR_NAME}")),
                    ("isdir", "1".to_string()),
                    ("block_list", "[]".to_string()),
                ],
                Some(cookie),
            )
            .await?;
        if v.get("errno").and_then(Value::as_i64).unwrap_or(-1) != 0 {
            return Err(invalid(format!(
                "百度创建 {} 目录失败：{}",
                SAVE_DIR_NAME,
                truncate_error(&v.to_string())
            )));
        }
        Ok(())
    }

    /// 转存：`POST share/transfer`，返回转存后路径 `extra.list[0].to`。
    async fn share_transfer(&self, uk: u64, share_id: u64, fs_id: u64, cookie: &str) -> Result<String> {
        let url = format!(
            "https://pan.baidu.com/share/transfer?shareid={share_id}&from={uk}&ondup=newcopy"
        );
        let v = self
            .post_form(
                &url,
                &[
                    ("fsidlist", format!("[{fs_id}]")),
                    ("path", format!("/{SAVE_DIR_NAME}")),
                ],
                Some(cookie),
            )
            .await?;
        if v.get("errno").and_then(Value::as_i64).unwrap_or(-1) != 0 {
            return Err(invalid(format!(
                "百度转存失败：{}",
                truncate_error(&v.to_string())
            )));
        }
        v.pointer("/extra/list/0/to")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| invalid("百度转存未返回目标路径"))
    }

    /// 取下载地址：`GET api/mediainfo` → `info.dlink`。
    async fn mediainfo_download_url(&self, path: &str, cookie: &str) -> Result<String> {
        let devuid = random_devuid();
        let url = format!(
            "https://pan.baidu.com/api/mediainfo?type=M3U8_FLV_264_480&path={}&origin=dlna&check_blue=1&app_id=250528&devuid={}&clienttype=80&channel=android_12_V2238A_bd-netdisk_1024266g&network_type=wifi&version=12.11.9",
            url_encode(path),
            url_encode(&devuid)
        );
        let mut req = self.client.get(&url).header("User-Agent", BAIDU_DLNA_UA);
        if let Some(c) = Some(cookie) {
            req = req.header("Cookie", c);
        }
        let rsp = req.timeout(API_TIMEOUT).send().await.map_err(|e| {
            if e.is_timeout() {
                PluginError::timeout()
            } else {
                invalid(format!("Baidu 请求失败：{}", truncate_error(&e.to_string())))
            }
        })?;
        let text = rsp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| invalid(format!("百度 mediainfo 返回无效 JSON：{}", truncate_error(&text))))?;
        v.pointer("/info/dlink")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| invalid(format!("百度 mediainfo 未返回 dlink：{}", truncate_error(&text))))
    }

    /// dlink 跟一次 302（播放头），取 Location；无 Location 则返回原 dlink。
    async fn follow_dlink(&self, dlink: &str) -> Result<String> {
        let req = self.client.get(dlink).header("User-Agent", BAIDU_PLAYER_UA);
        let rsp = req.timeout(API_TIMEOUT).send().await.map_err(|e| {
            if e.is_timeout() {
                PluginError::timeout()
            } else {
                invalid(format!("Baidu 请求失败：{}", truncate_error(&e.to_string())))
            }
        })?;
        let status = rsp.status().as_u16();
        if (300..400).contains(&status) {
            if let Some(loc) = rsp.headers().get("location").and_then(|h| h.to_str().ok()) {
                if !loc.is_empty() {
                    return Ok(loc.to_string());
                }
            }
        }
        Ok(dlink.to_string())
    }

    /// 删转存件 + 清回收站（10 秒后后台调用；不检查返回值）。
    async fn delete_saved(&self, path: &str, bdstoken: &str, cookie: &str) -> Result<()> {
        let url = format!(
            "https://pan.baidu.com/api/filemanager?async=2&onnest=fail&opera=delete&bdstoken={}&newVerify=1&clienttype=0&web=1",
            url_encode(bdstoken)
        );
        let filelist = serde_json::to_string(&[path]).unwrap_or_else(|_| "[]".to_string());
        let _ = self
            .post_form(&url, &[("filelist", filelist)], Some(cookie))
            .await;
        let url2 = format!(
            "https://pan.baidu.com/api/recycle/clear?async=1&channel=chunlei&bdstoken={}&clienttype=0&app_id=250528&web=1",
            url_encode(bdstoken)
        );
        let _ = self.post_form(&url2, &[], Some(cookie)).await;
        Ok(())
    }
}

/// 用正则取第一个捕获组（无匹配返回 None）。
fn capture(text: &str, pattern: &str) -> Option<String> {
    let re = Regex::new(pattern).ok()?;
    re.captures(text)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

/// 把 imgurl query 里的 `loginv5_<数字>%` 一段改写成秒
///（`floor(数字/1e3)`）；无此段时原样返回整个 imgurl。
fn rewrite_login_v5(imgurl: &str) -> String {
    let re = match Regex::new(r"loginv5_(\d+)%") {
        Ok(r) => r,
        Err(_) => return imgurl.to_string(),
    };
    let Some(caps) = re.captures(imgurl) else {
        // 无 loginv5 段：返回 `?` 后的 query（若无 `?` 则返回原串）。
        return match imgurl.split_once('?') {
            Some((_, q)) => q.to_string(),
            None => imgurl.to_string(),
        };
    };
    let num: u64 = caps.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
    let replaced = re.replace(imgurl, format!("loginv5_{}%", num / 1000));
    match replaced.split_once('?') {
        Some((_, q)) => q.to_string(),
        None => replaced.into_owned(),
    }
}

/// JSONP 反转义（bundle 的 `REr`）：`\"`→`"`、`\'`→`"`、`\/`→`/`、
/// 去掉 `}`/`]` 前的尾随逗号。
fn unescape_jsonp(text: &str) -> String {
    let inner = if let Some(start) = text.find('(') {
        if let Some(end) = text.rfind(')') {
            &text[start + 1..end]
        } else {
            text
        }
    } else {
        text
    };
    let s = inner
        .replace("\\\"", "\"")
        .replace("\\'", "\"")
        .replace("\\/", "/");
    let re = Regex::new(r",(\s*[}\]])").unwrap();
    re.replace_all(&s, "$1").into_owned()
}

/// 生成 devuid：32 位大写字母数字 + `|` + 9 位大写字母数字。
fn random_devuid() -> String {
    format!("{}|{}", random_alphanumeric(32), random_alphanumeric(9))
}

/// 生成指定长度的大写字母数字随机串。
fn random_alphanumeric(len: usize) -> String {
    use rand::distributions::Alphanumeric;
    use rand::Rng;
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(len)
        .map(char::from)
        .collect::<String>()
        .to_uppercase()
}

/// 视频判定：非目录、非字幕后缀，且 `category` 为 1 或后缀在视频/音频列表内。
fn is_playable(item: &Value) -> bool {
    let is_dir = item.get("isdir").and_then(Value::as_u64).unwrap_or(0) == 1
        || item.get("isDir").and_then(Value::as_bool).unwrap_or(false);
    if is_dir {
        return false;
    }
    let name = item
        .get("server_filename")
        .and_then(Value::as_str)
        .unwrap_or("");
    let lower = name.to_lowercase();
    if lower.is_empty() {
        return false;
    }
    // 字幕后缀不算可播放。
    const SUB_EXTS: [&str; 4] = [".srt", ".ass", ".ssa", ".vtt"];
    if SUB_EXTS.iter().any(|e| lower.ends_with(e)) {
        return false;
    }
    let category_is_video = item
        .get("category")
        .map(|c| c == &json!(1) || c == &json!("1"))
        .unwrap_or(false);
    if category_is_video {
        return true;
    }
    const EXTS: [&str; 10] = [
        ".mp4", ".mkv", ".mov", ".ts", ".m3u8", ".avi", ".flv", ".iso", ".mp3", ".flac",
    ];
    EXTS.iter().any(|e| lower.ends_with(e))
}

/// URL 编码（query 参数值用）。
fn url_encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// 把键值对拼成 `application/x-www-form-urlencoded` 请求体。
fn form_body(form: &[(&str, String)]) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in form {
        ser.append_pair(k, v);
    }
    ser.finish()
}

/// 解析 `Cookie` 头为有序名值对（保持原顺序，同名以后者为准）。
fn parse_cookie(cookie: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for part in cookie.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((k, v)) = part.split_once('=') {
            let k = k.trim().to_string();
            let v = v.trim().to_string();
            if k.is_empty() {
                continue;
            }
            if let Some(slot) = out.iter_mut().find(|(ek, _)| *ek == k) {
                slot.1 = v;
            } else {
                out.push((k, v));
            }
        }
    }
    out
}

/// 把一条 `Set-Cookie` 的第一个 `name=value` 分段合并进已有 cookie。
fn merge_set_cookie(merged: &mut Vec<(String, String)>, set_cookie: &str) {
    let first = set_cookie.split(';').next().unwrap_or("").trim();
    if let Some((k, v)) = first.split_once('=') {
        let k = k.trim().to_string();
        let v = v.trim().to_string();
        if k.is_empty() {
            return;
        }
        if let Some(slot) = merged.iter_mut().find(|(ek, _)| *ek == k) {
            slot.1 = v;
        } else {
            merged.push((k, v));
        }
    }
}

/// 用 `qrcode` crate 生成二维码 SVG，返回 data URL。
fn qr_png_data_url(content: &str) -> Result<String> {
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
    fn cookie_merge_keeps_order_and_overrides() {
        let mut m = parse_cookie("BAIDUID=a;BDUSS=b;foo=1");
        merge_set_cookie(&mut m, "BDUSS=c; Path=/; HttpOnly");
        merge_set_cookie(&mut m, "newkey=v; Path=/");
        let s: String = m
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";");
        assert_eq!(s, "BAIDUID=a;BDUSS=c;foo=1;newkey=v");
    }

    #[test]
    fn playable_detection() {
        assert!(is_playable(&json!({"category": 1, "server_filename": "a.bin", "isdir": 0})));
        assert!(is_playable(&json!({"category": 0, "server_filename": "a.mp4", "isdir": 0})));
        assert!(!is_playable(&json!({"category": 0, "server_filename": "a.srt", "isdir": 0})));
        assert!(!is_playable(&json!({"category": 0, "server_filename": "a.mp4", "isdir": 1})));
    }

    #[test]
    fn qr_image_is_svg_data_url() {
        let url = qr_png_data_url("https://wappass.baidu.com/wp/?qrlogin&t=1").unwrap();
        assert!(url.starts_with("data:image/svg+xml;base64,"));
    }

    #[test]
    fn jsonp_unescape() {
        let out = unescape_jsonp("bd__cbs__tro4ll({\"data\":{\"session\":{\"bduss\":\"x\"}},})");
        assert_eq!(out, "{\"data\":{\"session\":{\"bduss\":\"x\"}}}");
    }

    #[test]
    fn login_v5_rewrite() {
        let q = rewrite_login_v5("passport.baidu.com/genimage?x=1&loginv5_1742638146821%2Fy=2");
        assert!(q.contains("loginv5_1742638146%"));
        assert!(!q.contains("1742638146821"));
    }

    #[test]
    fn devuid_shape() {
        let d = random_devuid();
        let parts: Vec<&str> = d.split('|').collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].len(), 32);
        assert_eq!(parts[1].len(), 9);
        assert!(parts[0].chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()));
    }
}
