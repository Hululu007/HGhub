//! Quark 客户端（WebHome 网盘，宿主侧实现，不走猫源）。
//!
//! 依据 `docs/developers/webhome-quark-login-research.md`（牛二 bundle
//! 的夸克客户端类 `Hd` / 服务商类 `YH` / 扫码登录任务管理类 `Mte`）。
//! 只描述行为、不复制 bundle 代码；不照抄 `rejectUnauthorized: false`
//!（TLS 校验保持系统默认）。
//!
//! 两条链路：
//! - 扫码登录：取二维码参数 → 轮询扫码状态 → 换取 cookie（+ flush 合并）。
//! - 分享链解析：stoken → 详情 → 转存到自己盘（临时目录 `Wexfnw`）→
//!   取转码/下载地址 → 删转存件。转存件在用户盘里只存几十秒。

use crate::{PluginError, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 夸克 PC 客户端指纹（全流程统一，必须照抄）。
pub const QUARK_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) quark-cloud-drive/2.5.20 Chrome/100.0.4896.160 Electron/18.3.5.4-b478491100 Safari/537.36 Channel/pckk_other_ch";

const PR: &str = "pr=ucpro&fr=pc";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(15);
const API_TIMEOUT: Duration = Duration::from_secs(15);
/// 扫码登录任务有效期（5 分钟）。
const LOGIN_TASK_TTL: Duration = Duration::from_secs(300);
/// 轮询间隔由前端控制（1500 ms）；这里只做单次查询。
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

/// 分享详情接口没回文件列表时的错误：把服务端原话（status/message）
/// 带上，与扫码登录同款——接口通了但服务端拒了这次请求，原因就写
/// 在这两个字段里，下次失败直接看这句。
fn detail_list_error(v: &Value) -> PluginError {
    let status = v
        .pointer("/status")
        .map(|s| s.to_string())
        .unwrap_or_else(|| "-".into());
    let message = v.pointer("/message").and_then(Value::as_str).unwrap_or("-");
    invalid(format!(
        "夸克分享详情解析失败（服务端 status={} message={}）",
        status, message
    ))
}

/// 分享详情请求地址：pwd_id 与 stoken 必须 percent-encode 再拼进
/// 查询串。stoken 是服务端回的任意串，含 `+`、`&`、`=` 这类字符时原样
/// 拼接会把查询串打断，服务端报 400 非法 token（追恶 2026-11-30
/// 实测：status=400 message=Bad Parameter: [非法token]）。
fn share_detail_url(share_id: &str, stoken: &str, pdir_fid: &str, page: u32) -> String {
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    format!(
        "https://drive.quark.cn/1/clouddrive/share/sharepage/detail?{PR}&pwd_id={}&stoken={}&pdir_fid={pdir_fid}&force=0&_page={page}&_size=100&_fetch_banner=1&_fetch_share=1&_fetch_total=1&_sort=file_type:asc,file_name:asc",
        enc(share_id),
        enc(stoken),
    )
}

/// 扫码登录任务（内存里，`taskId` → 任务）。
#[derive(Clone)]
struct LoginTask {
    token: String,
    request_id: String,
    created_at: Instant,
}

#[derive(Default)]
pub struct QuarkLogin {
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
    /// 解析到的文件名（诊断用：黑屏/加载失败时看是哪个文件）。
    pub file_name: String,
}

pub struct QuarkClient {
    client: wreq::Client,
}

impl QuarkClient {
    pub fn new() -> Result<Self> {
        // 不用 Chrome149 模拟：夸克接口要的是固定的 PC 客户端指纹，
        // 由每次请求手动带 User-Agent。
        let client = wreq::Client::builder()
            .no_proxy()
            .build()
            .map_err(|e| PluginError::internal(format!("创建 Quark 客户端失败：{e}")))?;
        Ok(Self { client })
    }

