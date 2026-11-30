//! UC 网盘客户端（WebHome 网盘，宿主侧实现，不走猫源）。
//!
//! 依据 `docs/research/webhome-pan-drives-research.md` 一、UC
//!（牛二 bundle 的 UC 客户端类 `Z1` / 扫码登录 `startUcCookie`）。
//! 与夸克是同一套 uop/CAS 体系，只换域名、client_id 与少量参数；
//! 分享解析链路与夸克逐行对应（shareToken → 详情 → 转存到自己盘
//! `Wexfnw` → task → play/download → 删转存件）。
//!
//! UC 独有的坑（研究文档 §一-5）：
//! - play/download URL 尾部强制拼 `ut=<pcUt>`；pcUt 从任意一次
//!   pc-api 响应的第一条 `set-cookie` 里取 `=` 号后的值，缓存在内存；
//!   缓存为空时用写死的分享 id 调一次 shareToken“钓”出 set-cookie。
//!   该取法照抄 bundle，未经真机验证——`ut` 到底是哪个 cookie 的值、
//!   写死的分享 id 是否长期有效，都待实测。
//! - 分享链接不支持提取码（passCode 恒为空）。
//! - 非会员转码播放要另走 TV Token（OAuth + 签名 + 固定设备指纹），
//!   本文件暂不实现：非会员调 play_links 会失败，待 TV Token 接入。
//! - `getBestPlayUrl` 取 video_list 里第一条有 url 的项，不按清晰度排序。

use crate::{PluginError, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// UC PC 客户端指纹（全流程统一，必须照抄）。
pub const UC_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) uc-cloud-drive/1.8.5 Chrome/100.0.4896.160 Electron/18.3.5.16-b62cf9c50d Safari/537.36 Channel/ucpan_other_ch";
/// UC 2.5.20 UA（仅 shareDownload 用；本文件暂未用无限线，留作接线口）。
#[allow(dead_code)]
pub const UC_DRIVE_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) uc-cloud-drive/2.5.20 Chrome/100.0.4896.160 Electron/18.3.5.4-b478491100 Safari/537.36 Channel/pckk_other_ch";

const PR: &str = "pr=UCBrowser&fr=pc";
const CLIENT_ID: &str = "529";
/// 登录/轮询/flush URL 里的硬编码 `ut`（URL 编码形态，照抄 bundle）。
const LOGIN_UT: &str = "Nk15t19U8LJVOz9oEFf1mPhjjQVjufhd5ItiyeRv0%2FSchg%3D%3D";
/// `getPcUt` 缓存为空时用来“钓” set-cookie 的写死分享 id（bundle 值，
/// 是否长期有效未确认，需真机验证）。
const FISH_SHARE_ID: &str = "1be63a79734b4";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(15);
const API_TIMEOUT: Duration = Duration::from_secs(15);
/// 扫码登录任务有效期（5 分钟）。
const LOGIN_TASK_TTL: Duration = Duration::from_secs(300);
const SAVE_DIR_NAME: &str = "Wexfnw";
/// 解析整体超时（35 秒）。
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(35);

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
    token: String,
    request_id: String,
    created_at: Instant,
}

#[derive(Default)]
pub struct UcLogin {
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
    /// 随播放地址带的请求头（UA + Cookie + Referer）。
    pub headers: Value,
}

pub struct UcClient {
    client: wreq::Client,
    /// 运行期 pcUt（play/download URL 的 `ut=` 参数）：从 pc-api 响应
    /// 的第一条 set-cookie 取 `=` 号后的值，首次取到后缓存。
    pc_ut: Mutex<Option<String>>,
}

impl UcClient {
    pub fn new() -> Result<Self> {
        let client = wreq::Client::builder()
            .no_proxy()
            .build()
            .map_err(|e| PluginError::internal(format!("创建 UC 客户端失败：{e}")))?;
        Ok(Self {
            client,
            pc_ut: Mutex::new(None),
        })
    }

    fn ua(&self, req: wreq::RequestBuilder) -> wreq::RequestBuilder {
        req.header("User-Agent", UC_UA)
    }

