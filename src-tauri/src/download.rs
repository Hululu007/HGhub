//! 当前资源的下载：经回环播放地址取流，存到文稿/Downloads。
//!
//! 只消费已有的回环地址（media.url），不改媒体服务器、不改插件协议。
//! 直链文件（MP4 等）直接流式写盘，不读入内存；HLS 先取清单、再按顺序
//! 取分片拼成一个文件（TS 直接拼，fMP4 先写 MAP 初始化段再拼媒体分片）。
//! fMP4 源若把音频放在独立的 EXT-X-MEDIA 清单里（主清单的
//! #EXT-X-STREAM-INF 带 AUDIO="..."），只下视频分片拼出的文件没有音轨，
//! 本机播就没声音——这时把音频清单的分片也取下来合轨（见 fmp4.rs），
//! 音频没有初始化段（如 TS 音频）时仍只存视频，不拼坏文件。
//! 协议 09 §5/§6：下载与播放分别排队，一次只下一个，让位于前台播放；
//! 续传只在容器与范围连续性允许时进行：直链用 HTTP Range 续写，单路
//! HLS 按分片地址表核对后跳过已下分片；合轨（视频+音频交错）与清单
//! 变化时重启当前文件，不拼接不兼容字节。中途失败保留 .part 与续传
//! 状态（.part.json），重新下载同一集时接着续传；加密 HLS
//! （EXT-X-KEY）与 BYTERANGE 分片暂不支持，明确报错，不拼出损坏文件。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use wreq::StatusCode;
use futures_util::stream::BoxStream;
use futures_util::StreamExt;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use url::Url;

use crate::fmp4;

/// 同时只允许一个下载（协议 09 §6：下载队列让位于前台播放；顺序取流
/// 也避免多个下载抢媒体传输许可）。
static DOWNLOADING: AtomicBool = AtomicBool::new(false);

/// 暂停/取消单个下载（下载管理里的暂停/开始/删除）。
/// PAUSED 为真时下载循环在取下一块前等待；CANCELLED 为真时下载循环
/// 中止并返回“已取消”。暂停/取消都不删 .part——续传时接着写。
static PAUSED: AtomicBool = AtomicBool::new(false);
static CANCELLED: AtomicBool = AtomicBool::new(false);

/// 当前下载的（标题，文件夹）：供删除进行中下载时定位 .part。
/// download_media 开始时记下，结束时清掉。
static CURRENT_DOWNLOAD: std::sync::Mutex<Option<(String, Option<String>)>> =
    std::sync::Mutex::new(None);

