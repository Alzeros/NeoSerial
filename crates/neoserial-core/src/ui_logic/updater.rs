//! GPUI 独立更新客户端、更新提醒策略、Minisign 签名校验与原子回滚安装。
//!
//! 关键安全与隔离约束（对应计划第 6 章 R01 与第 8.2 节）：
//! - 使用独立的 GPUI 更新清单（`latest-gpui.json`，且显式声明 `channel = "gpui"`），
//!   强制拒绝 Tauri 的 `/latest.json` 或缺少 GPUI 通道标记的清单，防止跨版本串线升级。
//! - 所有下载产物在替换本地二进制前必须通过 Minisign Ed25519 密码学签名校验（支持 `Ed` 原文
//!   与 `ED` BLAKE2b-512 预哈希两种标准格式 + trusted comment 全局签名）及可选 SHA-256 校验。
//! - 便携式自更新先原子备份旧可执行文件，新文件落地失败时自动回滚并清理临时文件。
//! - 提醒策略 1:1 对齐原 `src/lib/updateReminder.ts`（24h 节流、7 天暂缓、忽略版本、禁用隔离）。

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::config::settings::UpdaterSettings;

/// 一天的毫秒数（与原 `updateReminder.ts` 的 `DAY` 保持一致）。
pub const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// GPUI 独立更新通道标识。
pub const GPUI_CHANNEL: &str = "gpui";

/// GPUI 独立产品标识。
pub const GPUI_PRODUCT: &str = "neoserial-gpui";

const UPDATE_MIRROR_BASE: &str = "https://dl.neo.loc.cc/";

/// GPUI 独立默认更新清单地址（绝不复用 Tauri 的 `latest.json`）。
pub const DEFAULT_GPUI_ENDPOINTS: &[&str] = &[
    "https://raw.githubusercontent.com/Alzeros/NeoSerial/gpui-updates/latest-gpui.json",
    "https://dl.neo.loc.cc/latest-gpui.json",
    // GPUI 单独发布可能晚于仓库的 Latest Release，因此优先读取两个 GPUI 专用源。
    "https://github.com/Alzeros/NeoSerial/releases/latest/download/latest-gpui.json",
];

/// 预发布通道单独推进。转正时由发布流程同步写入稳定版清单。
pub const PREVIEW_GPUI_ENDPOINTS: &[&str] = &[
    "https://raw.githubusercontent.com/Alzeros/NeoSerial/gpui-updates/latest-gpui-preview.json",
    "https://dl.neo.loc.cc/latest-gpui-preview.json",
];

/// 单次更新包最大允许大小（256 MiB），防止恶意或损坏响应耗尽磁盘。
pub const MAX_UPDATE_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;

/// 更新清单最大允许大小（512 KiB）。
const MAX_MANIFEST_BYTES: usize = 512 * 1024;

/// 更新摘要（用于持久化记录与 UI 提示）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub version: String,
    pub body: String,
}

/// 当前毫秒级 Unix 时间戳。
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 判断此刻是否应当触发一次自动检查（与 `src/lib/updateReminder.ts::checkDue` 完全等价）。
pub fn check_due(settings: &UpdaterSettings, current: &str, now: u64) -> bool {
    settings.auto_check
        && (settings.checked_version != current
            || settings.last_check_at == 0
            || now < settings.last_check_at
            || now - settings.last_check_at >= DAY_MS)
}

/// 判断标题栏此刻是否应当显示新版本提醒（与 `src/lib/updateReminder.ts::noticeVersion` 完全等价）。
pub fn notice_version(settings: &UpdaterSettings, current: &str, now: u64) -> Option<String> {
    let version = settings.available_version.as_str();
    if !settings.auto_check
        || version.is_empty()
        || settings.checked_version != current
        || version == current
        || settings.ignored_version == version
        || (settings.snoozed_version == version && now < settings.snooze_until)
    {
        return None;
    }
    Some(version.to_string())
}

/// 构造自动检查发起前的时间戳防抖补丁（即使网络失败也抑制 24h 内重复请求）。
pub fn automatic_attempt_patch(settings: &UpdaterSettings, current: &str, now: u64) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("last_check_at".into(), json!(now));
    obj.insert("checked_version".into(), json!(current));
    if settings.checked_version != current {
        obj.insert("available_version".into(), json!(""));
        obj.insert("release_notes".into(), json!(""));
    }
    json!({ "updater": obj })
}

/// 构造检查结果持久化补丁（有新版本记录版本与说明，否则清空缓存）。
pub fn result_patch(current: &str, now: u64, update: Option<&UpdateInfo>) -> Value {
    json!({
        "updater": {
            "checked_version": current,
            "last_check_at": now,
            "available_version": update.map(|u| u.version.as_str()).unwrap_or(""),
            "release_notes": update.map(|u| u.body.as_str()).unwrap_or(""),
        }
    })
}

/// 构造 7 天内不再提醒该版本的补丁。
pub fn snooze_patch(version: &str, now: u64) -> Value {
    json!({
        "updater": {
            "snoozed_version": version,
            "snooze_until": now.saturating_add(7 * DAY_MS),
        }
    })
}

/// 构造永久忽略该版本自动提醒的补丁。
pub fn ignore_patch(version: &str) -> Value {
    json!({
        "updater": {
            "ignored_version": version,
        }
    })
}

/// 构造自动检查开关补丁。
pub fn auto_check_patch(enabled: bool) -> Value {
    json!({
        "updater": {
            "auto_check": enabled,
        }
    })
}

/// 当前平台目标键（例如 `windows-x86_64`、`windows-aarch64`）。
pub fn current_target_key() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// GPUI 独立更新包类型。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateAssetKind {
    /// 独立单文件可执行程序（便携式原子替换 + 回滚）。
    #[default]
    PortableExe,
    /// Windows 安装包（验签通过后启动安装程序）。
    Installer,
}

impl UpdateAssetKind {
    /// 旧版免安装客户端固定读取未加后缀的键，缺少安装包时不跨类型回退。
    pub fn target_key(self) -> String {
        match self {
            Self::PortableExe => current_target_key(),
            Self::Installer => format!("{}-nsis", current_target_key()),
        }
    }

    fn for_target(target: &str) -> Result<Self, String> {
        match target {
            "windows-x86_64" => Ok(Self::PortableExe),
            "windows-x86_64-nsis" => Ok(Self::Installer),
            _ => Err(format!("不支持的 GPUI 更新目标: {target}")),
        }
    }

    pub fn filename(self, version: &str) -> String {
        let suffix = match self {
            Self::PortableExe => "portable",
            Self::Installer => "setup",
        };
        format!("NeoSerial-GPUI_{version}_x64-{suffix}.exe")
    }
}

/// 单个平台的 GPUI 更新包条目。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuiUpdateAsset {
    pub url: String,
    pub signature: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub kind: UpdateAssetKind,
}

/// GPUI 独立更新清单（`latest-gpui.json`）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuiUpdateManifest {
    pub channel: String,
    pub product: String,
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub pub_date: String,
    pub platforms: BTreeMap<String, GpuiUpdateAsset>,
}

/// 经过通道、版本、架构、URL 与文件名校验后的可用更新。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedGpuiUpdate {
    pub version: String,
    pub notes: String,
    pub pub_date: String,
    pub target: String,
    pub url: String,
    pub filename: String,
    pub signature: String,
    pub sha256: Option<String>,
    pub kind: UpdateAssetKind,
    /// 该更新是否来自用户显式配置的自定义 `http://` 更新源。
    pub from_custom_http: bool,
}

impl ResolvedGpuiUpdate {
    pub fn info(&self) -> UpdateInfo {
        UpdateInfo {
            version: self.version.clone(),
            body: self.notes.clone(),
        }
    }
}

/// GPUI 更新客户端通道配置。
#[derive(Clone, Debug)]
pub struct UpdateChannelConfig {
    pub endpoints: Vec<String>,
    pub pubkey: String,
    pub target_key: String,
    /// 仅在显式隔离联调或本地测试时允许 `http://127.0.0.1` / `http://[::1]`。
    pub allow_loopback_http: bool,
    /// 用户显式配置的自定义 `http://` 更新清单地址（仅对该地址及其返回的更新包生效）。
    pub custom_http_source: Option<String>,
    pub timeout: Duration,
}

