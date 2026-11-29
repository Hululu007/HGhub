//! WebHome 网盘 token 单独配置（夸克先行，其他盘以后再加）。
//!
//! 与猫源的网盘配置完全独立：猫源的 `index.config.js` 不动，WebHome
//! 用自己的一份 token（设置菜单 → WebHome 网盘，扫码登录或手动粘贴）。
//! 这份配置适用全部 WebHome 源（以后新增的 WebHome 源也共用）。
//! token 存在 App 数据目录的 `webhome-pan-tokens.json`（与
//! `cat-sources.json` 同一级）。
//!
//! 此文件含凭据：token 值绝不记日志、不经 IPC 返回给前端（前端只问
//! 状态），也不随任何导出、分享或诊断上报。

use crate::{store::atomic_write, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// 单个网盘的登录态（夸克先行；其它盘以后按同一形状扩展）。
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PanProviderTokens {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cookie: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save_dir_id: Option<String>,
}

impl PanProviderTokens {
    pub fn has_cookie(&self) -> bool {
        self.cookie.as_ref().is_some_and(|c| !c.trim().is_empty())
    }
}

/// 全部网盘的登录态（键是网盘 id，如 `"quark"`）。
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WebhomePanTokens {
    pub providers: BTreeMap<String, PanProviderTokens>,
}

impl WebhomePanTokens {
    pub fn quark(&self) -> &PanProviderTokens {
        static EMPTY: PanProviderTokens = PanProviderTokens {
            cookie: None,
            member_type: None,
            checked_at: None,
            save_dir_id: None,
        };
        self.providers.get("quark").unwrap_or(&EMPTY)
    }
}

/// 与 `cat-sources.json` 同一级（App 数据目录；父目录不存在时回落到 root 内）。
pub fn tokens_path(root: &Path) -> PathBuf {
    root.parent()
        .map(|p| p.join("webhome-pan-tokens.json"))
        .unwrap_or_else(|| root.join("webhome-pan-tokens.json"))
}

pub fn load(root: &Path) -> WebhomePanTokens {
    let path = tokens_path(root);
    if !path.exists() {
        return WebhomePanTokens::default();
    }
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => WebhomePanTokens::default(),
    }
}

pub fn save(root: &Path, tokens: &WebhomePanTokens) -> Result<()> {
    let bytes = serde_json::to_vec(tokens)
        .map_err(|e| crate::PluginError::invalid(format!("WebHome 网盘 token 保存失败：{e}")))?;
    atomic_write(&tokens_path(root), &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_through_file() {
        let dir = std::env::temp_dir().join(format!("webhome-pan-{}", uuid::Uuid::new_v4()));
        let mut tokens = WebhomePanTokens::default();
        tokens.providers.insert(
            "quark".to_string(),
            PanProviderTokens {
                cookie: Some("__pus=x;__uid=y".into()),
                member_type: Some("SUPER_VIP".into()),
                checked_at: Some(1),
                save_dir_id: None,
            },
        );
        save(&dir, &tokens).unwrap();
        let back = load(&dir);
        assert!(back.quark().has_cookie());
        assert_eq!(back.quark().member_type.as_deref(), Some("SUPER_VIP"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