/// 下载循环里每个分片/数据块前调用：已取消返回 Err，已暂停则等待。
async fn check_pause_cancel() -> Result<(), String> {
    if CANCELLED.load(Ordering::Acquire) {
        return Err("下载已取消".to_string());
    }
    while PAUSED.load(Ordering::Acquire) {
        if CANCELLED.load(Ordering::Acquire) {
            return Err("下载已取消".to_string());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(())
}

/// 续传状态（存在 .part 的同名 .json 里）：直链记总量，HLS 记已下分片
/// 与分片地址表（续传时重取清单、核对地址表一致才跳过已下分片）。
#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct ResumeState {
    kind: String,
    total: Option<u64>,
    #[serde(default)]
    segments_done: usize,
    #[serde(default)]
    segments_total: usize,
    #[serde(default)]
    segment_uris: Vec<String>,
}

fn sidecar_path(part: &PathBuf) -> PathBuf {
    PathBuf::from(format!("{}.json", part.display()))
}

async fn read_resume_state(part: &PathBuf) -> Option<ResumeState> {
    let text = tokio::fs::read_to_string(sidecar_path(part)).await.ok()?;
    serde_json::from_str(&text).ok()
}

async fn write_resume_state(part: &PathBuf, state: &ResumeState) {
    let text = match serde_json::to_string(state) {
        Ok(t) => t,
        Err(_) => return,
    };
    let _ = tokio::fs::write(sidecar_path(part), text).await;
}

async fn discard_resume_state(part: &PathBuf) {
    let _ = tokio::fs::remove_file(sidecar_path(part)).await;
}

/// 暂停当前下载（仅进行中有效）。下载循环在下一块前停住等待。
#[tauri::command]
pub async fn pause_download() -> Result<(), String> {
    if !DOWNLOADING.load(Ordering::Relaxed) {
        return Err("没有正在进行的下载".to_string());
    }
    PAUSED.store(true, Ordering::Release);
    Ok(())
}

/// 继续被暂停的下载。
#[tauri::command]
pub async fn resume_download() -> Result<(), String> {
    if !DOWNLOADING.load(Ordering::Relaxed) {
        return Err("没有正在进行的下载".to_string());
    }
    PAUSED.store(false, Ordering::Release);
    Ok(())
}

/// 取消当前下载。下载循环中止，.part 与续传状态保留，可重新下载续传；
/// 要彻底删掉未完成文件，用 delete_download 删 .part。
#[tauri::command]
pub async fn cancel_download() -> Result<(), String> {
    if !DOWNLOADING.load(Ordering::Relaxed) {
        return Err("没有正在进行的下载".to_string());
    }
    CANCELLED.store(true, Ordering::Release);
    PAUSED.store(false, Ordering::Release);
    Ok(())
}

/// 删除进行中的下载：先取消，等下载循环真正退出（DOWNLOADING 释放），
/// 再按当前下载的标题找到 .part 与续传状态删掉。删完不可续传。
#[tauri::command]
pub async fn delete_active_download(app: AppHandle) -> Result<(), String> {
    if !DOWNLOADING.load(Ordering::Relaxed) {
        return Err("没有正在进行的下载".to_string());
    }
    let current = {
        let cur = CURRENT_DOWNLOAD.lock().unwrap();
        cur.clone()
    };
    let (name, folder) = match current {
        Some(v) => v,
        None => return Err("没有正在进行的下载".to_string()),
    };
    CANCELLED.store(true, Ordering::Release);
    PAUSED.store(false, Ordering::Release);
    // 等下载循环退出（最长 5 秒），再删文件，避免删文件时还在写。
    for _ in 0..50 {
        if !DOWNLOADING.load(Ordering::Relaxed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let dir = app
        .path()
        .document_dir()
        .map_err(|e| e.to_string())?
        .join("Downloads");
    let dir = match folder.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
        Some(folder) => dir.join(sanitize_filename(folder)),
        None => dir,
    };
    if let Some((part, _)) = find_resume_part(&dir, &name).await {
        discard_part(&part).await;
        discard_resume_state(&part).await;
    }
    Ok(())
}

struct DownloadGuard;

impl DownloadGuard {
    fn acquire() -> Result<Self, String> {
        DOWNLOADING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .map(|_| DownloadGuard)
            .map_err(|_| "已有下载进行中，请稍候".to_string())
    }
}

impl Drop for DownloadGuard {
    fn drop(&mut self) {
        DOWNLOADING.store(false, Ordering::Release);
    }
}

/// 下载完成返回给前端的结果。
#[derive(Serialize, Clone)]
pub struct DownloadResult {
    pub path: String,
    pub bytes: u64,
    #[serde(rename = "durationSec")]
    pub duration_sec: Option<f64>,
    pub live: bool,
}

/// 进度事件（download-progress）的载荷，按 download_id 过滤。
#[derive(Serialize, Clone)]
struct DownloadProgress {
    id: String,
    downloaded: u64,
    total: Option<u64>,
    #[serde(rename = "segmentsDone")]
    segments_done: Option<usize>,
    #[serde(rename = "segmentsTotal")]
    segments_total: Option<usize>,
}

/// 清单最多读 8 MiB（清单只是文本；超过即异常，不继续读）。
const MAX_PLAYLIST_BYTES: usize = 8 * 1024 * 1024;

/// wreq 响应体流（Box 起来才能在 download_inner 里先读第一块嗅探、
/// 再传给 download_progressive / read_playlist_text）。
type BodyStream = BoxStream<'static, wreq::Result<bytes::Bytes>>;

#[tauri::command]
pub async fn download_media(
    app: AppHandle,
    url: String,
    name: String,
    download_id: String,
    folder: Option<String>,
) -> Result<DownloadResult, String> {
    let _guard = DownloadGuard::acquire()?;
    // 新一次下载从未暂停/未取消开始（上一轮的暂停/取消不带到这一轮）。
    PAUSED.store(false, Ordering::Release);
    CANCELLED.store(false, Ordering::Release);
    {
        let mut cur = CURRENT_DOWNLOAD.lock().unwrap();
        *cur = Some((name.clone(), folder.clone()));
    }
    let r = download_inner(&app, &url, &name, &download_id, folder.as_deref()).await;
    {
        let mut cur = CURRENT_DOWNLOAD.lock().unwrap();
        *cur = None;
    }
    r
}

/// 续传分支的结果：Ok 是续传成功；Restart 是续传条件不满足，删掉
/// .part 回到全新下载；Fatal 是不可恢复的错误，直接返回。
enum ResumeAbort {
    Restart,
    Fatal(String),
}

/// 在下载目录里找同名 .part + 续传状态（.part.json）：取最近修改的
/// 一个；没有 .part 或没有状态文件时返回 None（当全新下载）。
async fn find_resume_part(dir: &PathBuf, name: &str) -> Option<(PathBuf, ResumeState)> {
    let stem = sanitize_filename(name);
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(e) => e,
        Err(_) => return None,
    };
    let mut best: Option<(PathBuf, ResumeState, std::time::SystemTime)> = None;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let fname = entry.file_name().to_string_lossy().into_owned();
        if !fname.starts_with(&stem) || !fname.ends_with(".part") {
            continue;
        }
        let state = match read_resume_state(&path).await {
            Some(s) => s,
            None => continue,
        };
        let mtime = entry.metadata().await.ok()?.modified().ok()?;
        let replace = match &best {
            Some((_, _, t)) => mtime > *t,
            None => true,
        };
        if replace {
            best = Some((path, state, mtime));
        }
    }
    best.map(|(p, s, _)| (p, s))
}

async fn download_inner(
    app: &AppHandle,
    url: &str,
    name: &str,
    download_id: &str,
    folder: Option<&str>,
) -> Result<DownloadResult, String> {
    let base = Url::parse(url).map_err(|_| "播放地址无效".to_string())?;
    // 回环播放地址直连：不走代理（原 reqwest 无 features 即无代理功能，
    // 这里显式 no_proxy 保持原样）；Chrome 指纹模拟对回环无实际作用，
    // 只为全项目用同一套客户端。
    let client = wreq::Client::builder()
        .emulation(wreq_util::Profile::Chrome149)
        .no_proxy()
        .connect_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("无法建立下载连接：{e}"))?;
    let dir = app
        .path()
        .document_dir()
        .map_err(|e| e.to_string())?
        .join("Downloads");
    // 多集资源按文件夹归类：folder 是资源名（如作品标题），分集文件
    // 存进 Downloads/<folder>/；单文件资源不传 folder，直接散放在
    // Downloads 下。文件夹名走与文件名同一套清理规则（非法字符换 _、
    // 超长截断），空串当没传。
    let dir = match folder.map(str::trim).filter(|f| !f.is_empty()) {
        Some(folder) => dir.join(sanitize_filename(folder)),
        None => dir,
    };
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("无法创建下载目录：{e}"))?;

    // 续传：同名 .part + 续传状态在，先按状态里的类型走续传分支；
    // 直链用 Range 续写，HLS 在取到清单后核对分片表再跳过已下分片。
    // 续传条件不满足（服务器不支持 Range、清单变了）时删掉 .part、
    // 回到全新下载（协议 09 §5：只在连续性允许时续传，否则重启）。
    let resume = find_resume_part(&dir, name).await;
    if let Some((ref part, ref state)) = resume {
        if state.kind == "direct" {
            match download_direct_resume(app, &client, url, part, state, download_id).await {
                Ok(r) => return Ok(r),
                Err(ResumeAbort::Restart) => {
                    discard_part(part).await;
                    discard_resume_state(part).await;
                }
                Err(ResumeAbort::Fatal(e)) => {
                    discard_part(part).await;
                    discard_resume_state(part).await;
                    return Err(e);
                }
            }
        }
    }

    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| download_error(&e))?;
    check_status(resp.status())?;
    let content_type = resp
        .headers()
        .get(wreq::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let total = resp.content_length();

    // 先读第一块：回环服务器给清单的 Content-Type 是 mpegurl；个别
    // 情况下类型不对时再按内容嗅探（#EXTM3U）。wreq 没有 Response::chunk()，
    // 先把响应体转成流，读完第一块再把流传给后面的函数。
    let mut stream: BodyStream = Box::pin(resp.bytes_stream());
    let first = stream.next().await.transpose().map_err(|e| download_error(&e))?;
    let mut head: Vec<u8> = Vec::new();
    if let Some(b) = &first {
        head.extend_from_slice(b);
    }
    let is_playlist = content_type.contains("mpegurl") || head.starts_with(b"#EXTM3U");
    if is_playlist {
        let text = read_playlist_text(stream, head).await?;
        let resume_hls = match &resume {
            Some((_, s)) if s.kind == "hls" => Some(s.clone()),
            _ => None,
        };
        return download_hls(app, &client, &base, &dir, name, download_id, &text, resume_hls).await;
    }
    // 直链文件：扩展名按 Content-Type 定，流式写盘。
    let ext = extension_for_content_type(&content_type);
    let (path, part) = output_paths(&dir, name, ext);
    match download_progressive(app, stream, head, &part, download_id, total).await {
        Ok(bytes) => {
            discard_resume_state(&part).await;
            finish_part(&part, &path).await?;
            Ok(DownloadResult {
                path: path_string(&path),
                bytes,
                duration_sec: None,
                live: false,
            })
        }
        Err(e) => {
            // 中断后保留 .part 与续传状态（已写数据可续传）；还没写
            // 数据时删掉空 .part。续传状态在 download_progressive 里
            // 随进度写，这里只补写一次总量。
            keep_for_resume(&part, total).await;
            Err(e)
        }
    }
}