impl UpdateChannelConfig {
    /// 从编译期默认值构造正式 GPUI 通道配置（pubkey 需在发布构建期注入 `NEOSERIAL_GPUI_UPDATE_PUBKEY`）。
    pub fn default_gpui() -> Self {
        let endpoints = if env!("CARGO_PKG_VERSION_PRE").is_empty() {
            DEFAULT_GPUI_ENDPOINTS
        } else {
            PREVIEW_GPUI_ENDPOINTS
        };
        let pubkey = option_env!("NEOSERIAL_GPUI_UPDATE_PUBKEY")
            .unwrap_or("")
            .trim()
            .to_string();
        Self {
            endpoints: endpoints.iter().map(|url| (*url).to_owned()).collect(),
            pubkey,
            target_key: current_target_key(),
            allow_loopback_http: false,
            custom_http_source: None,
            timeout: Duration::from_secs(15),
        }
    }

    /// 启动时应用已保存的自定义地址。开发联调仍使用显式指定的测试源。
    pub fn use_saved_source(&mut self, settings: &UpdaterSettings) {
        if self.allow_loopback_http {
            return;
        }
        self.custom_http_source = None;
        let source = settings.applied_source_url.trim();
        if source.is_empty() {
            return;
        }
        let Ok(url) = validate_custom_endpoint_url(source) else {
            return;
        };
        let normalized = url.to_string();
        if url.scheme() == "http" {
            self.custom_http_source = Some(normalized.clone());
        }
        self.endpoints.retain(|endpoint| endpoint != &normalized);
        if let Some(index) = self
            .endpoints
            .iter()
            .position(|endpoint| endpoint.starts_with(UPDATE_MIRROR_BASE))
        {
            let mirror = self.endpoints.remove(index);
            self.endpoints.insert(0, mirror);
        }
        self.endpoints.insert(0, normalized);
    }

    /// 供本地回环集成测试或显式隔离联调构造配置。
    pub fn for_local_test(endpoint: impl Into<String>, pubkey: impl Into<String>) -> Self {
        Self {
            endpoints: vec![endpoint.into()],
            pubkey: pubkey.into(),
            target_key: current_target_key(),
            allow_loopback_http: true,
            custom_http_source: None,
            timeout: Duration::from_secs(10),
        }
    }
}

/// 自定义源可留空。非空地址支持 HTTP 或 HTTPS（供内网镜像使用），仍保持产品隔离与验签要求。
pub fn normalize_custom_source(value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        return Ok(String::new());
    }
    validate_custom_endpoint_url(value).map(|url| url.to_string())
}

fn reject_tauri_manifest(url: &reqwest::Url) -> Result<(), String> {
    let lower_path = url.path().to_ascii_lowercase();
    if lower_path.ends_with("/latest.json") || lower_path == "latest.json" {
        return Err(
            "安全隔离拒绝: GPUI 更新通道不得复用 Tauri 的 latest.json，请使用独立 latest-gpui.json"
                .into(),
        );
    }
    Ok(())
}

/// 校验用户自定义的更新清单地址（允许 HTTP 或 HTTPS，仍禁止内嵌凭据并隔离 Tauri 的 `/latest.json`）。
fn validate_custom_endpoint_url(raw: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|e| format!("更新地址无效: {e}"))?;
    validate_transport_url(&url, false, true, "更新地址")?;
    reject_tauri_manifest(&url)?;
    Ok(url)
}

/// 校验更新清单端点 URL，强制隔离 Tauri 的 `/latest.json`。
pub fn validate_endpoint_url(raw: &str, allow_loopback_http: bool) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|e| format!("更新地址无效: {e}"))?;
    validate_transport_url(&url, allow_loopback_http, false, "更新地址")?;
    reject_tauri_manifest(&url)?;
    Ok(url)
}

fn validate_transport_url(
    url: &reqwest::Url,
    allow_loopback_http: bool,
    allow_custom_http: bool,
    label: &str,
) -> Result<(), String> {
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!("{label}不得包含嵌入式凭据"));
    }
    match url.scheme() {
        "https" => {
            if !url.has_host() {
                return Err(format!("{label}缺少主机名"));
            }
            Ok(())
        }
        "http" if allow_custom_http => {
            if !url.has_host() {
                return Err(format!("{label}缺少主机名"));
            }
            Ok(())
        }
        "http" if allow_loopback_http && is_loopback_host(url.host_str()) => Ok(()),
        other if allow_custom_http => Err(format!(
            "{label}仅允许 HTTP 或 HTTPS 协议（当前为 {other}）"
        )),
        other => Err(format!("{label}仅允许 HTTPS 协议（当前为 {other}）")),
    }
}

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("127.0.0.1" | "localhost" | "[::1]" | "::1"))
}

fn parse_semver(raw: &str) -> Result<semver::Version, String> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    semver::Version::parse(trimmed).map_err(|e| format!("版本号无效 ({raw}): {e}"))
}

/// 校验下载文件名（拒绝路径穿越、目录分隔符、非可执行后缀及 Tauri 专属包名）。
pub fn validate_asset_filename(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 160 {
        return Err("更新文件名长度无效".into());
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains(':')
        || trimmed.contains('\0')
    {
        return Err(format!("更新文件名包含非法路径字符: {trimmed}"));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.ends_with(".msi.zip") || lower.contains("tauri") {
        return Err(format!("更新文件名疑似旧版 Tauri 产物，已拒绝: {trimmed}"));
    }
    if !lower.ends_with(".exe") {
        return Err(format!("Windows GPUI 更新产物仅接受 .exe 文件: {trimmed}"));
    }
    Ok(trimmed.to_string())
}

/// 校验 GPUI 更新清单并挑选当前平台产物。
///
/// 返回 `Ok(None)` 表示当前已是最新或更高版本（绝不降级）。
pub fn validate_manifest_and_select_asset(
    manifest: &GpuiUpdateManifest,
    current_version: &str,
    target_key: &str,
    allow_loopback_http: bool,
) -> Result<Option<ResolvedGpuiUpdate>, String> {
    validate_manifest_and_select_asset_with_http(
        manifest,
        current_version,
        target_key,
        allow_loopback_http,
        false,
    )
}

fn validate_manifest_and_select_asset_with_http(
    manifest: &GpuiUpdateManifest,
    current_version: &str,
    target_key: &str,
    allow_loopback_http: bool,
    allow_custom_http: bool,
) -> Result<Option<ResolvedGpuiUpdate>, String> {
    if !manifest.channel.eq_ignore_ascii_case(GPUI_CHANNEL) {
        return Err(format!(
            "更新清单通道不匹配：期望 \"{GPUI_CHANNEL}\"，实际 \"{}\"",
            manifest.channel
        ));
    }
    if manifest.product != GPUI_PRODUCT {
        return Err(format!(
            "更新清单产品标识不匹配：期望 \"{GPUI_PRODUCT}\"，实际 \"{}\"",
            manifest.product
        ));
    }

    let current = parse_semver(current_version)?;
    let remote = parse_semver(&manifest.version)?;
    if !remote.build.is_empty() || !current.build.is_empty() {
        return Err("更新版本不支持构建元数据".into());
    }
    if remote <= current || (current.pre.is_empty() && !remote.pre.is_empty()) {
        return Ok(None);
    }

    let asset = manifest
        .platforms
        .get(target_key)
        .ok_or_else(|| format!("更新清单未包含当前平台目标 {target_key}"))?;

    let download_url =
        reqwest::Url::parse(asset.url.trim()).map_err(|e| format!("更新包下载地址无效: {e}"))?;
    validate_transport_url(
        &download_url,
        allow_loopback_http,
        allow_custom_http,
        "更新包下载地址",
    )?;

    let derived_name = asset
        .filename
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            download_url
                .path_segments()
                .and_then(|mut s| s.next_back())
                .filter(|s| !s.is_empty())
        })
        .ok_or_else(|| "无法从更新清单推导下载文件名".to_string())?;
    let filename = validate_asset_filename(derived_name)?;

    // 两条线均有 Windows exe。文件名、版本、分发方式与签名注释必须对应同一个文件。
    let kind = UpdateAssetKind::for_target(target_key)?;
    let expected = kind.filename(&remote.to_string());
    if asset.kind != kind
        || filename != expected
        || download_url.path_segments().and_then(|mut s| s.next_back()) != Some(expected.as_str())
    {
        return Err("GPUI 更新包类型、版本或文件名不匹配".into());
    }
    if asset.signature.trim().is_empty() {
        return Err("更新清单缺少 Minisign 签名，已拒绝".into());
    }
    if let Some(sha) = asset.sha256.as_deref() {
        let hex = sha.trim();
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("更新清单中的 SHA-256 校验和格式无效".into());
        }
    }

    Ok(Some(ResolvedGpuiUpdate {
        version: remote.to_string(),
        notes: manifest.notes.clone(),
        pub_date: manifest.pub_date.clone(),
        target: target_key.to_string(),
        url: download_url.to_string(),
        filename,
        signature: asset.signature.clone(),
        sha256: asset
            .sha256
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase()),
        kind: asset.kind,
        from_custom_http: allow_custom_http,
    }))
}