    fn ua(&self, req: wreq::RequestBuilder) -> wreq::RequestBuilder {
        req.header("User-Agent", QUARK_UA)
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
                    invalid(format!("Quark 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let status = rsp.status();
        let text = rsp.text().await.unwrap_or_default();
        // 登录接口不论 HTTP 状态都接受（自己看 body）；解析接口同样先读
        // body 再判，避免把 4xx 的业务错误文案丢掉。
        let _ = status;
        serde_json::from_str(&text)
            .map_err(|_| invalid(format!("Quark 返回无效 JSON：{}", truncate_error(&text))))
    }

    async fn post_json(&self, url: &str, body: Value, cookie: Option<&str>) -> Result<Value> {
        let mut req = self
            .ua(self.client.post(url))
            .header("Content-Type", "application/json;charset=UTF-8")
            .header("Referer", "https://pan.quark.cn/")
            .header("Origin", "https://pan.quark.cn");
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
                    invalid(format!("Quark 请求失败：{}", truncate_error(&e.to_string())))
                }
            })?;
        let text = rsp.text().await.unwrap_or_default();
        serde_json::from_str(&text)
            .map_err(|_| invalid(format!("Quark 返回无效 JSON：{}", truncate_error(&text))))
    }

    // ---------- 扫码登录 ----------

    /// 开始扫码登录：取二维码参数，生成任务，返回 `(task_id, qr_url, qr_image)`。
    /// `qr_image` 是 SVG data URL，前端直接展示。
    pub async fn start_login(&self, login: &QuarkLogin) -> Result<(String, String, String)> {
        let request_id = uuid::Uuid::new_v4().to_string();
        let url = format!(
            "https://uop.quark.cn/cas/ajax/getTokenForQrcodeLogin?{PR}&sys=win32&client_id=386&v=1.2&request_id={request_id}"
        );
        let v = self.get_json(&url, None).await?;
        let token = v
            .pointer("/data/members/token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                // token 为空时把服务端原话带上：接口本身通了（能解析出
                // JSON），失败是服务端拒了这次请求——IP/风控/限流等都写
                // 在 status/message 里，下次失败直接看这句就知道原因。
                let status = v.pointer("/status").map(|s| s.to_string()).unwrap_or_else(|| "-".into());
                let message = v.pointer("/message").and_then(Value::as_str).unwrap_or("-");
                invalid(format!(
                    "夸克二维码参数获取失败（服务端 status={} message={}）",
                    status, message
                ))
            })?
            .to_string();
        let qr_url = format!(
            "https://su.quark.cn/4_eMHBJ?token={}&client_id=386&sch=pckk@other_ch&sve=3.1.8&ssb=weblogin&uc_param_str=&uc_biz_str=S:custom|OPT:SAREA@0|OPT:IMMERSIVE@1|OPT:BACK_BTN_STYLE@0",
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
        login: &QuarkLogin,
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
            "https://uop.quark.cn/cas/ajax/getServiceTicketByQrcodeToken?{PR}&sys=win32&client_id=386&v=1.2&request_id={}&token={}",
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
        // 换取 cookie。
        let cookie = self.exchange_ticket(ticket).await?;
        login.tasks.lock().unwrap().remove(task_id);
        Ok((LoginPoll::Success, Some(cookie)))
    }

    pub fn cancel_login(&self, login: &QuarkLogin, task_id: &str) {
        login.tasks.lock().unwrap().remove(task_id);
    }

    async fn exchange_ticket(&self, ticket: &str) -> Result<String> {
        let url = format!(
            "https://pan.quark.cn/desktop/account/login?{PR}&sys=win32&st={ticket}"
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
            return Err(invalid("夸克登录换取 Cookie 失败"));
        };
        let base = format!("__pus={pus};__uid={uid}");
        // flush：把响应的 set-cookie 按名合并进基础 cookie。
        let flush_url = format!(
            "https://drive-pc.quark.cn/1/clouddrive/auth/pc/flush?{PR}&sys=win32&ve=3.1.8"
        );
        let req = self
            .ua(self.client.get(&flush_url))
            .header("Referer", "https://pan.quark.cn/")
            .header("Cookie", &base);
        let rsp = req
            .timeout(LOGIN_TIMEOUT)
            .send()
            .await
            .map_err(|e| invalid(format!("Quark flush 失败：{}", truncate_error(&e.to_string()))))?;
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
            "https://drive-pc.quark.cn/1/clouddrive/file/sort?{PR}&uc_param_str=&pdir_fid=0&_page=1&_size=1&_fetch_total=1&_fetch_sub_dirs=0&_sort=file_type:asc,updated_at:desc"
        );
        match self.get_json(&url, Some(cookie)).await {
            Ok(v) => v.pointer("/data/list").map(Value::is_array).unwrap_or(false),
            Err(_) => false,
        }
    }

    /// 刷新 cookie（flush + set-cookie 合并）。返回合并后的完整 cookie；
    /// 与传入相同表示无变化。
    pub async fn refresh_cookie(&self, cookie: &str) -> Result<String> {
        let url = format!(
            "https://drive-pc.quark.cn/1/clouddrive/auth/pc/flush?{PR}&sys=win32&ve=3.1.8"
        );
        let rsp = self
            .ua(self.client.get(&url))
            .header("Referer", "https://pan.quark.cn/")
            .header("Cookie", cookie)
            .timeout(LOGIN_TIMEOUT)
            .send()
            .await
            .map_err(|e| invalid(format!("Quark 刷新 Cookie 失败：{}", truncate_error(&e.to_string()))))?;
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

    /// 取会员类型（决定下载路径与代理参数；失败时返回 None，不报错）。
    pub async fn member_type(&self, cookie: &str) -> Option<String> {
        let url = format!(
            "https://drive-pc.quark.cn/1/clouddrive/member?{PR}&sys=win32&fetch_subscribe=true&fetch_identity=true&_ch=home&ve=3.8.1"
        );
        let v = self.get_json(&url, Some(cookie)).await.ok()?;
        v.pointer("/data/member_type")
            .and_then(Value::as_str)
            .map(|s| s.to_string())
    }

    // ---------- 分享链解析 ----------

    /// 解析一条夸克分享链，返回播放地址。`passcode` 为提取码（可空）。
    /// 流程：stoken → 详情（取首个可播文件）→ 转存到自己盘 → 取地址 →
    /// 删转存件（finally）。整体超时 35 秒。
    pub async fn resolve_share(
        &self,
        share_id: &str,
        passcode: &str,
        cookie: &str,
        save_dir_id: Option<&str>,
    ) -> Result<ResolvedPlay> {
        let started = Instant::now();
        let timeout = async {
            tokio::time::sleep(RESOLVE_TIMEOUT).await;
            Err::<(), PluginError>(PluginError::timeout())
        };
        let work = async {
            // 定位阶段（取 stoken + 列分享文件）只读不写：166 实测详情
            // 接口偶尔回一个没有文件列表的 JSON，同一条链 1.5 秒后重
            // 试就通——失败重试一次，两次之间停 1 秒。
            let mut located = self.locate_playable_file(share_id, passcode).await;
            if located.is_err() {
                tokio::time::sleep(Duration::from_secs(1)).await;
                located = self.locate_playable_file(share_id, passcode).await;
            }
            let (stoken, file) = located?;
            let file = file
                .ok_or_else(|| invalid("夸克分享里没有可播放的文件"))?;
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
            // 取地址；无论成功失败都要删转存件。
            let result = self.play_links(&save_fid, &cookie, &file.file_name).await;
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

    /// 定位首个可播文件：取 stoken 再列分享文件。只读不写，供
    /// resolve_share 失败时重试一次。
    async fn locate_playable_file(
        &self,
        share_id: &str,
        passcode: &str,
    ) -> Result<(String, Option<ShareFile>)> {
        let stoken = self.share_token(share_id, passcode).await?;
        let file = self.first_playable_file(share_id, &stoken).await?;
        Ok((stoken, file))
    }

    async fn share_token(&self, share_id: &str, passcode: &str) -> Result<String> {
        let url = format!("https://drive.quark.cn/1/clouddrive/share/sharepage/token?{PR}");
        let v = self
            .post_json(
                &url,
                json!({ "pwd_id": share_id, "passcode": passcode }),
                None,
            )
            .await?;
        v.pointer("/data/stoken")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| invalid("夸克分享已失效或被删除"))
    }

/// 递归列分享文件，取首个可播文件（最多 3 层、每层 20 页、每页 100 条）。
    /// 用显式栈迭代，避免 async fn 递归（需要 Box::pin）。
    async fn first_playable_file(
        &self,
        share_id: &str,
        stoken: &str,
    ) -> Result<Option<ShareFile>> {
        // 栈元素：(目录 fid, 深度)。深度优先，先压后弹。
        let mut stack: Vec<(String, u32)> = vec![("0".to_string(), 0)];
        let mut visited = std::collections::HashSet::new();
        while let Some((pdir_fid, depth)) = stack.pop() {
            if depth > 3 || !visited.insert(pdir_fid.clone()) {
                continue;
            }
            for page in 1..=20 {
                let url = share_detail_url(share_id, stoken, &pdir_fid, page);
                let v = self.get_json(&url, None).await?;
                let list = v
                    .pointer("/data/list")
                    .and_then(Value::as_array)
                    .ok_or_else(|| detail_list_error(&v))?;
                if list.is_empty() {
                    break;
                }
                // 目录先压栈（后处理），文件先判可播。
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
                                file_name: item
                                    .get("file_name")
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
        // 先找：列根目录，找 file_name == "Wexfnw" 的目录。
        for page in 1..=5 {
            let url = format!(
                "https://drive-pc.quark.cn/1/clouddrive/file/sort?{PR}&uc_param_str=&pdir_fid=0&_page={page}&_size=100&_fetch_total=1&_fetch_sub_dirs=1&_sort=file_type:asc,updated_at:desc"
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
        // 没有则建。
        let url = format!("https://drive-pc.quark.cn/1/clouddrive/file?{PR}&uc_param_str=");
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
            .ok_or_else(|| invalid("创建夸克临时目录失败"))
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
            format!("https://drive-pc.quark.cn/1/clouddrive/share/sharepage/save?{PR}");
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
            .ok_or_else(|| invalid("夸克转存失败：没有返回 task_id"))
    }

    async fn poll_save_task(&self, task_id: &str, cookie: &str) -> Result<String> {
        for n in 0..20 {
            let url = format!(
                "https://drive-pc.quark.cn/1/clouddrive/task?{PR}&retry_index={n}&task_id={task_id}"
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
        Err(invalid("夸克转存任务超时，未获得文件 ID"))
    }

    /// 取转码地址与下载地址（并行意图；先调转码、再调下载，任一有值即返回）。
    async fn play_links(&self, fid: &str, cookie: &str, file_name: &str) -> Result<ResolvedPlay> {
        let headers = json!({
            "User-Agent": QUARK_UA,
            "Cookie": cookie,
            "Referer": "https://pan.quark.cn/",
        });
        for _ in 0..6 {
            let play_url = self.play_url(fid, cookie).await.ok().flatten();
            let download_url = self.download_url(fid, cookie).await.ok().flatten();
            if play_url.is_some() || download_url.is_some() {
                return Ok(ResolvedPlay {
                    play_url,
                    download_url,
                    headers,
                    file_name: file_name.to_string(),
                });
            }
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
        Err(invalid("夸克播放地址为空"))
    }

    async fn play_url(&self, fid: &str, cookie: &str) -> Result<Option<String>> {
        let url = format!("https://drive-pc.quark.cn/1/clouddrive/file/v2/play?{PR}");
        let v = self
            .post_json(
                &url,
                json!({ "fid": fid, "resolutions": "normal,low,high,super,2k,4k", "supports": "fmp4,m3u8" }),
                Some(cookie),
            )
            .await?;
        let list = v
            .pointer("/data/video_list")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        // 优先 4k > 2k > super > high > normal > low，找不到取任意有 url 的。
        const ORDER: [&str; 6] = ["4k", "2k", "super", "high", "normal", "low"];
        for want in ORDER {
            for item in &list {
                let res = item.get("resolution").and_then(Value::as_str).unwrap_or("");
                let url = item
                    .pointer("/video_info/url")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                if res == want {
                    if let Some(url) = url {
                        return Ok(Some(url.to_string()));
                    }
                }
            }
        }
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
        let url = format!("https://drive-pc.quark.cn/1/clouddrive/file/download?{PR}");
        let v = self
            .post_json(&url, json!({ "fids": [fid] }), Some(cookie))
            .await?;
        Ok(v.pointer("/data/0/download_url")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string()))
    }

    async fn delete_file(&self, fid: &str, cookie: &str) -> Result<()> {
        let url = format!("https://drive-pc.quark.cn/1/clouddrive/file/delete?{PR}");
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
    file_name: String,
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
        let url = qr_png_data_url("https://su.quark.cn/4_eMHBJ?token=test").unwrap();
        assert!(url.starts_with("data:image/svg+xml;base64,"));
        assert!(url.len() > 100);
    }

    #[test]
    fn detail_list_error_carries_server_status_and_message() {
        let e = detail_list_error(&json!({"status": 400, "message": "too many requests"}));
        assert_eq!(
            e.to_string(),
            "INVALID_ARGUMENT: 夸克分享详情解析失败（服务端 status=400 message=too many requests）"
        );
        let e = detail_list_error(&json!({}));
        assert_eq!(
            e.to_string(),
            "INVALID_ARGUMENT: 夸克分享详情解析失败（服务端 status=- message=-）"
        );
    }

    #[test]
    fn share_detail_url_encodes_stoken() {
        // 回归：v0.0.167 追恶实测详情接口报 400 非法 token。stoken 是
        // 服务端回的任意串，原样拼进查询串时 `+`、`&`、`=` 会把查询串
        // 打断；必须 percent-encode。普通字母数字 stoken 不变。
        let url = share_detail_url("93i0969e4b3", "ab+c&d=e%f g", "0", 1);
        assert_eq!(
            url,
            "https://drive.quark.cn/1/clouddrive/share/sharepage/detail?pr=ucpro&fr=pc&pwd_id=93i0969e4b3&stoken=ab%2Bc%26d%3De%25f+g&pdir_fid=0&force=0&_page=1&_size=100&_fetch_banner=1&_fetch_share=1&_fetch_total=1&_sort=file_type:asc,file_name:asc"
        );
        let plain = share_detail_url("abc123", "tok_en-123", "0", 2);
        assert!(plain.contains("pwd_id=abc123&stoken=tok_en-123"));
        assert!(plain.contains("_page=2"));
    }

    #[test]
    fn resolve_share_future_is_send() {
        // 回归：v0.0.164 CI 因 Serializer 跨 await 导致 future 非 Send
        // （E0277），Tauri command 编译失败。167 给 resolve_share 加
        // 了重试（sleep 跨 await），同样只检查类型，不发请求、不轮
        // 询 future。
        fn assert_send<T: Send>(_: T) {}
        let client = QuarkClient::new().unwrap();
        let fut = client.resolve_share("93i0969e4b3", "", "cookie", None);
        assert_send(fut);
    }
}