/// 直链续传：.part 已有 N 字节时发 Range: bytes=N- 续写。服务器回
/// 206 接着写；回 200 说明不支持 Range，删掉 .part 重启；回 416
/// 说明范围无效（.part 已完整或大于文件），删掉重下。
async fn download_direct_resume(
    app: &AppHandle,
    client: &wreq::Client,
    url: &str,
    part: &PathBuf,
    state: &ResumeState,
    download_id: &str,
) -> Result<DownloadResult, ResumeAbort> {
    let offset = match tokio::fs::metadata(part).await {
        Ok(m) => m.len(),
        Err(_) => return Err(ResumeAbort::Restart),
    };
    if offset == 0 {
        return Err(ResumeAbort::Restart);
    }
    let resp = client
        .get(url)
        .header(wreq::header::RANGE, format!("bytes={offset}-"))
        .send()
        .await
        .map_err(|e| ResumeAbort::Fatal(download_error(&e)))?;
    if resp.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        return Err(ResumeAbort::Restart);
    }
    if resp.status() != StatusCode::PARTIAL_CONTENT {
        // 200 等：服务器不支持 Range，从头下。
        return Err(ResumeAbort::Restart);
    }
    check_status(resp.status()).map_err(ResumeAbort::Fatal)?;
    let total = resp
        .headers()
        .get(wreq::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit('/').next())
        .and_then(|v| v.parse::<u64>().ok())
        .or(state.total);
    let stream: BodyStream = Box::pin(resp.bytes_stream());
    let final_path = part.with_extension("");
    let final_path = strip_part_suffix(&final_path);
    match download_progressive_resume(app, stream, part, offset, download_id, total).await {
        Ok(bytes) => {
            discard_resume_state(part).await;
            finish_part(part, &final_path)
                .await
                .map_err(ResumeAbort::Fatal)?;
            Ok(DownloadResult {
                path: path_string(&final_path),
                bytes,
                duration_sec: None,
                live: false,
            })
        }
        Err(e) => {
            keep_for_resume(part, total).await;
            Err(ResumeAbort::Fatal(e))
        }
    }
}

/// .part 去掉末尾的 .part 后缀，得正式文件名（.part.json 不在此）。
fn strip_part_suffix(path: &PathBuf) -> PathBuf {
    let s = path.display().to_string();
    match s.strip_suffix(".part") {
        Some(stripped) => PathBuf::from(stripped),
        None => path.clone(),
    }
}

/// 中断后保留续传条件：.part 有数据时写续传状态（直链记总量）；
/// .part 不存在或为空时删掉（没东西可续传）。
async fn keep_for_resume(part: &PathBuf, total: Option<u64>) {
    let size = tokio::fs::metadata(part).await.map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        discard_part(part).await;
        discard_resume_state(part).await;
        return;
    }
    // 只在还没有状态时补写（download_progressive / HLS 里已随进度
    // 写过状态的，以那份为准，不覆盖分片表）。
    if read_resume_state(part).await.is_none() {
        write_resume_state(
            part,
            &ResumeState {
                kind: "direct".to_string(),
                total,
                segments_done: 0,
                segments_total: 0,
                segment_uris: Vec::new(),
            },
        )
        .await;
    }
}

/// 直链文件：把已读的第一块与剩余响应流式写盘。先写续传状态
/// （kind=direct + 总量），中断后重下能按 .part 大小 Range 续写。
async fn download_progressive(
    app: &AppHandle,
    mut stream: BodyStream,
    head: Vec<u8>,
    part: &PathBuf,
    download_id: &str,
    total: Option<u64>,
) -> Result<u64, String> {
    write_resume_state(
        part,
        &ResumeState {
            kind: "direct".to_string(),
            total,
            segments_done: 0,
            segments_total: 0,
            segment_uris: Vec::new(),
        },
    )
    .await;
    let mut file = File::create(part)
        .await
        .map_err(|e| format!("无法创建下载文件：{e}"))?;
    let mut downloaded: u64 = 0;
    if !head.is_empty() {
        file.write_all(&head)
            .await
            .map_err(|e| format!("写入失败：{e}"))?;
        downloaded += head.len() as u64;
        emit_progress(app, download_id, downloaded, total, None, None);
    }
    while let Some(chunk) = stream.next().await.transpose().map_err(|e| download_error(&e))? {
        check_pause_cancel().await?;
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("写入失败：{e}"))?;
        downloaded += chunk.len() as u64;
        emit_progress(app, download_id, downloaded, total, None, None);
    }
    file.flush().await.map_err(|e| format!("写入失败：{e}"))?;
    Ok(downloaded)
}