// ---------------------------------------------------------------------------
// Minisign 签名解析与 Ed25519 + RFC 7693 BLAKE2b-512 验签
// ---------------------------------------------------------------------------

/// 解析后的 Minisign 公钥（2 字节算法 `RW` + 8 字节 key_id + 32 字节 Ed25519 公钥）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinisignPublicKey {
    pub key_id: [u8; 8],
    pub ed25519_key: [u8; 32],
}

impl MinisignPublicKey {
    /// 支持三种常见编码形态：
    /// 1. Tauri/minisign 风格的 Base64 包装两行文本（`untrusted comment: ...\nRW...` 整体 base64）
    /// 2. 原始两行 minisign `.pub` 文本
    /// 3. 单行 `RW...` Base64 公钥串
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("未配置 GPUI 更新公钥".into());
        }
        // 先尝试按原文两行解析；否则尝试先解外层 Base64 再按两行或 42 字节解析
        if let Ok(pk) = Self::parse_plain_text(trimmed) {
            return Ok(pk);
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(trimmed.as_bytes())
            .map_err(|e| format!("更新公钥 Base64 解码失败: {e}"))?;
        if decoded.len() == 42 {
            return Self::from_raw_bytes(&decoded);
        }
        let text = std::str::from_utf8(&decoded)
            .map_err(|_| "更新公钥内容不是有效的 UTF-8 minisign 格式".to_string())?;
        Self::parse_plain_text(text)
    }

    fn parse_plain_text(text: &str) -> Result<Self, String> {
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let key_line = match lines.as_slice() {
            [only] => *only,
            [comment, key] if comment.starts_with("untrusted comment:") => *key,
            _ => return Err("更新公钥格式无效（应为 minisign 公钥文本）".into()),
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(key_line.as_bytes())
            .map_err(|e| format!("更新公钥行 Base64 解码失败: {e}"))?;
        Self::from_raw_bytes(&bytes)
    }

    fn from_raw_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() != 42 {
            return Err(format!(
                "更新公钥长度无效：期望 42 字节，实际 {} 字节",
                bytes.len()
            ));
        }
        if &bytes[0..2] != b"Ed" && &bytes[0..2] != b"RW" {
            return Err("更新公钥算法标识无效（期望 Ed25519）".into());
        }
        let mut key_id = [0u8; 8];
        let mut ed25519_key = [0u8; 32];
        key_id.copy_from_slice(&bytes[2..10]);
        ed25519_key.copy_from_slice(&bytes[10..42]);
        Ok(Self {
            key_id,
            ed25519_key,
        })
    }
}

/// Minisign 签名算法模式：`Ed` 直接签原文，`ED` 签 BLAKE2b-512 预哈希摘要。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinisignAlgorithm {
    LegacyEd,
    PrehashedEd,
}

/// 解析后的 Minisign 4 行签名块。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinisignSignature {
    pub algorithm: MinisignAlgorithm,
    pub key_id: [u8; 8],
    pub signature: [u8; 64],
    pub trusted_comment: String,
    pub global_signature: [u8; 64],
}

impl MinisignSignature {
    /// 支持原始 4 行 minisign `.sig` 文本或整体 Base64 编码的 4 行签名（Tauri/GPUI JSON 清单格式）。
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("更新签名为空".into());
        }
        if trimmed.contains('\n') {
            return Self::parse_plain_text(trimmed);
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(trimmed.as_bytes())
            .map_err(|e| format!("更新签名 Base64 解码失败: {e}"))?;
        let text = std::str::from_utf8(&decoded)
            .map_err(|_| "更新签名内容不是有效 UTF-8 文本".to_string())?;
        Self::parse_plain_text(text)
    }

    fn parse_plain_text(text: &str) -> Result<Self, String> {
        let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
        if lines.len() < 4 {
            return Err("Minisign 签名行数不足（需 4 行）".into());
        }
        if !lines[0].starts_with("untrusted comment:") {
            return Err("Minisign 签名第 1 行缺少 untrusted comment 前缀".into());
        }
        let sig_bytes = base64::engine::general_purpose::STANDARD
            .decode(lines[1].trim().as_bytes())
            .map_err(|e| format!("Minisign 签名主体 Base64 无效: {e}"))?;
        if sig_bytes.len() != 74 {
            return Err(format!(
                "Minisign 签名主体长度无效：期望 74 字节，实际 {} 字节",
                sig_bytes.len()
            ));
        }
        let algorithm = match &sig_bytes[0..2] {
            b"Ed" => MinisignAlgorithm::LegacyEd,
            b"ED" => MinisignAlgorithm::PrehashedEd,
            _ => return Err("不支持的 Minisign 签名算法（仅支持 Ed / ED）".into()),
        };
        let mut key_id = [0u8; 8];
        let mut signature = [0u8; 64];
        key_id.copy_from_slice(&sig_bytes[2..10]);
        signature.copy_from_slice(&sig_bytes[10..74]);

        let trusted_comment = lines[2]
            .strip_prefix("trusted comment: ")
            .ok_or_else(|| "Minisign 签名第 3 行缺少 trusted comment 前缀".to_string())?
            .to_string();

        let global_bytes = base64::engine::general_purpose::STANDARD
            .decode(lines[3].trim().as_bytes())
            .map_err(|e| format!("Minisign 全局签名 Base64 无效: {e}"))?;
        if global_bytes.len() != 64 {
            return Err(format!(
                "Minisign 全局签名长度无效：期望 64 字节，实际 {} 字节",
                global_bytes.len()
            ));
        }
        let mut global_signature = [0u8; 64];
        global_signature.copy_from_slice(&global_bytes);

        Ok(Self {
            algorithm,
            key_id,
            signature,
            trusted_comment,
            global_signature,
        })
    }
}

/// 清单本身可由镜像改写，签名中的文件名必须与当前待安装版本相符。
pub fn check_signed_filename(comment: &str, filename: &str) -> Result<(), String> {
    let mut fields = comment
        .split('\t')
        .filter_map(|part| part.strip_prefix("file:"));
    if fields.next() != Some(filename) || fields.next().is_some() {
        return Err("签名中的文件名与 GPUI 更新包不一致".to_string());
    }
    Ok(())
}

/// 使用 Minisign 公钥完整校验更新包字节的密码学签名（含 Key ID、内容签名与 trusted comment 全局签名）。
pub fn verify_minisign_signature(
    pubkey_raw: &str,
    signature_raw: &str,
    payload: &[u8],
) -> Result<String, String> {
    let pubkey = MinisignPublicKey::parse(pubkey_raw)?;
    let sig = MinisignSignature::parse(signature_raw)?;

    if sig.key_id != pubkey.key_id {
        return Err("更新签名 Key ID 与内置公钥不匹配，已拒绝安装".into());
    }

    let verifier = UnparsedPublicKey::new(&ED25519, &pubkey.ed25519_key);
    match sig.algorithm {
        MinisignAlgorithm::LegacyEd => {
            verifier
                .verify(payload, &sig.signature)
                .map_err(|_| "更新包 Minisign 签名校验失败（内容可能被篡改或损坏）".to_string())?;
        }
        MinisignAlgorithm::PrehashedEd => {
            let digest = blake2b_512(payload);
            verifier.verify(&digest, &sig.signature).map_err(|_| {
                "更新包 Minisign 预哈希签名校验失败（内容可能被篡改或损坏）".to_string()
            })?;
        }
    }

    let mut global_msg = Vec::with_capacity(64 + sig.trusted_comment.len());
    global_msg.extend_from_slice(&sig.signature);
    global_msg.extend_from_slice(sig.trusted_comment.as_bytes());
    verifier
        .verify(&global_msg, &sig.global_signature)
        .map_err(|_| "更新包 Minisign 全局信任注释签名校验失败".to_string())?;

    Ok(sig.trusted_comment)
}

