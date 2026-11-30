//! WebHome 页面桥（04 §14）：页面在独立 WebView 里运行，方法经宿主分发到
//! 绑定插件的已有能力（网络 / 存储 / 搜索 / 详情 / 直链会话），不经过插件
//! 运行时本身。页面只能操作绑定它的那个插件；跨站请求直接拒绝。

use crate::{
    media::PreparedMedia,
    store::Store,
    wire::Transfer,
    PluginError, PluginManager, Result,
};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// 需要宿主窗口配合的动作：数据方法直接返回值，只有这几项要主窗口出面。
pub enum Outcome {
    /// 直接返回给页面的 JSON。
    Value(Value),
    /// 在主窗口播放器里播直链地址（已建好会话）。
    Play { media: PreparedMedia, title: Option<String> },
    /// 在主窗口打开作品详情页。
    OpenVod(Value),
    /// 在 App 内专用浏览器窗口打开一个外链（网盘分享链 / go.php 中转链）：
    /// 宿主没有网盘播放能力，交给应用内浏览器窗口加载；toast 是给主窗口
    /// 的提示文案。
    OpenInAppBrowser {
        url: String,
        toast: String,
    },
    /// 在主窗口显示一句话提示。
    Toast(String),
    /// 播放器控制（play/pause/seek/stop），主窗口收到后转给当前播放器。
    PlayerControl(String, Option<f64>),
    /// 打开直播 / 收藏 / 设置入口，主窗口按现有导航处理。
    OpenLive,
    OpenKeep,
    OpenSetting,
    /// 切换 WebHome 窗口的关闭按钮显隐。
    SetToolbar(bool),
    /// 切换到另一 WebHome 源：宿主复用窗口（导航 + 更新 session），见 08 §10。
    OpenWebhome(String),
}

fn text<'a>(p: &'a Value, key: &str) -> Result<&'a str> {
    p[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| PluginError::invalid(format!("缺少 {key}")))
}

fn request_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// 方法名归一化：对象式与函数式别名都接受（04 §14）。
fn canonical(method: &str) -> &str {
    match method {
        "req" => "net.request",
        "res" => "net.resourceUrl",
        "play" => "player.playUrl",
        "vod" => "player.playVod",
        "vodInline" => "player.playVodInline",
        "search" => "app.search",
        "openVod" => "app.openVod",
        "openLive" => "app.openLive",
        "openKeep" => "app.openKeep",
        "openSetting" => "app.openSetting",
        "history" | "history_list" => "app.history",
        "config" | "config_info" => "config.info",
        "site" => "site.info",
        "device" => "device.info",
        "preloadArtwork" => "player.preloadArtwork",
        "ctrl" => "player.control",
        "stat" => "player.status",
        other => other,
    }
}