/// 直链续传：.part 已有 offset 字节，打开追加模式接着写（不截断）。
/// total 是续传响应里 Content-Range 给出的总量（没有时沿用旧状态）。
async fn download_progressive_resume(
    app: &AppHandle,
    mut stream: BodyStream,
    part: &PathBuf,
    offset: u64,
    download_id: &str,
    total: Option<u64>,
) -> Result<u64, String> {
    let mut file = tokio::fs::OpenOptions::new()
        .append(true)
        .open(part)
        .await
        .map_err(|e| format!("无法打开下载文件：{e}"))?;
    let mut downloaded: u64 = offset;
    emit_progress(app, download_id, downloaded, total, None, None);
    while let Some(chunk) = stream.next().await.transpose().map_err(|e| download_error(&e))? {
        check_pause_cancel().await?;
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("写入失败：{e}"))?;
        downloaded += chunk.len() as u64;
        emit_progress(app, download_id, downloaded, total, None, None);
    }
    file.flush().await.map_err(|e| format!("写入失败：{e}"))?;
    Ok(downloaded)
}

/// 清单只是文本：把剩余响应读进内存（有上限），转 UTF-8。
async fn read_playlist_text(
    mut stream: BodyStream,
    head: Vec<u8>,
) -> Result<String, String> {
    let mut buf = head;
    while let Some(chunk) = stream.next().await.transpose().map_err(|e| download_error(&e))? {
        if buf.len() + chunk.len() > MAX_PLAYLIST_BYTES {
            return Err("播放清单过大，暂不支持下载".to_string());
        }
        buf.extend_from_slice(&chunk);
    }
    String::from_utf8(buf).map_err(|_| "播放清单不是有效文本".to_string())
}

struct Variant {
    uri: String,
    bandwidth: u64,
    /// #EXT-X-STREAM-INF 上的 AUDIO="..."，指向音频组（GROUP-ID）。
    audio: Option<String>,
}

/// 主清单里的一个音频组（#EXT-X-MEDIA:TYPE=AUDIO）。
#[derive(Clone)]
struct AudioGroup {
    group_id: String,
    uri: String,
    default: bool,
}

struct MediaPlaylist {
    /// 主清单（多清晰度）还是媒体清单（分片）。
    master: bool,
    variants: Vec<Variant>,
    segments: Vec<(String, f64)>,
    init: Option<String>,
    /// 没有 #EXT-X-ENDLIST 即直播：只下当前窗口的分片，存成一段片段。
    live: bool,
    /// 只在主清单里有：独立音频组的清单地址。
    audio_groups: Vec<AudioGroup>,
}

fn parse_media_playlist(text: &str) -> Result<MediaPlaylist, String> {
    // 加密分片不能直接拼（要密钥解密），BYTERANGE 分片不是独立文件，
    // 都明确拒绝，不拼出损坏文件（协议 09 §4）。
    for line in text.lines() {
        if line.starts_with("#EXT-X-KEY") && !line.contains("METHOD=NONE") {
            return Err("加密视频暂不支持下载".to_string());
        }
    }
    if text.contains("BYTERANGE") {
        return Err("该视频暂不支持下载（分片按字节范围切分）".to_string());
    }
    let live = !text.contains("#EXT-X-ENDLIST");
    let master = text.contains("#EXT-X-STREAM-INF");
    let mut variants: Vec<Variant> = Vec::new();
    let mut segments: Vec<(String, f64)> = Vec::new();
    let mut init: Option<String> = None;
    let mut audio_groups: Vec<AudioGroup> = Vec::new();
    let mut pending_bandwidth: Option<u64> = None;
    let mut pending_audio: Option<String> = None;
    let mut pending_duration: Option<f64> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA:") {
            // 独立音频组：只收 TYPE=AUDIO 的；URI 是相对主清单的地址。
            let attrs = parse_attrs(rest);
            let get = |k: &str| attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            if get("TYPE").as_deref() == Some("AUDIO") {
                if let (Some(group_id), Some(uri)) = (get("GROUP-ID"), get("URI")) {
                    audio_groups.push(AudioGroup {
                        group_id,
                        uri,
                        default: get("DEFAULT").as_deref() == Some("YES"),
                    });
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let attrs = parse_attrs(rest);
            pending_bandwidth = attrs
                .iter()
                .find(|(k, _)| k == "BANDWIDTH")
                .and_then(|(_, v)| v.parse().ok());
            pending_audio = attrs
                .iter()
                .find(|(k, _)| k == "AUDIO")
                .map(|(_, v)| v.clone());
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            init = extract_uri_attr(rest);
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            pending_duration = rest.split(',').next().and_then(|v| v.trim().parse().ok());
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if master {
            variants.push(Variant {
                uri: line.to_string(),
                bandwidth: pending_bandwidth.take().unwrap_or(0),
                audio: pending_audio.take(),
            });
        } else {
            segments.push((line.to_string(), pending_duration.take().unwrap_or(0.0)));
        }
    }
    Ok(MediaPlaylist {
        master,
        variants,
        segments,
        init,
        live,
        audio_groups,
    })
}

/// 逗号分隔的属性表（`BANDWIDTH=123,AUDIO="a"`）：值可带引号，引号里的
/// 逗号不切分；返回的键名与值都不带引号与空白。
fn parse_attrs(rest: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for ch in rest.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                cur.push(ch);
            }
            ',' if !quoted => {
                push_attr(&mut out, std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    push_attr(&mut out, cur);
    out
}

fn push_attr(out: &mut Vec<(String, String)>, part: String) {
    let part = part.trim();
    if part.is_empty() {
        return;
    }
    if let Some((k, v)) = part.split_once('=') {
        out.push((
            k.trim().to_string(),
            v.trim().trim_matches('"').to_string(),
        ));
    }
}

/// 从 `URI="..."` 这类属性里取值。
fn extract_uri_attr(rest: &str) -> Option<String> {
    rest.split(',')
        .find_map(|kv| kv.trim().strip_prefix("URI="))
        .map(|v| v.trim_matches('"').to_string())
}

/// 小文本（子清单）直接读全。
async fn fetch_text(client: &wreq::Client, url: &str) -> Result<String, String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| download_error(&e))?;
    check_status(resp.status())?;
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| download_error(&e))?;
    if bytes.len() > MAX_PLAYLIST_BYTES {
        return Err("播放清单过大，暂不支持下载".to_string());
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| "播放清单不是有效文本".to_string())
}