/// 计算 SHA-256 小写十六进制摘要。
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// 纯 Rust RFC 7693 BLAKE2b-512（无密钥、64 字节摘要），专供 Minisign `ED` 预哈希验签。
pub fn blake2b_512(input: &[u8]) -> [u8; 64] {
    const IV: [u64; 8] = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
        0x510e527fade682d1,
        0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b,
        0x5be0cd19137e2179,
    ];
    const SIGMA: [[usize; 16]; 12] = [
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
        [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
        [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
        [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
        [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
        [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
        [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
        [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
        [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    ];

    #[inline(always)]
    fn g(v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64) {
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
        v[d] = (v[d] ^ v[a]).rotate_right(32);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(24);
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
        v[d] = (v[d] ^ v[a]).rotate_right(16);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(63);
    }

    fn compress(h: &mut [u64; 8], block: &[u8; 128], t: u128, last: bool) {
        let mut m = [0u64; 16];
        for (i, chunk) in block.as_chunks::<8>().0.iter().enumerate() {
            m[i] = u64::from_le_bytes(*chunk);
        }
        let mut v = [0u64; 16];
        v[0..8].copy_from_slice(h);
        v[8..16].copy_from_slice(&IV);
        v[12] ^= t as u64;
        v[13] ^= (t >> 64) as u64;
        if last {
            v[14] = !v[14];
        }
        for s in &SIGMA {
            g(&mut v, 0, 4, 8, 12, m[s[0]], m[s[1]]);
            g(&mut v, 1, 5, 9, 13, m[s[2]], m[s[3]]);
            g(&mut v, 2, 6, 10, 14, m[s[4]], m[s[5]]);
            g(&mut v, 3, 7, 11, 15, m[s[6]], m[s[7]]);
            g(&mut v, 0, 5, 10, 15, m[s[8]], m[s[9]]);
            g(&mut v, 1, 6, 11, 12, m[s[10]], m[s[11]]);
            g(&mut v, 2, 7, 8, 13, m[s[12]], m[s[13]]);
            g(&mut v, 3, 4, 9, 14, m[s[14]], m[s[15]]);
        }
        for i in 0..8 {
            h[i] ^= v[i] ^ v[i + 8];
        }
    }

    let mut h = IV;
    // fanout = 1, depth = 1, digest_len = 64, key_len = 0
    h[0] ^= 0x0101_0040;

    if input.is_empty() {
        compress(&mut h, &[0u8; 128], 0, true);
    } else {
        let mut offset = 0usize;
        while input.len() - offset > 128 {
            let mut block = [0u8; 128];
            block.copy_from_slice(&input[offset..offset + 128]);
            offset += 128;
            compress(&mut h, &block, offset as u128, false);
        }
        let mut last_block = [0u8; 128];
        let rem = input.len() - offset;
        last_block[..rem].copy_from_slice(&input[offset..]);
        compress(&mut h, &last_block, input.len() as u128, true);
    }

    let mut out = [0u8; 64];
    for (i, word) in h.iter().enumerate() {
        out[i * 8..(i + 1) * 8].copy_from_slice(&word.to_le_bytes());
    }
    out
}

// ---------------------------------------------------------------------------
// 网络拉取、流式验签下载与原子回滚安装
// ---------------------------------------------------------------------------

/// 下载进度通知。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadProgress {
    Started { total_bytes: u64 },
    Chunk { downloaded: u64, total_bytes: u64 },
    Finished { total_bytes: u64 },
}

/// 已验签落地到暂存目录的更新文件。
#[derive(Clone, Debug)]
pub struct VerifiedDownload {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    pub trusted_comment: String,
    pub kind: UpdateAssetKind,
}

/// 便携版可执行文件替换结果。
#[derive(Clone, Debug)]
pub struct AppliedPortableUpdate {
    pub target_exe: PathBuf,
    pub backup_exe: PathBuf,
}

fn build_http_client(
    timeout: Duration,
    allow_loopback: bool,
    allow_custom_http: bool,
) -> Result<reqwest::Client, String> {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut builder = reqwest::Client::builder()
        .timeout(timeout)
        .https_only(!allow_loopback && !allow_custom_http)
        .user_agent(format!("NeoSerial-GPUI/{}", env!("CARGO_PKG_VERSION")));
    if allow_loopback {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|e| format!("初始化更新网络客户端失败: {e}"))
}

/// 轮询 GPUI 独立更新端点，返回经过通道/版本/架构/文件名校验后的可用更新。
pub async fn check_gpui_update(
    config: &UpdateChannelConfig,
    current_version: &str,
) -> Result<Option<ResolvedGpuiUpdate>, String> {
    if config.endpoints.is_empty() {
        return Err("未配置 GPUI 更新检查地址".into());
    }
    let mut https_client: Option<reqwest::Client> = None;
    let mut http_client: Option<reqwest::Client> = None;
    let mut last_error = String::new();
    let mut manifest_not_found = false;
    for endpoint in &config.endpoints {
        let is_custom_http = !config.allow_loopback_http
            && config.custom_http_source.as_deref() == Some(endpoint.as_str());
        let url = match if is_custom_http {
            validate_custom_endpoint_url(endpoint)
        } else {
            validate_endpoint_url(endpoint, config.allow_loopback_http)
        } {
            Ok(u) => u,
            Err(err) => {
                last_error = err;
                continue;
            }
        };
        let use_custom_http = is_custom_http && url.scheme() == "http";
        let client = if config.allow_loopback_http || use_custom_http {
            if http_client.is_none() {
                http_client = Some(build_http_client(
                    config.timeout,
                    config.allow_loopback_http,
                    use_custom_http,
                )?);
            }
            http_client.as_ref().unwrap()
        } else {
            if https_client.is_none() {
                https_client = Some(build_http_client(config.timeout, false, false)?);
            }
            https_client.as_ref().unwrap()
        };
        let origin = url.origin().ascii_serialization();
        let response = match client.get(url).send().await {
            Ok(resp) => resp,
            Err(err) => {
                last_error = format!("请求更新清单失败（{origin}）：{}", err.without_url());
                continue;
            }
        };
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            manifest_not_found = true;
            continue;
        }
        if !response.status().is_success() {
            last_error = format!("更新服务返回异常状态码: {}", response.status());
            continue;
        }
        let body = match response.bytes().await {
            Ok(b) if b.len() <= MAX_MANIFEST_BYTES => b,
            Ok(_) => {
                last_error = "更新清单体积超出安全上限".into();
                continue;
            }
            Err(err) => {
                last_error = format!("读取更新清单失败（{origin}）：{}", err.without_url());
                continue;
            }
        };
        let manifest: GpuiUpdateManifest = match serde_json::from_slice(&body) {
            Ok(m) => m,
            Err(err) => {
                last_error = format!("解析 GPUI 更新清单失败（可能指向了非 GPUI 清单）: {err}");
                continue;
            }
        };
        match validate_manifest_and_select_asset_with_http(
            &manifest,
            current_version,
            &config.target_key,
            config.allow_loopback_http,
            use_custom_http,
        ) {
            Ok(update) => return Ok(update),
            Err(err) => last_error = err,
        }
    }
    Err(if last_error.is_empty() {
        "各更新源均未找到 GPUI 更新清单（HTTP 404）。请确认清单已发布。".into()
    } else if manifest_not_found {
        format!("部分更新源未找到 GPUI 更新清单（HTTP 404）。{last_error}")
    } else {
        last_error
    })
}

/// 下载更新产物到独立暂存目录，并在落盘提权前严格执行 SHA-256 与 Minisign 签名校验。
///
/// 任何一步失败均会清理 `.part` 临时文件，绝不留下未验签的可执行文件。
pub async fn download_and_verify_update<F>(
    config: &UpdateChannelConfig,
    update: &ResolvedGpuiUpdate,
    staging_dir: &Path,
    mut on_progress: F,
) -> Result<VerifiedDownload, String>
where
    F: FnMut(DownloadProgress),
{
    if update.target != config.target_key
        || update.kind != UpdateAssetKind::for_target(&config.target_key)?
        || update.filename != update.kind.filename(&update.version)
    {
        return Err("待下载的 GPUI 更新包与本机安装类型不一致".into());
    }
    // 下载前先验证公钥格式，避免白下载大文件。
    MinisignPublicKey::parse(&config.pubkey)?;
    let allow_custom_http = !config.allow_loopback_http
        && update.from_custom_http
        && config.custom_http_source.is_some();
    let url = reqwest::Url::parse(&update.url).map_err(|e| format!("更新下载地址无效: {e}"))?;
    validate_transport_url(
        &url,
        config.allow_loopback_http,
        allow_custom_http,
        "更新包下载地址",
    )?;
    let safe_name = validate_asset_filename(&update.filename)?;

    fs::create_dir_all(staging_dir).map_err(|e| format!("创建更新暂存目录失败: {e}"))?;
    let part_path = staging_dir.join(format!("{safe_name}.part"));
    let final_path = staging_dir.join(&safe_name);
    let _ = fs::remove_file(&part_path);

    let client = build_http_client(
        config.timeout.max(Duration::from_secs(60)),
        config.allow_loopback_http,
        allow_custom_http && url.scheme() == "http",
    )?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("下载更新包失败: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("下载更新包失败，HTTP {}", response.status()));
    }
    let total_bytes = response.content_length().unwrap_or(0);
    if total_bytes > MAX_UPDATE_ARTIFACT_BYTES {
        return Err("更新包体积超出安全上限，已中止下载".into());
    }
    on_progress(DownloadProgress::Started { total_bytes });

    let mut file = File::create(&part_path).map_err(|e| format!("创建临时更新文件失败: {e}"))?;
    let mut downloaded: u64 = 0;
    let mut buffer = Vec::with_capacity(total_bytes.min(8 * 1024 * 1024) as usize);

    let download_res: Result<(), String> = async {
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| format!("读取更新数据流失败: {e}"))?
        {
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_UPDATE_ARTIFACT_BYTES {
                return Err("下载数据超过安全上限，已中止".into());
            }
            file.write_all(&chunk)
                .map_err(|e| format!("写入更新临时文件失败: {e}"))?;
            buffer.extend_from_slice(&chunk);
            on_progress(DownloadProgress::Chunk {
                downloaded,
                total_bytes,
            });
        }
        file.flush()
            .map_err(|e| format!("刷新更新临时文件失败: {e}"))?;
        Ok(())
    }
    .await;

    drop(file);
    if let Err(err) = download_res {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }

    let actual_sha256 = sha256_hex(&buffer);
    if let Some(expected_sha) = update.sha256.as_deref() {
        if actual_sha256 != expected_sha {
            let _ = fs::remove_file(&part_path);
            return Err("更新包 SHA-256 摘要不匹配，已删除损坏文件".into());
        }
    }

    let trusted_comment =
        match verify_minisign_signature(&config.pubkey, &update.signature, &buffer) {
            Ok(comment) => comment,
            Err(err) => {
                let _ = fs::remove_file(&part_path);
                return Err(err);
            }
        };

    if let Err(err) = check_signed_filename(&trusted_comment, &safe_name) {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    if let Err(e) = fs::rename(&part_path, &final_path) {
        let _ = fs::remove_file(&part_path);
        return Err(format!("提交已验签更新文件失败: {e}"));
    }

    on_progress(DownloadProgress::Finished {
        total_bytes: downloaded,
    });

    Ok(VerifiedDownload {
        path: final_path,
        bytes: downloaded,
        sha256: actual_sha256,
        trusted_comment,
        kind: update.kind,
    })
}

/// 将已验签的新便携版 exe 原子替换到 `current_exe`，失败时自动把 `.bak` 回滚回原位。
///
/// Windows 允许在进程运行中重命名当前 `.exe`（只禁止原地覆写），
/// 因此“备份旧 exe → 放入新 exe → 失败自动恢复旧 exe”可稳定完成原位升级。
pub fn apply_portable_exe_update(
    current_exe: &Path,
    verified_new_exe: &Path,
) -> Result<AppliedPortableUpdate, String> {
    apply_portable_exe_update_with(current_exe, verified_new_exe, |src, dst| {
        fs::rename(src, dst).or_else(|_| {
            // 跨卷时 rename 会报 EXDEV，回落到 copy + 校验写入成功再删除暂存文件。
            fs::copy(src, dst).map(|_| {
                let _ = fs::remove_file(src);
            })
        })
    })
}

fn apply_portable_exe_update_with<F>(
    current_exe: &Path,
    verified_new_exe: &Path,
    install_fn: F,
) -> Result<AppliedPortableUpdate, String>
where
    F: FnOnce(&Path, &Path) -> std::io::Result<()>,
{
    if !current_exe.is_file() {
        return Err(format!(
            "当前程序文件不存在或不是常规文件: {}",
            current_exe.display()
        ));
    }
    if !verified_new_exe.is_file() {
        return Err(format!(
            "待替换更新文件不存在或不是常规文件: {}",
            verified_new_exe.display()
        ));
    }
    let backup_exe = backup_path_for(current_exe);
    if backup_exe.exists() {
        let _ = fs::remove_file(&backup_exe);
    }

    fs::rename(current_exe, &backup_exe)
        .map_err(|e| format!("备份旧版本程序失败（未改动原程序）: {e}"))?;

    if let Err(install_err) = install_fn(verified_new_exe, current_exe) {
        let _ = fs::remove_file(current_exe);
        return match fs::rename(&backup_exe, current_exe) {
            Ok(()) => Err(format!("替换新版本失败，已自动回滚原版本: {install_err}")),
            Err(rollback_err) => Err(format!(
                "替换新版本失败 ({install_err})，且回滚旧版本失败 ({rollback_err})，备份位于 {}",
                backup_exe.display()
            )),
        };
    }

    Ok(AppliedPortableUpdate {
        target_exe: current_exe.to_path_buf(),
        backup_exe,
    })
}

/// 清理上次升级遗留的 `.bak` 旧版本备份文件（在下次启动时 best-effort 执行）。
pub fn cleanup_stale_update_backup(current_exe: &Path) {
    let backup = backup_path_for(current_exe);
    if backup.exists() {
        let _ = fs::remove_file(&backup);
    }
}

fn backup_path_for(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn make_test_keypair_and_minisign(
        key_id: [u8; 8],
        payload: &[u8],
        prehashed: bool,
        trusted_comment: &str,
    ) -> (String, String) {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();

        let mut pub_raw = Vec::with_capacity(42);
        pub_raw.extend_from_slice(b"RW");
        pub_raw.extend_from_slice(&key_id);
        pub_raw.extend_from_slice(kp.public_key().as_ref());
        let pub_b64 = base64::engine::general_purpose::STANDARD.encode(&pub_raw);
        let pub_text = format!(
            "untrusted comment: minisign public key: {:016X}\n{}\n",
            u64::from_le_bytes(key_id),
            pub_b64
        );
        let pub_wrapped = base64::engine::general_purpose::STANDARD.encode(pub_text.as_bytes());

        let sig_bytes = if prehashed {
            let digest = blake2b_512(payload);
            kp.sign(&digest)
        } else {
            kp.sign(payload)
        };
        let mut sig_raw = Vec::with_capacity(74);
        sig_raw.extend_from_slice(if prehashed { b"ED" } else { b"Ed" });
        sig_raw.extend_from_slice(&key_id);
        sig_raw.extend_from_slice(sig_bytes.as_ref());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(&sig_raw);

        let mut global_msg = Vec::new();
        global_msg.extend_from_slice(sig_bytes.as_ref());
        global_msg.extend_from_slice(trusted_comment.as_bytes());
        let global_sig = kp.sign(&global_msg);
        let global_b64 = base64::engine::general_purpose::STANDARD.encode(global_sig.as_ref());

        let sig_text = format!(
            "untrusted comment: signature from neoserial gpui test\n{sig_b64}\ntrusted comment: {trusted_comment}\n{global_b64}\n"
        );
        let sig_wrapped = base64::engine::general_purpose::STANDARD.encode(sig_text.as_bytes());
        (pub_wrapped, sig_wrapped)
    }

    #[test]
    fn blake2b_512_matches_rfc7693_vectors() {
        let hex =
            |bytes: [u8; 64]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
        assert_eq!(
            hex(blake2b_512(b"")),
            "786a02f742015903c6c6fd852552d272912f4740e15847618a86e217f71f5419d25e1031afee585313896444934eb04b903a685b1448b755d56f701afe9be2ce"
        );
        assert_eq!(
            hex(blake2b_512(b"abc")),
            "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923"
        );
        // 多块输入测试（> 128 字节），校验非末块压缩路径与计数累加
        let multi = vec![b'a'; 300];
        let d1 = blake2b_512(&multi);
        let mut multi2 = multi.clone();
        multi2[299] = b'b';
        let d2 = blake2b_512(&multi2);
        assert_ne!(d1, d2);
    }

    #[test]
    fn parses_real_tauri_style_minisign_pubkey() {
        // 来自 src-tauri/tauri.conf.json 的真实 minisign 公钥格式（仅用于解析兼容校验）
        let raw = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDlEQkUwNjRDQkEyQTUwM0QKUldROVVDcTZUQWErbmRJdjZxcEhQV2orbHRadVkwSTVqMnlUV3d6Y1lGZExDMU9xS2JBKzNXWVkK";
        let pk = MinisignPublicKey::parse(raw).expect("应能解析标准 base64 minisign 公钥");
        assert_eq!(u64::from_le_bytes(pk.key_id), 0x9DBE_064C_BA2A_503D);
    }

    #[test]
    fn minisign_verifies_both_legacy_and_prehashed_and_rejects_tampering() {
        let payload = b"NeoSerial GPUI release binary payload 0.2.0";
        for prehashed in [false, true] {
            let (pk, sig) = make_test_keypair_and_minisign(
                [1, 2, 3, 4, 5, 6, 7, 8],
                payload,
                prehashed,
                "timestamp:1760000000\tfile:neoserial-gpui.exe",
            );
            let comment =
                verify_minisign_signature(&pk, &sig, payload).expect("合法签名应通过校验");
            assert!(comment.contains("neoserial-gpui.exe"));

            // 篡改载荷字节必须被拒绝
            let mut tampered = payload.to_vec();
            tampered[0] ^= 0xFF;
            assert!(verify_minisign_signature(&pk, &sig, &tampered).is_err());

            // 错误公钥（不同 key_id）必须被拒绝
            let (other_pk, _) = make_test_keypair_and_minisign(
                [9, 9, 9, 9, 9, 9, 9, 9],
                payload,
                prehashed,
                "timestamp:1760000000",
            );
            assert!(verify_minisign_signature(&other_pk, &sig, payload).is_err());
        }
    }

    #[test]
    fn reminder_rules_match_original_ts_contract() {
        let now = 10 * DAY_MS;
        let cached = || UpdaterSettings {
            auto_check: true,
            last_check_at: now,
            checked_version: "0.3.7".into(),
            available_version: "0.3.8".into(),
            release_notes: String::new(),
            ignored_version: String::new(),
            snoozed_version: String::new(),
            snooze_until: 0,
            ..UpdaterSettings::default()
        };

        assert!(UpdaterSettings::default().auto_check);
        assert!(!check_due(&cached(), "0.3.7", now + DAY_MS - 1));
        assert!(check_due(&cached(), "0.3.7", now + DAY_MS));
        let mut disabled = cached();
        disabled.auto_check = false;
        assert!(!check_due(&disabled, "0.3.7", now + DAY_MS));
        assert!(check_due(&cached(), "0.3.8", now));
        assert!(check_due(&cached(), "0.3.7", now - 1));

        assert_eq!(
            notice_version(&cached(), "0.3.7", now).as_deref(),
            Some("0.3.8")
        );
        assert_eq!(notice_version(&disabled, "0.3.7", now), None);

        let mut ignored = cached();
        ignored.ignored_version = "0.3.8".into();
        assert_eq!(notice_version(&ignored, "0.3.7", now), None);

        let mut snoozed = cached();
        snoozed.snoozed_version = "0.3.8".into();
        snoozed.snooze_until = now + 7 * DAY_MS;
        assert_eq!(notice_version(&snoozed, "0.3.7", now), None);
        assert_eq!(
            notice_version(&snoozed, "0.3.7", now + 7 * DAY_MS).as_deref(),
            Some("0.3.8")
        );
        snoozed.available_version = "0.3.9".into();
        assert_eq!(
            notice_version(&snoozed, "0.3.7", now).as_deref(),
            Some("0.3.9")
        );
        assert_eq!(notice_version(&cached(), "0.3.8", now), None);
    }

    #[test]
    fn installed_and_portable_updates_cannot_switch_kinds() {
        let mut manifest: GpuiUpdateManifest = serde_json::from_value(json!({
            "channel": "gpui", "product": "neoserial-gpui", "version": "0.4.0-beta.2",
            "platforms": {
                "windows-x86_64": {
                    "url": "https://dl.neo.loc.cc/NeoSerial-GPUI_0.4.0-beta.2_x64-portable.exe",
                    "kind":"portable_exe", "signature": "portable"
                },
                "windows-x86_64-nsis": {
                    "url": "https://dl.neo.loc.cc/NeoSerial-GPUI_0.4.0-beta.2_x64-setup.exe",
                    "kind":"installer", "signature": "installer"
                }
            }
        }))
        .unwrap();
        let select = |m: &GpuiUpdateManifest, key: &str| {
            validate_manifest_and_select_asset(m, "0.4.0-beta.1", key, false)
        };
        let setup = "windows-x86_64-nsis";
        let legacy = "windows-x86_64";
        assert_eq!(
            select(&manifest, legacy).unwrap().unwrap().kind,
            UpdateAssetKind::PortableExe
        );
        assert_eq!(
            select(&manifest, setup).unwrap().unwrap().kind,
            UpdateAssetKind::Installer
        );
        let installer = manifest.platforms.remove(setup).unwrap();
        assert!(select(&manifest, setup).is_err());
        let portable = manifest.platforms.insert(legacy.into(), installer).unwrap();
        assert!(select(&manifest, legacy).is_err());
        manifest.platforms.insert(setup.into(), portable);
        assert!(select(&manifest, setup).is_err());
        manifest.platforms.get_mut(setup).unwrap().kind = UpdateAssetKind::Installer;
        assert!(select(&manifest, setup).is_err());
        assert!(select(&manifest, "windows-aarch64-nsis").is_err());
    }

    #[test]
    fn rejects_tauri_latest_json_and_wrong_channel_and_downgrade() {
        assert!(validate_endpoint_url(
            "https://github.com/Alzeros/NeoSerial/releases/latest/download/latest.json",
            false
        )
        .is_err());
        assert!(validate_endpoint_url(
            "https://github.com/Alzeros/NeoSerial/releases/latest/download/latest-gpui.json",
            false
        )
        .is_ok());
        assert!(validate_endpoint_url("http://example.com/latest-gpui.json", false).is_err());
        assert!(validate_endpoint_url("http://127.0.0.1:8080/latest-gpui.json", true).is_ok());
        assert_eq!(normalize_custom_source("  ").unwrap(), "");
        assert_eq!(
            normalize_custom_source(" http://192.168.1.10:8080/neoserial/latest-gpui.json ")
                .unwrap(),
            "http://192.168.1.10:8080/neoserial/latest-gpui.json"
        );
        assert_eq!(
            normalize_custom_source("https://updates.example/latest-gpui.json").unwrap(),
            "https://updates.example/latest-gpui.json"
        );
        for bad in [
            "http://",
            "ftp://updates.example/latest-gpui.json",
            "http://user:password@updates.example/latest-gpui.json",
            "http://updates.example/latest.json",
            "https://updates.example/latest.json",
        ] {
            assert!(normalize_custom_source(bad).is_err(), "{bad}");
        }

        let mut platforms = BTreeMap::new();
        platforms.insert(
            "windows-x86_64".into(),
            GpuiUpdateAsset {
                url: "https://dl.neo.loc.cc/gpui/NeoSerial-GPUI_0.2.0_x64-portable.exe".into(),
                signature: "dummy-sig".into(),
                sha256: None,
                filename: None,
                kind: UpdateAssetKind::PortableExe,
            },
        );
        let mut manifest = GpuiUpdateManifest {
            channel: "tauri".into(),
            product: "neoserial".into(),
            version: "0.2.0".into(),
            notes: "test".into(),
            pub_date: String::new(),
            platforms,
        };
        assert!(
            validate_manifest_and_select_asset(&manifest, "0.1.0", "windows-x86_64", false)
                .is_err()
        );

        manifest.channel = "gpui".into();
        manifest.product = "neoserial-gpui".into();
        let select = |m: &GpuiUpdateManifest, current: &str| {
            validate_manifest_and_select_asset(m, current, "windows-x86_64", false)
        };
        let mut invalid = manifest.clone();
        invalid.product.clear();
        assert!(select(&invalid, "0.1.0").is_err());
        invalid = manifest.clone();
        invalid.platforms.get_mut("windows-x86_64").unwrap().url =
            "https://dl.neo.loc.cc/NeoSerial_0.2.0_x64-setup.exe".into();
        assert!(select(&invalid, "0.1.0").is_err());
        invalid = manifest.clone();
        invalid.version = "0.2.0-beta.1".into();
        assert!(select(&invalid, "0.1.0").unwrap().is_none());
        assert!(select(&invalid, "0.2.0-beta.0").is_err()); // 文件名仍为正式版
        assert!(select(&manifest, "0.2.0-rc.1").unwrap().is_some());
        assert!(check_signed_filename("timestamp:1\tfile:old.exe", "new.exe").is_err());
        assert!(check_signed_filename("file:a.exe\tfile:b.exe", "a.exe").is_err());
        // 同版本与降级返回 None
        assert_eq!(
            validate_manifest_and_select_asset(&manifest, "0.2.0", "windows-x86_64", false)
                .unwrap(),
            None
        );
        assert_eq!(
            validate_manifest_and_select_asset(&manifest, "0.3.0", "windows-x86_64", false)
                .unwrap(),
            None
        );
        // 合法升级通过
        let resolved =
            validate_manifest_and_select_asset(&manifest, "0.1.0", "windows-x86_64", false)
                .unwrap()
                .expect("应返回可用升级");
        assert_eq!(resolved.filename, "NeoSerial-GPUI_0.2.0_x64-portable.exe");
        assert_eq!(resolved.version, "0.2.0");

        // 路径穿越与 Tauri 后缀必须被拒绝
        assert!(validate_asset_filename("../evil.exe").is_err());
        assert!(validate_asset_filename("NeoSerial_0.3.13_x64-setup.msi.zip").is_err());
        assert!(validate_asset_filename("neoserial-tauri.exe").is_err());
    }

    #[test]
    fn portable_update_applies_and_rolls_back_on_failure() {
        let dir = std::env::temp_dir().join(format!(
            "neoserial-updater-rollback-{}-{}",
            std::process::id(),
            now_ms()
        ));
        fs::create_dir_all(&dir).unwrap();
        let current = dir.join("neoserial-gpui.exe");
        let staged = dir.join("neoserial-gpui-new.exe");
        fs::write(&current, b"OLD_BINARY_V1").unwrap();
        fs::write(&staged, b"NEW_BINARY_V2").unwrap();

        // 正常升级路径
        let applied = apply_portable_exe_update(&current, &staged).unwrap();
        assert_eq!(fs::read(&current).unwrap(), b"NEW_BINARY_V2");
        assert_eq!(fs::read(&applied.backup_exe).unwrap(), b"OLD_BINARY_V1");
        cleanup_stale_update_backup(&current);
        assert!(!applied.backup_exe.exists());

        // 拒绝非文件目标（不触碰原程序）
        let bad_staged_dir = dir.join("not-a-file");
        fs::create_dir(&bad_staged_dir).unwrap();
        let err = apply_portable_exe_update(&current, &bad_staged_dir).unwrap_err();
        assert!(err.contains("不是常规文件"), "实际错误: {err}");
        assert_eq!(fs::read(&current).unwrap(), b"NEW_BINARY_V2");

        // 模拟备份后落盘失败，验证自动将 .bak 完整回滚回原位
        let staged_v3 = dir.join("neoserial-gpui-v3.exe");
        fs::write(&staged_v3, b"NEW_BINARY_V3").unwrap();
        let err = apply_portable_exe_update_with(&current, &staged_v3, |_src, _dst| {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "simulated disk write failure",
            ))
        })
        .unwrap_err();
        assert!(err.contains("已自动回滚"), "实际错误: {err}");
        assert_eq!(
            fs::read(&current).unwrap(),
            b"NEW_BINARY_V2",
            "失败后必须恢复原程序完好"
        );
        assert!(!backup_path_for(&current).exists(), "回滚后不应残留 .bak");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn reports_missing_update_manifests_and_preserves_other_source_errors() {
        use axum::http::StatusCode;
        use axum::routing::get;
        use axum::Router;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/unavailable.json",
            get(|| async { StatusCode::SERVICE_UNAVAILABLE }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut config = UpdateChannelConfig::for_local_test(format!("{base}/missing.json"), "");
        config.endpoints.push(format!("{base}/other-missing.json"));
        let error = check_gpui_update(&config, "0.4.0").await.unwrap_err();
        assert!(error.contains("各更新源均未找到 GPUI 更新清单"), "{error}");

        let missing = format!("{base}/missing.json");
        let unavailable = format!("{base}/unavailable.json");
        for endpoints in [
            vec![missing.clone(), unavailable.clone()],
            vec![unavailable, missing],
        ] {
            config.endpoints = endpoints;
            let error = check_gpui_update(&config, "0.4.0").await.unwrap_err();
            assert!(error.contains("404"), "{error}");
            assert!(error.contains("503"), "{error}");
        }
        server.abort();
    }

    #[tokio::test]
    async fn installed_client_accepts_only_a_signed_setup_with_matching_filename() {
        use axum::routing::get;
        use axum::Router;

        let bytes = b"MZ GPUI setup fixture";
        let (key, sig) = make_test_keypair_and_minisign(
            [7; 8],
            bytes,
            true,
            "timestamp:1\tfile:NeoSerial-GPUI_0.4.0_x64-setup.exe",
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let manifest = json!({
            "channel": "gpui", "product": "neoserial-gpui", "version": "0.4.0",
            "platforms": {
                "windows-x86_64-nsis": {
                    "kind": "installer",
                    "url": format!("{base}/NeoSerial-GPUI_0.4.0_x64-setup.exe"),
                    "sha256": sha256_hex(bytes), "signature": sig
                }
            }
        });
        let app = Router::new()
            .route(
                "/other-product.json",
                get(|| async {
                    json!({
                        "channel": "classic",
                        "product": "neoserial",
                        "version": "0.4.1",
                        "platforms": {},
                    })
                    .to_string()
                }),
            )
            .route(
                "/latest-gpui.json",
                get(move || async move { manifest.to_string() }),
            )
            .route(
                "/NeoSerial-GPUI_0.4.0_x64-setup.exe",
                get(move || async move { bytes.as_slice() }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut config =
            UpdateChannelConfig::for_local_test(format!("{base}/latest-gpui.json"), key);
        config
            .endpoints
            .insert(0, format!("{base}/other-product.json"));
        config.endpoints.insert(0, format!("{base}/missing.json"));
        config.target_key = "windows-x86_64-nsis".into();
        let mut setup = check_gpui_update(&config, "0.4.0-rc.1")
            .await
            .unwrap()
            .unwrap();
        let dir =
            std::env::temp_dir().join(format!("neo-setup-{}-{}", std::process::id(), now_ms()));
        let verified = download_and_verify_update(&config, &setup, &dir, |_| {})
            .await
            .unwrap();
        assert_eq!(verified.kind, UpdateAssetKind::Installer);
        assert_eq!(fs::read(&verified.path).unwrap(), bytes);
        // 同一有效签名不得用于另一种分发方式。模拟清单把安装包重命名为便携包。
        config.target_key = "windows-x86_64".into();
        assert!(download_and_verify_update(&config, &setup, &dir, |_| {})
            .await
            .is_err());
        setup.target = config.target_key.clone();
        setup.kind = UpdateAssetKind::PortableExe;
        setup.filename = setup.kind.filename(&setup.version);
        let error = download_and_verify_update(&config, &setup, &dir, |_| {})
            .await
            .unwrap_err();
        assert!(error.contains("签名中的文件名"), "{error}");
        assert!(!dir.join(setup.filename).exists());
        server.abort();
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn end_to_end_local_http_check_download_verify_and_tamper_reject() {
        use axum::routing::get;
        use axum::Router;

        let payload = b"MZ-FAKE-GPUI-BINARY-V0.2.0-VERIFIED".to_vec();
        let payload_sha = sha256_hex(&payload);
        let (pubkey, signature) = make_test_keypair_and_minisign(
            [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88],
            &payload,
            true,
            "timestamp:1760000001\tfile:NeoSerial-GPUI_0.2.0_x64-portable.exe",
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let target = current_target_key();

        let good_manifest = json!({
            "channel": "gpui",
            "product": "neoserial-gpui",
            "version": "0.2.0",
            "notes": "- 修复托盘唤醒\n- 新增诊断导出",
            "pub_date": "2026-12-20T00:00:00Z",
            "platforms": {
                target.clone(): {
                    "url": format!("http://127.0.0.1:{port}/download/NeoSerial-GPUI_0.2.0_x64-portable.exe"),
                    "signature": signature,
                    "sha256": payload_sha,
                    "kind": "portable_exe"
                }
            }
        });
        let tampered_manifest = json!({
            "channel": "gpui",
            "product": "neoserial-gpui",
            "version": "0.2.1",
            "notes": "tampered",
            "platforms": {
                target.clone(): {
                    "url": format!("http://127.0.0.1:{port}/download/NeoSerial-GPUI_0.2.1_x64-portable.exe"),
                    "signature": signature,
                    "kind": "portable_exe"
                }
            }
        });

        let payload_good = payload.clone();
        let mut payload_bad = payload.clone();
        payload_bad[0] ^= 0xAA;

        let app = Router::new()
            .route(
                "/latest-gpui.json",
                get(move || {
                    let m = good_manifest.to_string();
                    async move { m }
                }),
            )
            .route(
                "/tampered-gpui.json",
                get(move || {
                    let m = tampered_manifest.to_string();
                    async move { m }
                }),
            )
            .route(
                "/download/NeoSerial-GPUI_0.2.0_x64-portable.exe",
                get(move || {
                    let b = payload_good.clone();
                    async move { b }
                }),
            )
            .route(
                "/download/NeoSerial-GPUI_0.2.1_x64-portable.exe",
                get(move || {
                    let b = payload_bad.clone();
                    async move { b }
                }),
            );

        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let staging = std::env::temp_dir().join(format!(
            "neoserial-updater-e2e-{}-{}",
            std::process::id(),
            now_ms()
        ));

        // 1. 合法签名链路：检查 → 下载 → 验签通过
        let cfg = UpdateChannelConfig::for_local_test(
            format!("http://127.0.0.1:{port}/latest-gpui.json"),
            &pubkey,
        );
        let update = check_gpui_update(&cfg, "0.1.0")
            .await
            .unwrap()
            .expect("应检测到 0.2.0");
        let mut progress_events = 0usize;
        let verified = download_and_verify_update(&cfg, &update, &staging, |_| {
            progress_events += 1;
        })
        .await
        .unwrap();
        assert!(progress_events >= 2);
        assert_eq!(fs::read(&verified.path).unwrap(), payload);
        assert!(verified
            .trusted_comment
            .contains("NeoSerial-GPUI_0.2.0_x64-portable.exe"));

        // 2. 篡改二进制链路：签名校验失败且不残留 .part / .exe
        let bad_cfg = UpdateChannelConfig::for_local_test(
            format!("http://127.0.0.1:{port}/tampered-gpui.json"),
            &pubkey,
        );
        let bad_update = check_gpui_update(&bad_cfg, "0.1.0").await.unwrap().unwrap();
        let err = download_and_verify_update(&bad_cfg, &bad_update, &staging, |_| {})
            .await
            .unwrap_err();
        assert!(err.contains("签名校验失败"), "实际错误: {err}");
        assert!(!staging
            .join("NeoSerial-GPUI_0.2.1_x64-portable.exe")
            .exists());
        assert!(!staging
            .join("NeoSerial-GPUI_0.2.1_x64-portable.exe.part")
            .exists());

        server.abort();
        let _ = fs::remove_dir_all(&staging);
    }

    #[tokio::test]
    async fn custom_http_source_verifies_signature_and_keeps_fallback_https_only() {
        use axum::http::StatusCode;
        use axum::routing::get;
        use axum::Router;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let payload = b"MZ-GPUI-INTRANET-SETUP-0.4.1".to_vec();
        let payload_sha = sha256_hex(&payload);
        let (pubkey, signature) = make_test_keypair_and_minisign(
            [0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98],
            &payload,
            true,
            "timestamp:1760000002\tfile:NeoSerial-GPUI_0.4.1_x64-setup.exe",
        );

        let manifest_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let manifest_port = manifest_listener.local_addr().unwrap().port();
        // 单独起第二个端口模拟内网“清单与安装包分机托管”。
        let asset_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let asset_port = asset_listener.local_addr().unwrap().port();

        let good_manifest = json!({
            "channel": "gpui",
            "product": "neoserial-gpui",
            "version": "0.4.1",
            "notes": "intranet mirror",
            "platforms": {
                "windows-x86_64-nsis": {
                    "url": format!("http://127.0.0.1:{asset_port}/files/NeoSerial-GPUI_0.4.1_x64-setup.exe"),
                    "signature": signature,
                    "sha256": payload_sha,
                    "kind": "installer"
                }
            }
        });
        let tampered_manifest = json!({
            "channel": "gpui",
            "product": "neoserial-gpui",
            "version": "0.4.2",
            "platforms": {
                "windows-x86_64-nsis": {
                    "url": format!("http://127.0.0.1:{asset_port}/files/NeoSerial-GPUI_0.4.2_x64-setup.exe"),
                    "signature": signature,
                    "kind": "installer"
                }
            }
        });
        let fallback_hits = Arc::new(AtomicUsize::new(0));
        let fallback_hits_srv = Arc::clone(&fallback_hits);
        let manifest_app = Router::new()
            .route(
                "/latest-gpui.json",
                get(move || {
                    let body = good_manifest.to_string();
                    async move { body }
                }),
            )
            .route(
                "/tampered-gpui.json",
                get(move || {
                    let body = tampered_manifest.to_string();
                    async move { body }
                }),
            )
            .route(
                "/missing-gpui.json",
                get(|| async { StatusCode::NOT_FOUND }),
            )
            .route(
                "/untrusted-fallback-gpui.json",
                get(move || {
                    fallback_hits_srv.fetch_add(1, Ordering::SeqCst);
                    async { StatusCode::OK }
                }),
            );
        let payload_good = payload.clone();
        let mut payload_bad = payload.clone();
        payload_bad[0] ^= 0x55;
        let asset_app = Router::new()
            .route(
                "/files/NeoSerial-GPUI_0.4.1_x64-setup.exe",
                get(move || {
                    let bytes = payload_good.clone();
                    async move { bytes }
                }),
            )
            .route(
                "/files/NeoSerial-GPUI_0.4.2_x64-setup.exe",
                get(move || {
                    let bytes = payload_bad.clone();
                    async move { bytes }
                }),
            );
        let manifest_srv = tokio::spawn(async move {
            let _ = axum::serve(manifest_listener, manifest_app).await;
        });
        let asset_srv = tokio::spawn(async move {
            let _ = axum::serve(asset_listener, asset_app).await;
        });

        let staging = std::env::temp_dir().join(format!(
            "neoserial-updater-custom-http-{}-{}",
            std::process::id(),
            now_ms()
        ));

        // 1. 正式通道（allow_loopback_http=false）配置自定义 HTTP 源可拉取、下载并验签
        let custom_url = format!("http://127.0.0.1:{manifest_port}/latest-gpui.json");
        let mut cfg = UpdateChannelConfig::default_gpui();
        assert!(!cfg.allow_loopback_http);
        cfg.pubkey = pubkey.clone();
        cfg.target_key = "windows-x86_64-nsis".into();
        let settings = UpdaterSettings {
            applied_source_url: custom_url.clone(),
            ..Default::default()
        };
        cfg.use_saved_source(&settings);
        assert_eq!(cfg.custom_http_source.as_deref(), Some(custom_url.as_str()));
        assert_eq!(cfg.endpoints[0], custom_url);

        let update = check_gpui_update(&cfg, "0.4.0")
            .await
            .unwrap()
            .expect("自定义 HTTP 源应检测到 0.4.1");
        assert!(update.from_custom_http);
        let verified = download_and_verify_update(&cfg, &update, &staging, |_| {})
            .await
            .unwrap();
        assert_eq!(fs::read(&verified.path).unwrap(), payload);

        // 2. 非自定义源（例如手动传入或回退源）绝不允许使用 HTTP，也不会发起请求
        let mut fallback_cfg = UpdateChannelConfig::default_gpui();
        fallback_cfg.pubkey = pubkey.clone();
        fallback_cfg.target_key = "windows-x86_64-nsis".into();
        let missing_custom = format!("http://127.0.0.1:{manifest_port}/missing-gpui.json");
        fallback_cfg.use_saved_source(&UpdaterSettings {
            applied_source_url: missing_custom,
            ..Default::default()
        });
        fallback_cfg.endpoints.truncate(1);
        fallback_cfg.endpoints.push(format!(
            "http://127.0.0.1:{manifest_port}/untrusted-fallback-gpui.json"
        ));
        let err = check_gpui_update(&fallback_cfg, "0.4.0").await.unwrap_err();
        assert!(err.contains("仅允许 HTTPS"), "实际错误: {err}");
        assert_eq!(fallback_hits.load(Ordering::SeqCst), 0);

        // 3. 非自定义来源的更新对象即使指向 HTTP，也不能借用 custom_http_source 下载
        let mut forged = update.clone();
        forged.from_custom_http = false;
        let err = download_and_verify_update(&cfg, &forged, &staging, |_| {})
            .await
            .unwrap_err();
        assert!(err.contains("仅允许 HTTPS"), "实际错误: {err}");

        // 4. 自定义 HTTP 源下篡改包体仍被 Minisign 签名校验拒绝
        let tampered_url = format!("http://127.0.0.1:{manifest_port}/tampered-gpui.json");
        let mut tampered_cfg = UpdateChannelConfig::default_gpui();
        tampered_cfg.pubkey = pubkey;
        tampered_cfg.target_key = "windows-x86_64-nsis".into();
        tampered_cfg.use_saved_source(&UpdaterSettings {
            applied_source_url: tampered_url,
            ..Default::default()
        });
        let tampered_update = check_gpui_update(&tampered_cfg, "0.4.0")
            .await
            .unwrap()
            .unwrap();
        let err = download_and_verify_update(&tampered_cfg, &tampered_update, &staging, |_| {})
            .await
            .unwrap_err();
        assert!(err.contains("签名校验失败"), "实际错误: {err}");
        assert!(!staging.join("NeoSerial-GPUI_0.4.2_x64-setup.exe").exists());
        assert!(!staging
            .join("NeoSerial-GPUI_0.4.2_x64-setup.exe.part")
            .exists());

        // 5. 清空自定义源后恢复纯 HTTPS
        cfg.use_saved_source(&UpdaterSettings::default());
        assert!(cfg.custom_http_source.is_none());

        manifest_srv.abort();
        asset_srv.abort();
        let _ = fs::remove_dir_all(&staging);
    }
}
