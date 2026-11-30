//! 直链（WebHome 网盘，宿主侧实现，不走猫源）。
//!
//! 依据研究文档 `docs/research/webhome-pan-drives-research.md` §五
//! （牛二 bundle 的直链类 `MG` / 识别 `CTt` / 后缀表 `RTt`，全部静态
//! 抠代码，未用真实请求验证——但直链是纯本地规则，无请求可验证）。
//!
//! 无登录、无接口、无转存、无删除、无过期；“URL 里含视频后缀就直接播”。
//! 识别是**子串包含**不是后缀匹配（query 里的 `.mp4` 也算），不区分
//! 大小写。`.avi`、`.flv`、`.rmvb`、`.iso`、`.mpg`、`.mpeg` 不算直链，
//! 即使它们在各盘的视频白名单里。`.m3u8` 也算直链（当作单个文件，
//! 不做分片解析）。请求头是空的（`headers:{}`，无 Referer、无 UA），
//! 部分防盗链站会回 403——bundle 就这么原样返回空头。
//!
//! 优先级：直链只在 9 个盘都不匹配时才命中，排在最后。

use crate::error::Result;

/// 直链识别的后缀（`CTt`）：子串包含即算。
const DIRECT_EXTS: [&str; 6] = [".mp4", ".mkv", ".m3u8", ".mov", ".ts", ".webm"];

/// 格式推断的后缀表（`RTt`，按顺序取第一个命中的）。
const FORMAT_EXTS: [&str; 6] = [".mp4", ".mkv", ".m3u8", ".mov", ".ts", ".webm"];

pub struct ResolvedPlay {
    pub play_url: String,
    pub download_url: String,
    pub headers: serde_json::Value,
}

/// 识别（`LG()` + `CTt`）：URL（转小写后）以 `http://` 或 `https://`
/// 开头，**且**包含任一 `DIRECT_EXTS` 子串即算直链。
pub fn is_direct_url(url: &str) -> bool {
    let lower = url.to_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && DIRECT_EXTS.iter().any(|ext| lower.contains(ext))
}

/// 文件名（`NTt()`）：去掉 `?` 及之后的部分，取最后一个 `/` 之后的子串，
/// 没有则 ""。
pub fn file_name(url: &str) -> String {
    let before_query = url.split('?').next().unwrap_or(url);
    before_query
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string()
}

/// 格式推断（`OTt()`）：小写 URL 含 `.iso` → `"video/x-iso"`；
/// 否则按 `RTt` 顺序取第一个命中的、去掉点（如 `"mp4"`、`"m3u8"`）；
/// 都没有 → `""`。
pub fn format(url: &str) -> String {
    let lower = url.to_lowercase();
    if lower.contains(".iso") {
        return "video/x-iso".to_string();
    }
    for ext in FORMAT_EXTS {
        if lower.contains(ext) {
            return ext.trim_start_matches('.').to_string();
        }
    }
    String::new()
}

/// 解析直链（`resolveShare` + `resolvePlay`）：是直链就返回
/// `{url, headers:{}, format, proxy:false}`；不是返回 None。
/// `playToken/fileId/id` 三者取第一个非空（这里直接用 url），
/// 全空抛“Empty direct url”（这里 url 非空，不会触发）。
pub fn resolve_share(url: &str) -> Result<Option<ResolvedPlay>> {
    if !is_direct_url(url) {
        return Ok(None);
    }
    Ok(Some(ResolvedPlay {
        play_url: url.to_string(),
        download_url: url.to_string(),
        headers: serde_json::json!({}),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_direct_url_cases() {
        assert!(is_direct_url("https://example.com/video.mp4"));
        assert!(is_direct_url("https://example.com/video.MP4"));
        assert!(is_direct_url("https://example.com/video.mp4?token=abc"));
        assert!(is_direct_url("https://example.com/hls/playlist.m3u8"));
        assert!(is_direct_url("http://example.com/a/b.mov"));
        // query 里的后缀也算。
        assert!(is_direct_url("https://example.com/dl?f=x.mp4"));
        // 不在表里的后缀不算直链。
        assert!(!is_direct_url("https://example.com/video.avi"));
        assert!(!is_direct_url("https://example.com/video.flv"));
        assert!(!is_direct_url("https://example.com/video.iso"));
        assert!(!is_direct_url("https://example.com/download?id=123"));
        assert!(!is_direct_url("ftp://example.com/video.mp4"));
    }

    #[test]
    fn file_name_cases() {
        assert_eq!(file_name("https://example.com/a/b.mp4?token=1"), "b.mp4");
        assert_eq!(file_name("https://example.com/video.mkv"), "video.mkv");
        assert_eq!(file_name("https://example.com/"), "");
    }

    #[test]
    fn format_cases() {
        assert_eq!(format("https://example.com/a.mp4"), "mp4");
        assert_eq!(format("https://example.com/a.m3u8"), "m3u8");
        assert_eq!(format("https://example.com/a.iso"), "video/x-iso");
        assert_eq!(format("https://example.com/a.avi"), "");
    }
}