async fn download_hls(
    app: &AppHandle,
    client: &wreq::Client,
    base: &Url,
    dir: &PathBuf,
    name: &str,
    download_id: &str,
    text: &str,
    resume: Option<ResumeState>,
) -> Result<DownloadResult, String> {
    // 主清单只取一档（带宽最高的一档，没有带宽信息时取第一档），
    // 再按它的媒体清单下分片。分片地址按所在清单的地址解析（子清单在
    // 子目录里时，相对地址要以子清单为准，不是以主清单）。
    let mut playlist = parse_media_playlist(text)?;
    let mut video_base = base.clone();
    let mut audio_url: Option<Url> = None;
    if playlist.master {
        let variant = playlist
            .variants
            .iter()
            .max_by_key(|v| v.bandwidth)
            .ok_or_else(|| "主清单里没有可选清晰度".to_string())?;
        let variant_audio = variant.audio.clone();
        let master_groups = std::mem::take(&mut playlist.audio_groups);
        let variant_url = base
            .join(&variant.uri)
            .map_err(|_| "播放清单地址无效".to_string())?;
        let sub = fetch_text(client, variant_url.as_str()).await?;
        playlist = parse_media_playlist(&sub)?;
        if playlist.master {
            return Err("多级主清单暂不支持下载".to_string());
        }
        video_base = variant_url;
        audio_url = resolve_audio_url(base, &variant_audio, &master_groups);
    }
    let ext = if playlist.init.is_some() { "mp4" } else { "ts" };
    let (path, part) = output_paths(dir, name, ext);
    // 音频清单：取不到、本身又是主清单、或没有分片时不合轨；
    // 只有视频与音频都是 fMP4（都有 MAP 初始化段）才合轨，TS 音频
    // 暂不支持合轨，仍只存视频，不拼坏文件。
    let audio_playlist: Option<(Url, MediaPlaylist)> = match audio_url {
        Some(url) => {
            let atext = fetch_text(client, url.as_str()).await?;
            let ap = parse_media_playlist(&atext)?;
            if ap.master {
                return Err("音频清单暂不支持多级主清单".to_string());
            }
            Some((url, ap))
        }
        None => None,
    };
    let mux = match &audio_playlist {
        Some((_, ap)) => {
            playlist.init.is_some()
                && ap.init.is_some()
                && !playlist.segments.is_empty()
                && !ap.segments.is_empty()
        }
        None => false,
    };
    let result = if mux {
        // 合轨（视频+音频交错）不续传：交错写盘无法按分片续接，
        // 有旧 .part 也删掉重下（协议 09 §5：连续性不允许时重启）。
        let (aurl, ap) = match audio_playlist {
            Some((u, p)) => (u, p),
            None => return Err("音频清单丢失".to_string()),
        };
        // mux 时忽略续传状态：先清掉旧 .part 与状态，避免把旧的
        // 交错文件当成可续传的单路分片文件。
        discard_part(&part).await;
        discard_resume_state(&part).await;
        download_hls_muxed(
            app,
            client,
            &video_base,
            &playlist,
            &aurl,
            &ap,
            &part,
            download_id,
        )
        .await
    } else {
        // 单路 HLS 续传：分片地址表与状态里一致才跳过已下分片；
        // 清单变了（分片地址不同）就删掉 .part 从头下。
        let skip = match &resume {
            Some(s) => {
                let uris: Vec<String> = playlist.segments.iter().map(|(u, _)| u.clone()).collect();
                if s.segment_uris == uris && s.segments_done > 0 && s.segments_done < uris.len() {
                    // 确认 .part 确实在（状态在但文件被删过时不续传）。
                    if tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0) > 0 {
                        s.segments_done
                    } else {
                        0
                    }
                } else {
                    0
                }
            }
            None => 0,
        };
        if skip == 0 {
            discard_part(&part).await;
            discard_resume_state(&part).await;
        }
        download_hls_segments(app, client, &video_base, &playlist, &part, download_id, skip).await
    };
    match result {
        Ok((bytes, duration)) => {
            discard_resume_state(&part).await;
            finish_part(&part, &path).await?;
            Ok(DownloadResult {
                path: path_string(&path),
                bytes,
                duration_sec: Some(duration),
                live: playlist.live,
            })
        }
        Err(e) => {
            // 中断后保留 .part 与续传状态（分片进度在
            // download_hls_segments 里随分片写）；.part 为空时删掉。
            let size = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
            if size == 0 {
                discard_part(&part).await;
                discard_resume_state(&part).await;
            }
            Err(e)
        }
    }
}

/// 音频组解析：优先用选中清晰度点的 AUDIO 组，其次 DEFAULT=YES 的组，
/// 再其次第一个音频组；地址按主清单解析。
fn resolve_audio_url(
    base: &Url,
    variant_audio: &Option<String>,
    groups: &[AudioGroup],
) -> Option<Url> {
    let group = variant_audio
        .as_deref()
        .and_then(|g| groups.iter().find(|a| a.group_id == g))
        .or_else(|| groups.iter().find(|a| a.default))
        .or_else(|| groups.first())?;
    base.join(&group.uri).ok()
}