    /// 从一条 pc-api 响应的第一条 set-cookie 里取 `=` 号后的值当 pcUt。
    /// 只在缓存为空时记（首次取到的为准，照抄 bundle 的 `rememberPcUt`）。
    fn remember_pc_ut(&self, url: &str, headers: &wreq::header::HeaderMap) {
        if !url.contains("pc-api.uc.cn") {
            return;
        }
        let mut slot = self.pc_ut.lock().unwrap();
        if slot.as_ref().is_some_and(|s| !s.is_empty()) {
            return;
        }
        let Some(first) = headers.get_all("set-cookie").iter().next() else {
            return;
        };
        let Ok(s) = first.to_str() else { return };
        let first_pair = s.split(';').next().unwrap_or("").trim();
        if let Some((_, v)) = first_pair.split_once('=') {
            let v = v.trim().to_string();
            if !v.is_empty() {
                *slot = Some(v);
            }
        }
    }

    /// 取 play/download 用的运行期 `ut`。缓存为空时用写死分享 id 调一次
    /// shareToken“钓”出 set-cookie（bundle 的 `getPcUt`）；仍为空则返回
    /// 空串，调用方 URL 里 `ut=` 留空、由服务端决定是否接受。
    async fn get_pc_ut(&self) -> String {
        if let Some(ut) = self.pc_ut.lock().unwrap().clone() {
            if !ut.is_empty() {
                return ut;
            }
        }
        let _ = self.share_token(FISH_SHARE_ID, "").await;
        self.pc_ut
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_default()
    }