pub async fn dispatch(
    manager: &Arc<PluginManager>,
    plugin_id: &str,
    method: &str,
    payload: Value,
    player_state: Value,
) -> Result<Outcome> {
    let meta = manager.meta(plugin_id).await?;
    let method = canonical(method);
    let p = &payload;
    Ok(match method {
        "net.request" => {
            let network = manager.network(plugin_id).await?;
            let mut transfer_json = json!({
                "url": text(p, "url")?,
                "method": p["method"].as_str().unwrap_or("GET"),
                "headers": p["headers"].clone(),
                "responseType": p["responseType"].as_str().unwrap_or("text"),
                "timeoutMs": p["timeoutMs"].clone(),
                "redirect": p["redirect"].clone(),
                "maxBytes": p["maxBytes"].clone(),
                "cache": p["cache"].clone(),
                "retry": p["retry"].clone(),
                "credentials": p["credentials"].clone(),
            });
            // 页面 GET 不带 body：缺失的键不能写成 null，否则 fetch_once 会把
            // “body 键存在”当成带了请求体，GET 直接报 INVALID_ARGUMENT。
            if !p["body"].is_null() {
                transfer_json["body"] = p["body"].clone();
            }
            let transfer = Transfer::from_json(transfer_json);
            transfer.validate(8 * 1024 * 1024)?;
            Outcome::Value(network.fetch(transfer, CancellationToken::new()).await?.json())
        }
        "net.resourceUrl" => {
            // v1 不经代理取图：直接返回原地址，页面按自身 origin 加载。
            Outcome::Value(json!({ "url": text(p, "url")? }))
        }
        "player.playUrl" => {
            let url = text(p, "url")?;
            let headers = p["options"]["headers"].clone();
            let media = manager.prepare_direct(plugin_id, url, headers).await?;
            Outcome::Play {
                media,
                title: p["title"].as_str().map(String::from),
            }
        }
        "pan.play" => {
            // 猫源 token 解析（cat-source.md §8）：分享链先走已启用猫源的
            // push 站（/spider/push/4/detail → /play）解析成直链，进原生
            // 播放器；解析不到（无猫源、token 失效、非网盘链）就回退应用内
            // 浏览器，保持旧行为。带提取码的链：协议的 `password` 字段随
            // 链一起传给 push 站（见 resolve_pan_play），解析不到才回退。
            let url = text(p, "url")?;
            crate::model::url(url, true, true)?;
            match resolve_pan_play(manager, plugin_id, url, p).await {
                Some((media, title)) => Outcome::Play { media, title },
                None => Outcome::OpenInAppBrowser {
                    url: url.to_string(),
                    toast: "已在应用内打开网盘链接".to_string(),
                },
            }
        }
        "pan.check" => {
            // v1 不做真实检测：宿主没有网盘直链校验能力。返回全部 ok 占位，
            // 让页面的健康检测拿到有效目标、播放键可点；一直报 UNSUPPORTED
            // 的话详情页的播放键永远拿不到有效目标。
            let items = p["items"].as_array().cloned().unwrap_or_default();
            let results: Vec<Value> = items.iter().map(|_| json!({ "state": "ok" })).collect();
            Outcome::Value(json!({ "results": results }))
        }
        "app.openExternal" => {
            // fm.open：go.php 这类外链同样在 App 内浏览器窗口打开，不导航走页面。
            let url = text(p, "url")?;
            crate::model::url(url, true, true)?;
            Outcome::OpenInAppBrowser {
                url: url.to_string(),
                toast: "已在应用内打开链接".to_string(),
            }
        }
        "player.playVod" | "player.playVodInline" | "app.openVod" => {
            let vod_id = p["vodId"]
                .as_str()
                .or_else(|| p["id"].as_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| PluginError::invalid("缺少 vodId"))?;
            if let Some(site) = p["siteKey"].as_str() {
                if site != plugin_id {
                    return Err(PluginError::new(
                        "UNSUPPORTED",
                        "跨站 playVod 暂不支持",
                    ));
                }
            }
            let detail = manager
                .call(
                    plugin_id,
                    "media.getDetail",
                    json!({ "id": vod_id }),
                    request_id(),
                )
                .await?;
            Outcome::OpenVod(detail)
        }
        "player.preloadArtwork" => Outcome::Value(json!({ "code": 0 })),
        "player.control" => {
            let action = text(p, "action")?;
            if !matches!(action, "play" | "pause" | "toggle" | "seek" | "stop") {
                return Err(PluginError::invalid("未知播放控制动作"));
            }
            Outcome::PlayerControl(action.into(), p["seconds"].as_f64())
        }
        "player.status" => Outcome::Value(player_state),
        "app.search" => {
            let result = manager
                .call(
                    plugin_id,
                    "search.search",
                    json!({
                        "query": text(p, "query")?,
                        "cursor": p["cursor"].clone(),
                    }),
                    request_id(),
                )
                .await?;
            Outcome::Value(result)
        }
        "app.history" => {
            let list = manager.library.operation("list", &json!({}))?;
            let mut items: Vec<Value> = list
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|e| {
                    e["pluginId"].as_str() == Some(plugin_id)
                        && !e["lastProgress"].is_null()
                })
                .collect();
            items.sort_by_key(|e| {
                std::cmp::Reverse(e["lastProgress"]["at"].as_u64().unwrap_or(0))
            });
            items.truncate(50);
            Outcome::Value(json!({ "items": items }))
        }
        "cache.set" | "cache.get" | "cache.del" | "cache.clear" => {
            cache(manager, plugin_id, method, p).await.map(Outcome::Value)?
        }
        "config.info" => {
            // url 是页面的实际打开地址：本地页面是宿主现算的回环地址。
            let url = super::media::MediaSessions::webhome_page_url(manager, plugin_id)
                .await
                .ok();
            Outcome::Value(json!({
                "id": meta.id,
                "url": url,
                "desc": meta.description,
                "version": meta.version,
            }))
        }
        "site.info" => Outcome::Value(json!({
            "key": meta.id,
            "name": meta.name,
            "type": "webhome",
        })),
        "device.info" => Outcome::Value(json!({
            "platform": std::env::consts::OS,
            "app": "HGhub",
            "webhome": 1,
        })),
        "ext.info" => Outcome::Value(json!({
            "app": "HGhub",
            "webhome": 1,
            "protocol": "1.0.0-dev",
        })),
        "ext.log" => {
            let mut message = p["message"].as_str().unwrap_or("").to_string();
            if !p["data"].is_null() {
                message.push_str(&format!(" {}", p["data"]));
            }
            manager.webhome_log(plugin_id, &message).await?;
            Outcome::Value(json!({ "code": 0 }))
        }
        "ext.toast" => Outcome::Toast(text(p, "message")?.into()),
        "ui.setToolbar" => Outcome::SetToolbar(p["visible"].as_bool().unwrap_or(true)),
        "app.webhomeSources" => {
            let mut sources = vec![];
            for info in manager.list().await {
                if info.meta.webhome.is_some() {
                    sources.push(json!({
                        "id": info.meta.id,
                        "name": info.meta.name,
                        "current": info.meta.id == plugin_id,
                        "ready": info.enabled && info.status == "ready",
                    }));
                }
            }
            Outcome::Value(json!(sources))
        }
        "app.openWebhome" => Outcome::OpenWebhome(text(p, "pluginId")?.to_string()),
        "app.openLive" => Outcome::OpenLive,
        "app.openKeep" => Outcome::OpenKeep,
        "app.openSetting" => Outcome::OpenSetting,
        _ => {
            return Err(PluginError::new(
                "UNSUPPORTED",
                format!("WebHome 方法暂不支持：{method}"),
            ));
        }
    })
}