/// fMP4 合轨下载：两路初始化段合并（fmp4::merge_inits），两路分片
/// 各自顺序取下、记下每片的时间（moof 里 tfdt），最后按时间交错写盘。
/// 分片先落在与 .part 同目录的临时文件里（内存只留一片），成败都删。
async fn download_hls_muxed(
    app: &AppHandle,
    client: &wreq::Client,
    video_base: &Url,
    video: &MediaPlaylist,
    audio_url: &Url,
    audio: &MediaPlaylist,
    part: &PathBuf,
    download_id: &str,
) -> Result<(u64, f64), String> {
    let vtmp = PathBuf::from(format!("{}.vtmp", part.display()));
    let atmp = PathBuf::from(format!("{}.atmp", part.display()));
    let r = download_hls_muxed_inner(
        app, client, video_base, video, audio_url, audio, part, download_id, &vtmp, &atmp,
    )
    .await;
    let _ = tokio::fs::remove_file(&vtmp).await;
    let _ = tokio::fs::remove_file(&atmp).await;
    r
}

async fn download_hls_muxed_inner(
    app: &AppHandle,
    client: &wreq::Client,
    video_base: &Url,
    video: &MediaPlaylist,
    audio_url: &Url,
    audio: &MediaPlaylist,
    part: &PathBuf,
    download_id: &str,
    vtmp: &PathBuf,
    atmp: &PathBuf,
) -> Result<(u64, f64), String> {
    let video_init_uri = video
        .init
        .as_deref()
        .ok_or("视频清单缺少初始化段")?;
    let audio_init_uri = audio
        .init
        .as_deref()
        .ok_or("音频清单缺少初始化段")?;
    let video_init = fetch_bytes(
        client,
        video_base
            .join(video_init_uri)
            .map_err(|_| "播放清单地址无效".to_string())?
            .as_str(),
    )
    .await?;
    let audio_init = fetch_bytes(
        client,
        audio_url
            .join(audio_init_uri)
            .map_err(|_| "播放清单地址无效".to_string())?
            .as_str(),
    )
    .await?;
    let (merged_init, audio_id_map) = fmp4::merge_inits(&video_init, &audio_init)?;
    let timescales = fmp4::track_timescales(&merged_init)?;
    let total_segments = video.segments.len() + audio.segments.len();
    let mut downloaded: u64 = (video_init.len() + audio_init.len()) as u64;

    // 视频分片：顺序取，记（临时文件里的偏移，长度，解码时间）。
    let mut vfile = File::create(vtmp)
        .await
        .map_err(|e| format!("无法创建下载文件：{e}"))?;
    let mut vtimes: Vec<(u64, u64, f64)> = Vec::with_capacity(video.segments.len());
    let mut voff: u64 = 0;
    for (i, (uri, _)) in video.segments.iter().enumerate() {
        check_pause_cancel().await?;
        let seg_url = video_base
            .join(uri)
            .map_err(|_| "播放清单地址无效".to_string())?;
        let bytes = fetch_bytes(client, seg_url.as_str()).await?;
        let t = fmp4::fragment_time(&bytes, &timescales)?;
        vfile
            .write_all(&bytes)
            .await
            .map_err(|e| format!("写入失败：{e}"))?;
        vtimes.push((voff, bytes.len() as u64, t));
        voff += bytes.len() as u64;
        downloaded += bytes.len() as u64;
        emit_progress(app, download_id, downloaded, None, Some(i + 1), Some(total_segments));
    }
    vfile.flush().await.map_err(|e| format!("写入失败：{e}"))?;

    // 音频分片：同理，进度接着数。
    let mut afile = File::create(atmp)
        .await
        .map_err(|e| format!("无法创建下载文件：{e}"))?;
    let mut atimes: Vec<(u64, u64, f64)> = Vec::with_capacity(audio.segments.len());
    let mut aoff: u64 = 0;
    for (j, (uri, _)) in audio.segments.iter().enumerate() {
        check_pause_cancel().await?;
        let seg_url = audio_url
            .join(uri)
            .map_err(|_| "播放清单地址无效".to_string())?;
        let mut bytes = fetch_bytes(client, seg_url.as_str()).await?;
        // 音频 init 的 track_ID 常与视频撞号（都从 1 开始），分片里的
        // tfhd / sidx 须按同一张表换成合轨后的新 ID，否则按旧 ID 查
        // timescale 会算错时间、交错顺序全乱。
        for (old, new) in &audio_id_map {
            fmp4::remap_fragment_track_ids(&mut bytes, *old, *new)?;
        }
        let t = fmp4::fragment_time(&bytes, &timescales)?;
        afile
            .write_all(&bytes)
            .await
            .map_err(|e| format!("写入失败：{e}"))?;
        atimes.push((aoff, bytes.len() as u64, t));
        aoff += bytes.len() as u64;
        downloaded += bytes.len() as u64;
        emit_progress(
            app,
            download_id,
            downloaded,
            None,
            Some(video.segments.len() + j + 1),
            Some(total_segments),
        );
    }
    afile.flush().await.map_err(|e| format!("写入失败：{e}"))?;

    // 写盘：先写合并后的初始化段，再按时间交错拷分片（同时间视频在前）。
    let mut out = File::create(part)
        .await
        .map_err(|e| format!("无法创建下载文件：{e}"))?;
    out.write_all(&merged_init)
        .await
        .map_err(|e| format!("写入失败：{e}"))?;
    let mut written: u64 = merged_init.len() as u64;
    let vtimes_s: Vec<f64> = vtimes.iter().map(|(_, _, t)| *t).collect();
    let atimes_s: Vec<f64> = atimes.iter().map(|(_, _, t)| *t).collect();
    for (is_video, idx) in fmp4::interleave_order(&vtimes_s, &atimes_s) {
        let (tmp, off, len) = if is_video {
            (vtmp, vtimes[idx].0, vtimes[idx].1)
        } else {
            (atmp, atimes[idx].0, atimes[idx].1)
        };
        copy_range(tmp, off, len, &mut out).await?;
        written += len;
    }
    out.flush().await.map_err(|e| format!("写入失败：{e}"))?;
    let duration: f64 = video.segments.iter().map(|(_, d)| d).sum();
    Ok((written, duration))
}

/// 从临时文件里把 [offset, offset+len) 拷进输出文件。
async fn copy_range(src: &PathBuf, offset: u64, len: u64, out: &mut File) -> Result<(), String> {
    let mut f = File::open(src)
        .await
        .map_err(|e| format!("读取临时文件失败：{e}"))?;
    f.seek(std::io::SeekFrom::Start(offset))
        .await
        .map_err(|e| format!("读取临时文件失败：{e}"))?;
    let mut limited = f.take(len);
    tokio::io::copy(&mut limited, out)
        .await
        .map_err(|e| format!("写入失败：{e}"))?;
    Ok(())
}