    async fn get_json(&self, url: &str, cookie: Option<&str>) -> Result<Value> {
        let mut req = self.ua(self.client.get(url));
        if let Some(cookie) = cookie {
            req = req.header("Cookie", cookie);
        }
        let rsp = req
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("UC 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        self.remember_pc_ut(url, rsp.headers());
        let text = rsp.text().await.unwrap_or_default();
        serde_json::from_str(&text)
            .map_err(|_| invalid(format!("UC 返回无效 JSON：{}", truncate_error(&text))))
    }

    async fn post_json(&self, url: &str, body: Value, cookie: Option<&str>) -> Result<Value> {
        let mut req = self
            .ua(self.client.post(url))
            .header("Content-Type", "application/json;charset=UTF-8")
            .header("Referer", "https://drive.uc.cn/")
            .header("Origin", "https://drive.uc.cn");
        if let Some(cookie) = cookie {
            req = req.header("Cookie", cookie);
        }
        let rsp = req
            .json(&body)
            .timeout(API_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    PluginError::timeout()
                } else {
                    invalid(format!("UC 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        self.remember_pc_ut(url, rsp.headers());
        let text = rsp.text().await.unwrap_or_default();
        serde_json::from_str(&text)
            .map_err(|_| invalid(format!("UC 返回无效 JSON：{}", truncate_error(&text))))
    }

    // ---------- 扫码登录 ----------

    /// 开始扫码登录：取二维码参数，生成任务，返回 `(task_id, qr_url, qr_image)`。
    /// `qr_image` 是 SVG data URL，前端直接展示。
    pub async fn start_login(&self, login: &UcLogin) -> Result<(String, String, String)> {
        let request_id = uuid::Uuid::new_v4().to_string();
        let url = format!(
            "https://api.open.uc.cn/cas/ajax/getTokenForQrcodeLogin?{PR}&sys=win32&client_id={CLIENT_ID}&v=1.2&request_id={request_id}"
        );
        let v = self.get_json(&url, None).await?;
        let token = v
            .pointer("/data/members/token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                let status = v.pointer("/status").map(|s| s.to_string()).unwrap_or_else(|| "-".into());
                let message = v.pointer("/message").and_then(Value::as_str).unwrap_or("-");
                invalid(format!(
                    "UC 二维码参数获取失败（服务端 status={} message={}）",
                    status, message
                ))
            })?
            .to_string();
        let qr_url = format!(
            "https://su.uc.cn/4_fzMj2?token={}&client_id={CLIENT_ID}&uc_param_str=dsdnfrpfbivesscpgimibtbmnijblauputogpintnwktprchmt&uc_biz_str=S%3Acustom%7CC%3Atitlebar_fix",
            url::form_urlencoded::byte_serialize(token.as_bytes()).collect::<String>()
        );
        let qr_image = qr_png_data_url(&qr_url)?;
        let task_id = uuid::Uuid::new_v4().to_string();
        login.tasks.lock().unwrap().insert(
            task_id.clone(),
            LoginTask {
                token,
                request_id,
                created_at: Instant::now(),
            },
        );
        Ok((task_id, qr_url, qr_image))
    }

    /// 轮询一次扫码状态。成功时返回 `(Success, Some(cookie))`，调用方
    /// 负责把 cookie 存下来；其余状态 cookie 为 None。
    pub async fn poll_login(
        &self,
        login: &UcLogin,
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
            "https://api.open.uc.cn/cas/ajax/getServiceTicketByQrcodeToken?{PR}&sys=win32&client_id={CLIENT_ID}&v=1.2&request_id={}&token={}&ve=1.8.5&ut={LOGIN_UT}",
            task.request_id, task.token
        );
        let v = self.get_json(&url, None).await?;
        let message = v
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !message.contains("ok") {
            return Ok((LoginPoll::Waiting, None));
        }
        let ticket = v
            .pointer("/data/members/service_ticket")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let Some(ticket) = ticket else {
            return Ok((LoginPoll::Waiting, None));
        };
        let cookie = self.exchange_ticket(ticket).await?;
        login.tasks.lock().unwrap().remove(task_id);
        Ok((LoginPoll::Success, Some(cookie)))
    }

    pub fn cancel_login(&self, login: &UcLogin, task_id: &str) {
        login.tasks.lock().unwrap().remove(task_id);
    }

    async fn exchange_ticket(&self, ticket: &str) -> Result<String> {
        let url = format!(
            "https://drive.uc.cn/desktop/account/login?{PR}&client=uc_desktop&sys=win32&st={ticket}&ve=1.8.5&ut={LOGIN_UT}"
        );
        let v = self.get_json(&url, None).await?;
        let pus = v
            .pointer("/data/pus")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let uid = v
            .pointer("/data/uid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let (Some(pus), Some(uid)) = (pus, uid) else {
            return Err(invalid("UC 登录换取 Cookie 失败"));
        };
        let base = format!("__pus={pus};__uid={uid}");
        // flush：把响应的 set-cookie 按名合并进基础 cookie。
        let flush_url = format!(
            "https://pc-api.uc.cn/1/clouddrive/auth/pc/flush?{PR}&sys=win32&ve=1.8.5&ut={LOGIN_UT}"
        );
        let req = self
            .ua(self.client.get(&flush_url))
            .header("Cookie", &base);
        let rsp = req
            .timeout(LOGIN_TIMEOUT)
            .send()
            .await
            .map_err(|e| invalid(format!("UC flush 失败：{}", truncate_error(&e.to_string()))))?;
        self.remember_pc_ut(&flush_url, rsp.headers());
        let mut merged = parse_cookie(&base);
        for value in rsp.headers().get_all("set-cookie").iter() {
            if let Ok(s) = value.to_str() {
                merge_set_cookie(&mut merged, s);
            }
        }
        Ok(merged
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";"))
    }

    // ---------- Cookie 有效性与刷新 ----------

    /// 有效性探测：列自己盘根目录 1 条，`data.list` 是数组即有效。
    pub async fn check_cookie(&self, cookie: &str) -> bool {
        let url = format!(
            "https://pc-api.uc.cn/1/clouddrive/file/sort?{PR}&pdir_fid=0&_page=1&_size=1&_fetch_total=1&_fetch_sub_dirs=0&_sort=file_type:asc,updated_at:desc"
        );
        match self.get_json(&url, Some(cookie)).await {
            Ok(v) => v.pointer("/data/list").map(Value::is_array).unwrap_or(false),
            Err(_) => false,
        }
    }

    /// 刷新 cookie（flush + set-cookie 合并）。返回合并后的完整 cookie；
    /// 与传入相同表示无变化。注意：刷新只进内存合并，不回写凭证文件
    ///（与夸克同款；bundle 的 refreshCookie 亦然）。
    pub async fn refresh_cookie(&self, cookie: &str) -> Result<String> {
        let url = format!(
            "https://pc-api.uc.cn/1/clouddrive/auth/pc/flush?{PR}&uc_param_str="
        );
        let rsp = self
            .ua(self.client.get(&url))
            .header("Cookie", cookie)
            .timeout(LOGIN_TIMEOUT)
            .send()
            .await
            .map_err(|e| invalid(format!("UC 刷新 Cookie 失败：{}", truncate_error(&e.to_string()))))?;
        self.remember_pc_ut(&url, rsp.headers());
        let mut merged = parse_cookie(cookie);
        for value in rsp.headers().get_all("set-cookie").iter() {
            if let Ok(s) = value.to_str() {
                merge_set_cookie(&mut merged, s);
            }
        }
        Ok(merged
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";"))
    }