/// 猫源 push 站的站点 key：源服务 /config 里 `UDe(meta)` = `nodejs_` +
/// meta.key（push）；分享链的解析入口站（cat-source.md §8）。
const PAN_PUSH_SITE: &str = "nodejs_push";

/// 猫源 push 站的解析结果里取第一条线路的第一集：返回（线路 id，集 id），
/// 都是带 `nodejs_push::` 前缀的 HPP id，直接当 media.resolvePlayback 的入参。
fn first_pan_episode(detail: &Value) -> Option<(String, String)> {
    let playlist = detail.get("playlists")?.as_array()?.first()?;
    let episode = playlist.get("episodes")?.as_array()?.first()?;
    let episode_id = episode.get("id")?.as_str().filter(|s| !s.is_empty())?;
    let playlist_id = playlist
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            playlist
                .get("label")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })?;
    Some((playlist_id.to_string(), episode_id.to_string()))
}

/// 分享链 → 猫源 push 站解析 → 直链播放。按猫源 id 顺序逐个尝试，
/// 某个源解析失败就换下一个；全部失败返回 None（调用方回退浏览器）。
/// 只传分享链本身：token 留在猫源服务内，不经宿主；分集 id 与播放地址
/// 不记日志（cat-source.md §2.8）。
async fn resolve_pan_play(
    manager: &Arc<PluginManager>,
    plugin_id: &str,
    url: &str,
    p: &Value,
) -> Option<(PreparedMedia, Option<String>)> {
    // 带提取码的分享链：页面按协议把提取码放在 `password` 里；把它以
    // `?pwd=`（已有查询串时 `&pwd=`）拼进分享链再调 push 站——猫源各
    // 网盘解析器（115 的 rPt、189 的 APt、移动云盘的 JPt、123 的 URL
    // 模式）都从串里读码；无码时 id 与原来完全一致，不动无码链路。
    // token 仍只留在猫源服务内，宿主只传链 + 码，不取、不记 token。
    let share_url = match p
        .get("password")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        Some(code) => {
            let encoded: String = url::form_urlencoded::byte_serialize(code.as_bytes()).collect();
            let sep = if url.contains('?') { '&' } else { '?' };
            format!("{url}{sep}pwd={encoded}")
        }
        None => url.to_string(),
    };
    // 诊断：pan.play 到底调没调、调了以后卡在哪一步，之前全程无日志、
    // 只能靠猜。只记域名与源 id，不记分享链、id 与播放地址。
    let host = url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_else(|| "?".to_string());
    // 1）先走 WebHome 自己的夸克 token 直解析（宿主侧，不走猫源）。
    //    无 token、非夸克链或解析失败时返回 None，继续走下一路。
    if let Some(media) = manager
        .resolve_quark_share(
            plugin_id,
            &share_url,
            p.get("password")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
        .await
    {
        manager.crumb(&format!("[crumb] pan 解析成功 host={host} 方式=webhome-quark"));
        return Some(media);
    }
    // 1b）再走 WebHome 自己的 UC token 直解析（与夸克同构，优先级第 2；
    //     UC 分享不支持提取码）。无 token、非 UC 链或解析失败时返回 None。
    if let Some(media) = manager.resolve_uc_share(plugin_id, &share_url).await {
        manager.crumb(&format!("[crumb] pan 解析成功 host={host} 方式=webhome-uc"));
        return Some(media);
    }
    // 1c）再走 WebHome 自己的百度 token 直解析（JSONP 扫码，优先级第 3；
    //     提取码只从 URL 的 `?pwd=` 取）。无 token、非百度链或解析失败时
    //     返回 None，继续走下一路。
    if let Some(media) = manager
        .resolve_baidu_share(
            plugin_id,
            &share_url,
            p.get("password")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
        .await
    {
        manager.crumb(&format!("[crumb] pan 解析成功 host={host} 方式=webhome-baidu"));
        return Some(media);
    }
    // 1d）再走 WebHome 自己的 115 token 直解析（扫码，优先级第 4；不转存，
    //     downurl 经 RSA-1024 加解密取原画直链）。无 token、非 115 链或
    //     解析失败时返回 None，继续走下一路。
    if let Some(media) = manager
        .resolve_pan115_share(
            plugin_id,
            &share_url,
            p.get("password")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
        .await
    {
        manager.crumb(&format!("[crumb] pan 解析成功 host={host} 方式=webhome-pan115"));
        return Some(media);
    }
    // 1e）再走 WebHome 自己的 123 token 直解析（账号密码换 JWT，优先级第 5；
    //     不转存，直链还要 base64 解一次）。无 token、非 123 链或解析失败时
    //     返回 None，继续走下一路。
    if let Some(media) = manager
        .resolve_pan123_share(
            plugin_id,
            &share_url,
            p.get("password")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
        .await
    {
        manager.crumb(&format!("[crumb] pan 解析成功 host={host} 方式=webhome-pan123"));
        return Some(media);
    }
    // 1f）再走 WebHome 自己的 189 Cookie 直解析（扫码/账号密码/RSA，
    //     优先级第 6；分享列表匿名、播放才登录，无转存、无删除）。
    //     无 Cookie、非 189 链或解析失败时返回 None，继续走下一路。
    if let Some(media) = manager
        .resolve_pan189_share(
            plugin_id,
            &share_url,
            p.get("password")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
        .await
    {
        manager.crumb(&format!("[crumb] pan 解析成功 host={host} 方式=webhome-pan189"));
        return Some(media);
    }
    // 1g）再走 WebHome 自己的 139 session 直解析（手机号短信登录，
    //     优先级第 7；列表与极速匿名、原画要登录，无转存）。
    //     非 139 链、解析失败或 ydyp_ 加密形链时返回 None，继续走下一路。
    if let Some(media) = manager
        .resolve_pan139_share(
            plugin_id,
            &share_url,
            p.get("password")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
        .await
    {
        manager.crumb(&format!("[crumb] pan 解析成功 host={host} 方式=webhome-pan139"));
        return Some(media);
    }
    // 1h）再走 WebHome 自己的光雅 token 直解析（扫码/短信，优先级第 8；
    //     必须转存到 Wexfnw，60 秒后删除转存件）。
    //     无 token、非光雅链或解析失败时返回 None，继续走下一路。
    if let Some(media) = manager
        .resolve_guangya_share(
            plugin_id,
            &share_url,
            p.get("password")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
        .await
    {
        manager.crumb(&format!("[crumb] pan 解析成功 host={host} 方式=webhome-guangya"));
        return Some(media);
    }
    // 1i）再走 WebHome 自己的迅雷 config 直解析（短信，优先级第 9；
    //     必须转存到 Wexfnw，取到地址后删除转存件）。
    //     无 config、非迅雷链或解析失败时返回 None，继续走下一路。
    if let Some(media) = manager
        .resolve_thunder_share(
            plugin_id,
            &share_url,
            p.get("password")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
        .await
    {
        manager.crumb(&format!("[crumb] pan 解析成功 host={host} 方式=webhome-thunder"));
        return Some(media);
    }
    // 1j）再走直链（优先级第 10，排在 9 个盘之后、猫源之前；纯本地规则，
    //     无登录、无请求、无转存）。不是直链时返回 None，继续走下一路。
    if let Some(media) = manager
        .resolve_direct_share(plugin_id, &share_url)
        .await
    {
        manager.crumb(&format!("[crumb] pan 解析成功 host={host} 方式=webhome-direct"));
        return Some(media);
    }
    // 2）猫源 push 站解析。
    let mut cats: Vec<String> = manager
        .list()
        .await
        .into_iter()
        .filter(|info| info.meta.runtime == "cat" && info.enabled)
        .map(|info| info.meta.id)
        .collect();
    cats.sort();
    manager.crumb(&format!(
        "[crumb] pan 解析开始 host={host} 猫源={}个",
        cats.len()
    ));
    for cat_id in cats {
        let detail = match manager
            .call(
                &cat_id,
                "media.getDetail",
                json!({ "id": format!("{PAN_PUSH_SITE}::{share_url}") }),
                request_id(),
            )
            .await
        {
            Ok(d) => d,
            Err(e) => {
                manager.crumb(&format!(
                    "[crumb] pan {cat_id} getDetail 失败：{}",
                    crate::manager::sanitize_crumb_error(&e)
                ));
                continue;
            }
        };
        let Some((playlist_id, episode_id)) = first_pan_episode(&detail) else {
            manager.crumb(&format!("[crumb] pan {cat_id} 详情无分集"));
            continue;
        };
        let Ok(playback) = manager
            .call(
                &cat_id,
                "media.resolvePlayback",
                json!({ "episodeId": episode_id, "playlistId": playlist_id }),
                request_id(),
            )
            .await
        else {
            manager.crumb(&format!("[crumb] pan {cat_id} resolvePlayback 失败"));
            continue;
        };
        let stream = playback
            .get("streams")
            .and_then(Value::as_array)
            .and_then(|s| s.first());
        let Some(play_url) = stream
            .and_then(|s| s.get("url"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            manager.crumb(&format!("[crumb] pan {cat_id} 无播放地址"));
            continue;
        };
        let headers = stream
            .and_then(|s| s.get("headers"))
            .cloned()
            .unwrap_or(json!({}));
        let Ok(media) = manager.prepare_direct(&cat_id, play_url, headers).await else {
            manager.crumb(&format!("[crumb] pan {cat_id} prepare_direct 失败"));
            continue;
        };
        manager.crumb(&format!("[crumb] pan {cat_id} 解析成功"));
        let title = p
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| p.get("name").and_then(Value::as_str))
            .map(String::from);
        return Some((media, title));
    }
    manager.crumb("[crumb] pan 全部失败，回退浏览器");
    None
}

/// WebHome 缓存与绑定插件共用同一份存储，键名前缀 `webhome:`，与插件
/// 自身的键隔离；clear 只清这个前缀，不动插件的其他数据。
///
/// 清掉指定存储里全部 `webhome:` 前缀的键，返回删掉的键数（v0.0.84
/// 全清复用同一逻辑；不要整个删掉存储文件）。
pub(crate) fn clear_webhome_prefix_keys(store: &Store) -> Result<usize> {
    let keys = store
        .operation(
            "keys",
            &Transfer::from_json(json!({ "prefix": "webhome:" })),
        )?
        .json();
    let mut deleted = 0;
    if let Some(keys) = keys.as_array() {
        for k in keys {
            if let Some(k) = k.as_str() {
                store.operation("delete", &Transfer::from_json(json!({ "key": k })))?;
                deleted += 1;
            }
        }
    }
    Ok(deleted)
}

async fn cache(
    manager: &Arc<PluginManager>,
    plugin_id: &str,
    method: &str,
    p: &Value,
) -> Result<Value> {
    let store = manager.store(plugin_id).await?;
    // clear 不带 key：它按前缀清，不先取 key。
    if method == "cache.clear" {
        clear_webhome_prefix_keys(&store)?;
        return Ok(json!({ "code": 0 }));
    }
    let key = format!("webhome:{}", text(p, "k")?);
    if key.len() > 256 {
        return Err(PluginError::invalid("缓存 key 过长"));
    }
    match method {
        "cache.set" => {
            store.operation(
                "set",
                &Transfer::from_json(json!({ "key": key, "value": p["v"].clone() })),
            )?;
            Ok(json!({ "code": 0 }))
        }
        "cache.get" => Ok(store
            .operation("get", &Transfer::from_json(json!({ "key": key })))?
            .json()),
        "cache.del" => {
            store.operation("delete", &Transfer::from_json(json!({ "key": key })))?;
            Ok(json!({ "code": 0 }))
        }
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_webhome_prefix_keys_only_deletes_webhome_prefix() {
        // v0.0.84：只清 webhome: 前缀，插件自身的键不动；存储文件本身不删。
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("storage.json")).unwrap();
        for key in ["webhome:a", "webhome:b", "own:key", "other"] {
            store
                .operation(
                    "set",
                    &Transfer::from_json(json!({ "key": key, "value": "v" })),
                )
                .unwrap();
        }
        assert_eq!(clear_webhome_prefix_keys(&store).unwrap(), 2);
        assert_eq!(clear_webhome_prefix_keys(&store).unwrap(), 0);
        let remaining = store
            .operation("keys", &Transfer::from_json(json!({ "prefix": "" })))
            .unwrap()
            .json();
        let mut remaining: Vec<&str> = remaining
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        remaining.sort_unstable();
        assert_eq!(remaining, vec!["other", "own:key"]);
        assert!(dir.path().join("storage.json").exists());
    }

    #[test]
    fn canonical_aliases() {
        assert_eq!(canonical("req"), "net.request");
        assert_eq!(canonical("play"), "player.playUrl");
        assert_eq!(canonical("vod"), "player.playVod");
        assert_eq!(canonical("search"), "app.search");
        assert_eq!(canonical("history_list"), "app.history");
        assert_eq!(canonical("config"), "config.info");
        assert_eq!(canonical("ctrl"), "player.control");
        assert_eq!(canonical("net.request"), "net.request");
    }

    #[test]
    fn first_pan_episode_takes_first_line_first_episode() {
        let detail = json!({"playlists": [
            {"id": "nodejs_push::夸克原画", "label": "夸克原画", "episodes": [
                {"id": "nodejs_push::ZXlKaGJt", "name": "密探2025.mp4"},
                {"id": "nodejs_push::eHlKaGJt", "name": "密探2025-2.mp4"},
            ]},
            {"id": "nodejs_push::夸克高清", "label": "夸克高清", "episodes": [
                {"id": "nodejs_push::abc", "name": "密探2025.mp4"},
            ]},
        ]});
        assert_eq!(
            first_pan_episode(&detail),
            Some((
                "nodejs_push::夸克原画".to_string(),
                "nodejs_push::ZXlKaGJt".to_string(),
            ))
        );
        assert_eq!(first_pan_episode(&json!({"playlists": []})), None);
        assert_eq!(
            first_pan_episode(&json!({"playlists": [{"id": "x", "episodes": []}]})),
            None
        );
    }
}