/// 取一个小文件（初始化段/分片）进内存；设 64 MiB 上限防异常。
async fn fetch_bytes(client: &wreq::Client, url: &str) -> Result<Vec<u8>, String> {
    const MAX_FRAGMENT_BYTES: usize = 64 * 1024 * 1024;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| download_error(&e))?;
    check_status(resp.status())?;
    let mut out = Vec::new();
    // wreq 没有 Response::chunk()：转成流逐块读。
    let mut stream = Box::pin(resp.bytes_stream());
    while let Some(chunk) = stream.next().await.transpose().map_err(|e| download_error(&e))? {
        if out.len() + chunk.len() > MAX_FRAGMENT_BYTES {
            return Err("分片过大，暂不支持下载".to_string());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// HLS：fMP4 先写 MAP 初始化段，再按顺序取分片、逐个写盘。
/// 一次只取一个分片，让位于前台播放（协议 09 §6）。
/// skip>0 是续传：.part 已有前 skip 个分片，打开追加模式、跳过
/// 它们接着写；初始化段只在 skip==0 时写（续传时已在 .part 里）。
/// 每完成一片就更新续传状态（分片进度），中断后重下可接着续。
async fn download_hls_segments(
    app: &AppHandle,
    client: &wreq::Client,
    base: &Url,
    playlist: &MediaPlaylist,
    part: &PathBuf,
    download_id: &str,
    skip: usize,
) -> Result<(u64, f64), String> {
    let uris: Vec<String> = playlist.segments.iter().map(|(u, _)| u.clone()).collect();
    let total_segments = playlist.segments.len();
    let mut file = if skip > 0 {
        tokio::fs::OpenOptions::new()
            .append(true)
            .open(part)
            .await
            .map_err(|e| format!("无法打开下载文件：{e}"))?
    } else {
        File::create(part)
            .await
            .map_err(|e| format!("无法创建下载文件：{e}"))?
    };
    let mut downloaded: u64 = if skip > 0 {
        tokio::fs::metadata(part).await.map(|m| m.len()).unwrap_or(0)
    } else {
        0
    };
    if skip == 0 {
        if let Some(init_uri) = &playlist.init {
            let init_url = base
                .join(init_uri)
                .map_err(|_| "播放清单地址无效".to_string())?;
            downloaded += fetch_into_file(client, init_url.as_str(), &mut file).await?;
        }
    }
    for (i, (uri, _)) in playlist.segments.iter().enumerate() {
        if i < skip {
            continue;
        }
        check_pause_cancel().await?;
        let seg_url = base.join(uri).map_err(|_| "播放清单地址无效".to_string())?;
        downloaded += fetch_into_file(client, seg_url.as_str(), &mut file).await?;
        emit_progress(
            app,
            download_id,
            downloaded,
            None,
            Some(i + 1),
            Some(total_segments),
        );
        write_resume_state(
            part,
            &ResumeState {
                kind: "hls".to_string(),
                total: None,
                segments_done: i + 1,
                segments_total: total_segments,
                segment_uris: uris.clone(),
            },
        )
        .await;
    }
    file.flush().await.map_err(|e| format!("写入失败：{e}"))?;
    let duration: f64 = playlist.segments.iter().map(|(_, d)| d).sum();
    Ok((downloaded, duration))
}

/// 取一个分片/初始化段并流式写盘。
async fn fetch_into_file(
    client: &wreq::Client,
    url: &str,
    file: &mut File,
) -> Result<u64, String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| download_error(&e))?;
    check_status(resp.status())?;
    let mut written: u64 = 0;
    // wreq 没有 Response::chunk()：转成流逐块读。
    let mut stream = Box::pin(resp.bytes_stream());
    while let Some(chunk) = stream.next().await.transpose().map_err(|e| download_error(&e))? {
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("写入失败：{e}"))?;
        written += chunk.len() as u64;
    }
    Ok(written)
}

/// 成功时把 .part 改名成正式文件；失败时删掉 .part。
async fn finish_part(part: &PathBuf, path: &PathBuf) -> Result<(), String> {
    tokio::fs::rename(part, path)
        .await
        .map_err(|e| format!("无法保存下载文件：{e}"))
}

async fn discard_part(part: &PathBuf) {
    let _ = tokio::fs::remove_file(part).await;
}

fn emit_progress(
    app: &AppHandle,
    download_id: &str,
    downloaded: u64,
    total: Option<u64>,
    segments_done: Option<usize>,
    segments_total: Option<usize>,
) {
    let _ = app.emit(
        "download-progress",
        DownloadProgress {
            id: download_id.to_string(),
            downloaded,
            total,
            segments_done,
            segments_total,
        },
    );
}

/// 会话过期（410/401）是下载最常见的失败：地址只在当前播放会话有效。
fn check_status(status: StatusCode) -> Result<(), String> {
    if status == StatusCode::GONE || status == StatusCode::UNAUTHORIZED {
        return Err("播放地址已失效，请重新播放后再下载".to_string());
    }
    if !status.is_success() {
        return Err(format!("下载失败（HTTP {status}）"));
    }
    Ok(())
}

fn download_error(e: &wreq::Error) -> String {
    if e.is_connect() {
        return "无法连接播放服务，请重试".to_string();
    }
    if e.is_timeout() {
        return "下载超时，请重试".to_string();
    }
    format!("下载失败：{e}")
}

/// 标题做文件名：去掉路径分隔与非法字符，超长截断，空了用“视频”。
fn sanitize_filename(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    s = s.trim().trim_matches('.').to_string();
    if s.chars().count() > 80 {
        s = s.chars().take(80).collect();
        s = s.trim().to_string();
    }
    if s.is_empty() {
        s = "视频".to_string();
    }
    s
}