    /// 取会员类型（决定下载路径；失败时返回 None，不报错）。
    /// 高会判定：`member_type` 非 `NORMAL` 且非 `VIP`。
    pub async fn member_type(&self, cookie: &str) -> Option<String> {
        let url = format!(
            "https://pc-api.uc.cn/1/clouddrive/member?{PR}&sys=win32&fetch_subscribe=true&_ch=home&ve=1.8.8"
        );
        let v = self.get_json(&url, Some(cookie)).await.ok()?;
        v.pointer("/data/member_type")
            .and_then(Value::as_str)
            .map(|s| s.to_string())
    }

    // ---------- 分享链解析 ----------

    /// 解析一条 UC 分享链，返回播放地址。UC 分享不支持提取码，`passcode`
    /// 恒传空串。流程：stoken → 详情（取首个可播文件）→ 转存到自己盘 →
    /// 取地址 → 删转存件（finally）。整体超时 35 秒。
    pub async fn resolve_share(
        &self,
        share_id: &str,
        cookie: &str,
        save_dir_id: Option<&str>,
    ) -> Result<ResolvedPlay> {
        let started = Instant::now();
        let timeout = async {
            tokio::time::sleep(RESOLVE_TIMEOUT).await;
            Err::<(), PluginError>(PluginError::timeout())
        };
        let work = async {
            let stoken = self.share_token(share_id, "").await?;
            let file = self
                .first_playable_file(share_id, &stoken)
                .await?
                .ok_or_else(|| invalid("UC 分享里没有可播放的文件"))?;
            // 转存前先刷新 cookie（bundle 每次取播放地址前都刷新）。
            let cookie = self.refresh_cookie(cookie).await.unwrap_or_else(|_| cookie.to_string());
            let dir_id = match save_dir_id {
                Some(id) if !id.is_empty() => id.to_string(),
                _ => self.ensure_save_dir(&cookie).await?,
            };
            let task_id = self
                .save_file(share_id, &stoken, &file.fid, &file.share_fid_token, &dir_id, &cookie)
                .await?;
            let save_fid = self.poll_save_task(&task_id, &cookie).await?;
            let result = self.play_links(&save_fid, &cookie).await;
            let _ = self.delete_file(&save_fid, &cookie).await;
            result
        };
        tokio::select! {
            r = work => r,
            e = timeout => e.map(|_| unreachable!()),
        }
        .map_err(|e| {
            if started.elapsed() >= RESOLVE_TIMEOUT {
                PluginError::timeout()
            } else {
                e
            }
        })
    }