/// 同名文件已存在时加（1）（2）…，不静默覆盖已下载的文件。
fn output_paths(dir: &PathBuf, name: &str, ext: &str) -> (PathBuf, PathBuf) {
    let stem = sanitize_filename(name);
    let mut n = 0;
    loop {
        let filename = if n == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}（{n}）.{ext}")
        };
        let path = dir.join(&filename);
        if !path.exists() {
            let part = dir.join(format!("{filename}.part"));
            return (path, part);
        }
        n += 1;
        if n > 100 {
            // 极端情况：用时间戳兜底，避免无限循环。
            let filename = format!(
                "{stem}-{}.{ext}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
            );
            let path = dir.join(&filename);
            let part = dir.join(format!("{filename}.part"));
            return (path, part);
        }
    }
}

fn extension_for_content_type(content_type: &str) -> &'static str {
    if content_type.contains("mp4") {
        "mp4"
    } else if content_type.contains("matroska") {
        "mkv"
    } else if content_type.contains("webm") {
        "webm"
    } else if content_type.contains("quicktime") {
        "mov"
    } else if content_type.contains("x-msvideo") {
        "avi"
    } else if content_type.contains("x-flv") {
        "flv"
    } else if content_type.contains("mp2t") || content_type.contains("video/mpeg") {
        "ts"
    } else {
        "mp4"
    }
}

fn path_string(path: &PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

/// 已下载的文件（供设置里的下载管理列出、分享、删除）。
/// folder 是文件所在的资源文件夹名（多集资源按文件夹归类时才有，
/// 如作品标题）；单文件资源散放在 Downloads 下，folder 为 null。
#[derive(Serialize, Clone)]
pub struct DownloadedFile {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    /// 修改时间的 Unix 秒；取不到时为 null。
    pub modified: Option<u64>,
    pub folder: Option<String>,
}

/// 列出文稿/Downloads 里的已完成下载（跳过 .part 未完成文件），按修改时间倒序。
/// 目录不存在时返回空列表（还没下过东西，不是错误）。
/// 只往下走一层：顶层文件是单文件资源，子目录是一个资源的分集文件夹，
/// 里面的文件带上 folder；更深的嵌套不会出现（下载只建一层文件夹）。
#[tauri::command]
pub async fn list_downloads(app: AppHandle) -> Result<Vec<DownloadedFile>, String> {
    let dir = app
        .path()
        .document_dir()
        .map_err(|e| e.to_string())?
        .join("Downloads");
    let mut entries = match tokio::fs::read_dir(&dir).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("无法读取下载目录：{e}")),
    };
    let mut files = Vec::new();
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|e| format!("无法读取下载目录：{e}"))?
    {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("part") {
            continue;
        }
        let meta = match entry.metadata().await {
            Ok(m) => m,
            _ => continue,
        };
        if meta.is_dir() {
            // 资源文件夹：列出里面的一层文件。
            let folder_name = entry.file_name().to_string_lossy().into_owned();
            let mut sub = match tokio::fs::read_dir(&path).await {
                Ok(sub) => sub,
                Err(_) => continue,
            };
            while let Some(sub_entry) = sub
                .next_entry()
                .await
                .map_err(|e| format!("无法读取下载目录：{e}"))?
            {
                let sub_path = sub_entry.path();
                if sub_path.extension().and_then(|e| e.to_str()) == Some("part") {
                    continue;
                }
                let sub_meta = match sub_entry.metadata().await {
                    Ok(m) if m.is_file() => m,
                    _ => continue,
                };
                files.push(DownloadedFile {
                    name: sub_entry.file_name().to_string_lossy().into_owned(),
                    path: path_string(&sub_path),
                    bytes: sub_meta.len(),
                    modified: file_modified(&sub_meta),
                    folder: Some(folder_name.clone()),
                });
            }
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        files.push(DownloadedFile {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: path_string(&path),
            bytes: meta.len(),
            modified: file_modified(&meta),
            folder: None,
        });
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.modified.unwrap_or(0)));
    Ok(files)
}

fn file_modified(meta: &std::fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

/// 删除一个已下载文件。只允许删 Downloads 目录里的文件（路径须落在该目录下），
/// 防止误删应用外文件。
#[tauri::command]
pub async fn delete_download(app: AppHandle, path: String) -> Result<(), String> {
    let dir = app
        .path()
        .document_dir()
        .map_err(|e| e.to_string())?
        .join("Downloads");
    let dir = tokio::fs::canonicalize(&dir)
        .await
        .map_err(|_| "下载目录不存在".to_string())?;
    let target = tokio::fs::canonicalize(PathBuf::from(&path))
        .await
        .map_err(|_| "文件不存在".to_string())?;
    if !target.starts_with(&dir) {
        return Err("只能删除下载目录里的文件".to_string());
    }
    if !target.is_file() {
        return Err("只能删除文件".to_string());
    }
    tokio::fs::remove_file(&target)
        .await
        .map_err(|e| format!("删除失败：{e}"))
}

/// 把一个已下载文件挂到回环服务上，返回 SenPlayer 可直接取流的地址
/// （http://127.0.0.1:端口/local/<随机 id>）。只接受 Downloads 目录里
/// 的文件（与 delete_download 同一套校验），地址是随机 id，不带真实
/// 路径；文件本身不走插件会话、不过期。直跳 SenPlayer 用这个地址，
/// 不用再弹“用…打开”菜单。
#[tauri::command]
pub async fn serve_download(
    app: AppHandle,
    host: tauri::State<'_, crate::plugins::PluginHost>,
    path: String,
) -> Result<String, String> {
    let dir = app
        .path()
        .document_dir()
        .map_err(|e| e.to_string())?
        .join("Downloads");
    let dir = tokio::fs::canonicalize(&dir)
        .await
        .map_err(|_| "下载目录不存在".to_string())?;
    let target = tokio::fs::canonicalize(PathBuf::from(&path))
        .await
        .map_err(|_| "文件不存在".to_string())?;
    if !target.starts_with(&dir) {
        return Err("只能分享下载目录里的文件".to_string());
    }
    if !target.is_file() {
        return Err("只能分享文件".to_string());
    }
    let manager = host.manager(&app).await.map_err(|e| e.to_string())?;
    hghub_hpp::media::MediaSessions::serve_local(&manager, target)
        .await
        .map_err(|e| e.to_string())
}