    async fn share_token(&self, share_id: &str, _passcode: &str) -> Result<String> {
        let url = format!("https://pc-api.uc.cn/1/clouddrive/share/sharepage/token?{PR}");
        let v = self
            .post_json(
                &url,
                json!({ "pwd_id": share_id, "passcode": "" }),
                None,
            )
            .await?;
        v.pointer("/data/stoken")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| invalid("UC 分享已失效或被删除"))
    }

    /// 递归列分享文件，取首个可播文件（最多 3 层、每层 20 页、每页 100 条）。
    async fn first_playable_file(
        &self,
        share_id: &str,
        stoken: &str,
    ) -> Result<Option<ShareFile>> {
        let mut stack: Vec<(String, u32)> = vec![("0".to_string(), 0)];
        let mut visited = std::collections::HashSet::new();
        while let Some((pdir_fid, depth)) = stack.pop() {
            if depth > 3 || !visited.insert(pdir_fid.clone()) {
                continue;
            }
            for page in 1..=20 {
                let url = format!(
                    "https://pc-api.uc.cn/1/clouddrive/share/sharepage/detail?{PR}&pwd_id={share_id}&stoken={stoken}&pdir_fid={pdir_fid}&force=0&_page={page}&_size=100&_fetch_banner=1&_fetch_share=1&_fetch_total=1&_sort=file_type:asc,file_name:asc"
                );
                let v = self.get_json(&url, None).await?;
                let list = v
                    .pointer("/data/list")
                    .and_then(Value::as_array)
                    .ok_or_else(|| invalid("UC 分享详情解析失败"))?;
                if list.is_empty() {
                    break;
                }
                let mut dirs: Vec<String> = Vec::new();
                for item in list {
                    let is_file = item.get("file").and_then(Value::as_bool).unwrap_or(false);
                    if is_file {
                        if is_playable(item) {
                            return Ok(Some(ShareFile {
                                fid: item
                                    .get("fid")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                                share_fid_token: item
                                    .get("share_fid_token")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            }));
                        }
                    } else if depth < 3 {
                        let fid = item.get("fid").and_then(Value::as_str).unwrap_or("");
                        if !fid.is_empty() {
                            dirs.push(fid.to_string());
                        }
                    }
                }
                for dir in dirs.into_iter().rev() {
                    stack.push((dir, depth + 1));
                }
                if list.len() < 100 {
                    break;
                }
            }
        }
        Ok(None)
    }

    /// 找/建临时目录 `Wexfnw`，返回它的 fid。
    async fn ensure_save_dir(&self, cookie: &str) -> Result<String> {
        for page in 1..=5 {
            let url = format!(
                "https://pc-api.uc.cn/1/clouddrive/file/sort?{PR}&pdir_fid=0&_page={page}&_size=100&_fetch_total=1&_fetch_sub_dirs=1&_sort=file_type:asc,updated_at:desc"
            );
            let v = self.get_json(&url, Some(cookie)).await?;
            let list = v.pointer("/data/list").and_then(Value::as_array);
            let Some(list) = list else { break };
            for item in list {
                let is_dir = !item.get("file").and_then(Value::as_bool).unwrap_or(true);
                let name = item.get("file_name").and_then(Value::as_str).unwrap_or("");
                if is_dir && name == SAVE_DIR_NAME {
                    if let Some(fid) = item.get("fid").and_then(Value::as_str) {
                        return Ok(fid.to_string());
                    }
                }
            }
            if list.len() < 100 {
                break;
            }
        }
        let url = format!("https://pc-api.uc.cn/1/clouddrive/file?{PR}&uc_param_str=");
        let v = self
            .post_json(
                &url,
                json!({ "pdir_fid": "0", "file_name": SAVE_DIR_NAME, "dir_path": "", "dir_init_lock": false }),
                Some(cookie),
            )
            .await?;
        v.pointer("/data/fid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| invalid("创建 UC 临时目录失败"))
    }

    async fn save_file(
        &self,
        share_id: &str,
        stoken: &str,
        fid: &str,
        fid_token: &str,
        to_dir: &str,
        cookie: &str,
    ) -> Result<String> {
        let url =
            format!("https://pc-api.uc.cn/1/clouddrive/share/sharepage/save?{PR}");
        let v = self
            .post_json(
                &url,
                json!({
                    "fid_list": [fid],
                    "fid_token_list": [fid_token],
                    "pdir_fid": "0",
                    "to_pdir_fid": to_dir,
                    "pwd_id": share_id,
                    "stoken": stoken,
                }),
                Some(cookie),
            )
            .await?;
        v.pointer("/data/task_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| invalid("UC 转存失败：没有返回 task_id"))
    }

    async fn poll_save_task(&self, task_id: &str, cookie: &str) -> Result<String> {
        for n in 0..20 {
            let url = format!(
                "https://pc-api.uc.cn/1/clouddrive/task?{PR}&retry_index={n}&task_id={task_id}"
            );
            let v = self.get_json(&url, Some(cookie)).await?;
            if let Some(fid) = v
                .pointer("/data/save_as/save_as_top_fids/0")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Ok(fid.to_string());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(invalid("UC 转存任务超时，未获得文件 ID"))
    }

    /// 取转码地址与下载地址（先调转码、再调下载，任一有值即返回）。
    /// 非会员没有转码播放（要 TV Token，本文件暂不实现），此时 play_url
    /// 为空，只剩 download_url；两者都空即报错。
    async fn play_links(&self, fid: &str, cookie: &str) -> Result<ResolvedPlay> {
        let headers = json!({
            "User-Agent": UC_UA,
            "Cookie": cookie,
            "Referer": "https://drive.uc.cn/",
        });
        for _ in 0..6 {
            let play_url = self.play_url(fid, cookie).await.ok().flatten();
            let download_url = self.download_url(fid, cookie).await.ok().flatten();
            if play_url.is_some() || download_url.is_some() {
                return Ok(ResolvedPlay {
                    play_url,
                    download_url,
                    headers,
                });
            }
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
        Err(invalid("UC 播放地址为空"))
    }

    async fn play_url(&self, fid: &str, cookie: &str) -> Result<Option<String>> {
        let ut = self.get_pc_ut().await;
        let url = format!("https://pc-api.uc.cn/1/clouddrive/file/v2/play?{PR}&sys=win32&ve=1.8.5&ut={ut}");
        let v = self
            .post_json(
                &url,
                json!({ "fid": fid, "resolutions": "low,normal,high,super,2k,4k", "supports": "fmp4,m3u8" }),
                Some(cookie),
            )
            .await?;
        let list = v
            .pointer("/data/video_list")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        // UC 的 getBestPlayUrl 取第一条有 url 的项，不按清晰度排序（与夸克不同）。
        for item in &list {
            if let Some(url) = item
                .pointer("/video_info/url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Ok(Some(url.to_string()));
            }
        }
        Ok(None)
    }

    async fn download_url(&self, fid: &str, cookie: &str) -> Result<Option<String>> {
        let ut = self.get_pc_ut().await;
        let url = format!("https://pc-api.uc.cn/1/clouddrive/file/download?{PR}&sys=win32&ve=1.8.5&ut={ut}");
        let v = self
            .post_json(&url, json!({ "fids": [fid] }), Some(cookie))
            .await?;
        Ok(v.pointer("/data/0/download_url")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string()))
    }

    async fn delete_file(&self, fid: &str, cookie: &str) -> Result<()> {
        let url = format!("https://pc-api.uc.cn/1/clouddrive/file/delete?{PR}");
        let _ = self
            .post_json(
                &url,
                json!({ "action_type": 2, "filelist": [fid], "exclude_fids": [] }),
                Some(cookie),
            )
            .await;
        Ok(())
    }
}

struct ShareFile {
    fid: String,
    share_fid_token: String,
}

/// 可播判定：视频/音频分类，或 octet-stream，或常见视频/音频扩展名。
fn is_playable(item: &Value) -> bool {
    let category = item.get("obj_category").and_then(Value::as_str).unwrap_or("");
    let format_type = item.get("format_type").and_then(Value::as_str).unwrap_or("");
    if category == "video" || category == "audio" {
        return true;
    }
    if format_type == "application/octet-stream" {
        return true;
    }
    let name = item.get("file_name").and_then(Value::as_str).unwrap_or("");
    let lower = name.to_ascii_lowercase();
    const EXTS: [&str; 12] = [
        ".mp4", ".mkv", ".mov", ".ts", ".m3u8", ".avi", ".flv", ".iso", ".mp3", ".flac",
        ".aac", ".m4a",
    ];
    EXTS.iter().any(|e| lower.ends_with(e))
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
        let mut m = parse_cookie("__pus=a;__uid=b;foo=1");
        merge_set_cookie(&mut m, "__uid=c; Path=/; HttpOnly");
        merge_set_cookie(&mut m, "newkey=v; Path=/");
        let s: String = m
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";");
        assert_eq!(s, "__pus=a;__uid=c;foo=1;newkey=v");
    }

    #[test]
    fn playable_detection() {
        assert!(is_playable(&json!({"obj_category": "video", "file_name": "a.bin"})));
        assert!(is_playable(&json!({"obj_category": "file", "file_name": "a.mp4"})));
        assert!(!is_playable(&json!({"obj_category": "file", "file_name": "a.txt"})));
    }

    #[test]
    fn qr_image_is_svg_data_url() {
        let url = qr_png_data_url("https://su.uc.cn/4_fzMj2?token=test").unwrap();
        assert!(url.starts_with("data:image/svg+xml;base64,"));
        assert!(url.len() > 100);
    }

    #[test]
    fn pc_ut_remembered_from_first_set_cookie_only() {
        let client = UcClient::new().unwrap();
        let mut headers = wreq::header::HeaderMap::new();
        headers.append(
            "set-cookie",
            wreq::header::HeaderValue::from_static("__pus=utvalue123; Path=/; HttpOnly"),
        );
        headers.append(
            "set-cookie",
            wreq::header::HeaderValue::from_static("other=zzz; Path=/"),
        );
        client.remember_pc_ut("https://pc-api.uc.cn/1/clouddrive/file/sort", &headers);
        assert_eq!(
            client.pc_ut.lock().unwrap().as_deref(),
            Some("utvalue123")
        );
        // 非 pc-api 响应不记；已有值时不覆盖。
        let mut headers2 = wreq::header::HeaderMap::new();
        headers2.append(
            "set-cookie",
            wreq::header::HeaderValue::from_static("different=999; Path=/"),
        );
        client.remember_pc_ut("https://api.open.uc.cn/cas/ajax/getTokenForQrcodeLogin", &headers2);
        assert_eq!(
            client.pc_ut.lock().unwrap().as_deref(),
            Some("utvalue123")
        );
        client.remember_pc_ut("https://pc-api.uc.cn/1/clouddrive/file/sort", &headers2);
        assert_eq!(
            client.pc_ut.lock().unwrap().as_deref(),
            Some("utvalue123")
        );
    }
}
