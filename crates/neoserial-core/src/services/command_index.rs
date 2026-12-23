//! 知识库"手册指令索引"接入:拉取 + 本地缓存刷新;以及输入框发送历史的持久化命令。
//! 接口:GET {base}/api/v1/commands/documents(手册列表)、
//!       GET {base}/api/v1/commands?document_id=&page=&page_size=(某手册指令,分页)。
//! 鉴权头 X-API-Key;有 rpm 限流与日配额,所以按手册拉全量缓存,不逐字调用。
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::config::command_index::{
    merge_fetched, CommandIndexCache, ManualCommand, ManualDocument,
};
use crate::config::settings::CommandIndexSettings;
use crate::events::GlobalEvent;
use crate::state::AppCore;

struct RefreshGuard {
    core: Arc<AppCore>,
}
impl Drop for RefreshGuard {
    fn drop(&mut self) {
        self.core.kb_refreshing.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone, Serialize)]
pub struct RefreshResult {
    /// 有指令索引(cmd_status=done)的手册数
    pub doc_count: usize,
    pub cmd_count: usize,
    pub fetched_at: String,
    /// 拉失败、沿用旧缓存的手册标题
    pub failed: Vec<String>,
    /// 本次实际重拉的手册数(增量:updated_at 与条数都没变的直接沿用缓存)
    pub refreshed: usize,
    /// 因无变化而跳过的手册数
    pub skipped: usize,
}

/// 单本手册刷新的结果。
#[derive(Clone, Serialize)]
pub struct RefreshDocResult {
    /// 手册标题(以刷新后的手册列表为准)
    pub title: String,
    /// 本次拉到的指令条数;手册尚未提取完成时为 0
    pub cmd_count: usize,
    /// 刷新后的 cmd_status,前端据此提示"提取中"等
    pub cmd_status: String,
}

#[derive(Deserialize)]
struct CommandListOut {
    total: i64,
    items: Vec<ManualCommand>,
}

#[derive(Clone, Serialize)]
pub struct SendHistoryChanged {
    pub items: Vec<String>,
}

/// 接口错误码 → 中文原因(见接口文档"错误码"一节)。
pub fn map_http_error(status: u16) -> String {
    match status {
        401 => "API Key 无效".into(),
        403 => "应用已禁用".into(),
        404 => "接口不存在,请检查服务器地址".into(),
        429 => "触发限流,请稍后再试".into(),
        503 => "知识库对外 API 已关闭".into(),
        s => format!("HTTP {}", s),
    }
}

/// 去首尾空白与末尾 /,拼路径时统一用 `{base}/api/v1/...`。
pub fn normalize_base_url(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_string()
}

/// reqwest::Error 的 Display 不带 source 链,"error sending request" 看不出是拒绝连接还是超时。
/// 这里把底层原因串上;超时单独说,用户最常撞的就是地址/端口填错和不在内网。
fn describe_reqwest_error(prefix: &str, e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return format!("{}: 连接知识库超时(15s),检查地址、端口与内网连接", prefix);
    }
    let mut msg = format!("{}: {}", prefix, e);
    let mut src = std::error::Error::source(e);
    while let Some(s) = src {
        msg.push_str(" ← ");
        msg.push_str(&s.to_string());
        src = s.source();
    }
    msg
}

/// 单页条数上限(接口允许 1–200)。
const PAGE_SIZE: usize = 200;
/// 翻页安全上限:一本手册最多 50 页 × 200 条,超出视为接口异常停止。
const MAX_PAGES: usize = 50;

/// GET 并解析 JSON。429 按 Retry-After(缺省 2s,上限 10s)等一次再试;其他非 2xx 映射为中文错误。
async fn get_json<T: DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
) -> Result<T, String> {
    let mut retried = false;
    loop {
        let resp = client
            .get(url)
            .header("X-API-Key", api_key)
            .send()
            .await
            .map_err(|e| describe_reqwest_error("无法连接服务器", &e))?;
        let status = resp.status();
        if status.as_u16() == 429 && !retried {
            let wait = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(2)
                .min(10);
            tokio::time::sleep(Duration::from_secs(wait)).await;
            retried = true;
            continue;
        }
        if !status.is_success() {
            return Err(map_http_error(status.as_u16()));
        }
        return resp
            .json::<T>()
            .await
            .map_err(|e| describe_reqwest_error("响应解析失败", &e));
    }
}

/// 拉一本手册的全部指令:page_size=200 翻页到 total 或空页。
async fn fetch_all_commands(
    client: &reqwest::Client,
    base: &str,
    api_key: &str,
    document_id: i64,
) -> Result<Vec<ManualCommand>, String> {
    let mut items = Vec::new();
    let mut complete = false;
    for page in 1..=MAX_PAGES {
        let url = format!(
            "{}/api/v1/commands?document_id={}&page={}&page_size={}",
            base, document_id, page, PAGE_SIZE
        );
        let out: CommandListOut = get_json(client, &url, api_key).await?;
        let got = out.items.len();
        items.extend(out.items);
        if got == 0 || items.len() as i64 >= out.total {
            complete = true;
            break;
        }
    }
    if !complete {
        log::warn!(
            "手册 {} 指令超过 {} 页 × {} 条上限,已截断",
            document_id,
            MAX_PAGES,
            PAGE_SIZE
        );
    }
    Ok(items)
}

/// reqwest 以 updater 插件传递带入的 rustls-no-provider 特性编译,建 Client 前必须已装
/// 全局 rustls crypto provider,否则 Client::build() panic(纯 http 也一样,检查在建 Client 时)。
/// 用与 updater 插件相同的 ring provider:装过(updater 先跑过检查更新)就跳过,失败也不拦
/// (极小概率的并发安装竞争,输家下次 get_default 能拿到赢家装的)。
fn ensure_crypto_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

/// 定这次请求实际用的地址与 Key。
///
/// 参数非空 = 设置页编辑框里的当前值(保留"填完还没点应用就先测一下/先刷一下"这个交互;
/// 那个值本来就是用户刚在这个 webview 里敲进去的,不构成新的暴露面)。
/// 参数为空 = 用生效值:地址取已保存的、否则编译期内置;Key 取 DPAPI 凭据、否则编译期内置。
/// Key 永远不从 Settings 里取——它不在那个结构里,见 config/secret.rs。
fn resolve_credentials(core: &AppCore, base_url: &str, api_key: &str) -> (String, String) {
    let base = if base_url.trim().is_empty() {
        core.settings
            .lock()
            .ok()
            .map(|g| g.command_index.effective_base_url())
            .unwrap_or_default()
    } else {
        base_url.trim().to_string()
    };
    let key = if api_key.trim().is_empty() {
        core.shared
            .as_ref()
            .map(|db| db.key_for(&base))
            .unwrap_or_else(|| {
                crate::config::secret::effective_api_key_at(&core.paths.credential_file())
            })
    } else {
        api_key.trim().to_string()
    };
    (base, key)
}

/// 校验地址/Key 并建 HTTP 客户端。刷新与单本刷新共用。
fn prepare(base_url: &str, api_key: &str) -> Result<(String, String, reqwest::Client), String> {
    let base = normalize_base_url(base_url);
    let key = api_key.trim().to_string();
    if base.is_empty() || key.is_empty() {
        return Err("请先填写知识库地址和 API Key".into());
    }
    ensure_crypto_provider();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {}", e))?;
    Ok((base, key, client))
}

async fn fetch_documents(
    client: &reqwest::Client,
    base: &str,
    key: &str,
) -> Result<Vec<ManualDocument>, String> {
    get_json(client, &format!("{}/api/v1/commands/documents", base), key).await
}

async fn load_cache(cache_path: PathBuf) -> Result<CommandIndexCache, String> {
    tokio::task::spawn_blocking(move || CommandIndexCache::load_from(&cache_path))
        .await
        .map_err(|e| format!("读取旧缓存任务执行异常: {}", e))
}

/// 一次刷新的统计:实际重拉了几本、跳过几本、失败哪几本。
pub struct RefreshStats {
    pub refreshed: usize,
    pub skipped: usize,
    pub failed_titles: Vec<String>,
}

/// 刷新主流程(不落盘、不广播):手册列表 → 拉有变化的手册的指令 → 与旧缓存合并。
/// **增量**:`updated_at` 与缓存里一致、且缓存条数与列表报的 `cmd_count` 相等的手册直接沿用
/// 缓存,不重拉(见 [`reusable_doc_ids`])。接口有 rpm 限流与日配额,而多数时候只有一两本变过。
/// 单本失败不中断,记进 failed 并沿用旧缓存;手册列表本身失败整体返错。
/// 拉取不按 disabled_doc_ids 跳过(那是前端显示层过滤,跳过的也必须进 keep_old 否则等于清空)。
/// 调用方若要把返回的缓存 save() 落盘,必须先拿到 REFRESHING(见 command_index_refresh),
/// 否则破坏 save_to 的单写入者前提。
pub async fn refresh_impl(
    cache_path: PathBuf,
    base_url: &str,
    api_key: &str,
) -> Result<(CommandIndexCache, RefreshStats), String> {
    let (base, key, client) = prepare(base_url, api_key)?;
    let docs = fetch_documents(&client, &base, &key).await?;
    let old = load_cache(cache_path).await?;

    // 无变化的手册沿用缓存;非 done 的也进 keep_old(它们本就没有指令可拉,但不能被当成"清空")
    let reusable = crate::config::command_index::reusable_doc_ids(&docs, &old, &base);
    let mut keep_old_ids: Vec<i64> = docs
        .iter()
        .filter(|d| d.cmd_status != "done" || reusable.contains(&d.id))
        .map(|d| d.id)
        .collect();
    let mut fetched: HashMap<i64, Vec<ManualCommand>> = HashMap::new();
    let mut failed_titles = Vec::new();
    for d in docs
        .iter()
        .filter(|d| d.cmd_status == "done" && !reusable.contains(&d.id))
    {
        match fetch_all_commands(&client, &base, &key, d.id).await {
            Ok(items) => {
                fetched.insert(d.id, items);
            }
            Err(e) => {
                log::warn!("拉取手册 {}({}) 指令失败: {}", d.title, d.id, e);
                keep_old_ids.push(d.id);
                failed_titles.push(d.title.clone());
            }
        }
    }
    let stats = RefreshStats {
        refreshed: fetched.len(),
        skipped: reusable.len(),
        failed_titles,
    };
    let cache = merge_fetched(
        docs,
        fetched,
        &keep_old_ids,
        &old,
        &base,
        Some(chrono::Local::now().to_rfc3339()),
    );
    Ok((cache, stats))
}

/// 单本手册刷新(不落盘、不广播):手册列表 → 只拉这一本的指令 → 其余各本沿用缓存。
/// 顺带把手册列表整份换新(1 个请求):否则这本的标题/条数/状态还是旧的,别人新上传的手册
/// 也永远不出现在列表里。`fetched_at` 传旧值不动——它是"上次全量刷新"的语义。
async fn refresh_doc_impl(
    cache_path: PathBuf,
    base_url: &str,
    api_key: &str,
    document_id: i64,
) -> Result<(CommandIndexCache, RefreshDocResult), String> {
    let (base, key, client) = prepare(base_url, api_key)?;
    let docs = fetch_documents(&client, &base, &key).await?;
    let old = load_cache(cache_path).await?;
    let target = docs
        .iter()
        .find(|d| d.id == document_id)
        .ok_or_else(|| {
            format!(
                "手册已不在知识库里(id {}),点\"刷新指令库\"更新列表",
                document_id
            )
        })?
        .clone();

    let mut fetched: HashMap<i64, Vec<ManualCommand>> = HashMap::new();
    if target.cmd_status == "done" {
        let items = fetch_all_commands(&client, &base, &key, document_id).await?;
        fetched.insert(document_id, items);
    }
    // 除本次拉到的那本之外全部沿用缓存(漏了就等于清空,见 merge_fetched)
    let keep_old_ids: Vec<i64> = docs
        .iter()
        .map(|d| d.id)
        .filter(|id| !fetched.contains_key(id))
        .collect();
    let result = RefreshDocResult {
        title: target.title.clone(),
        cmd_count: fetched.get(&document_id).map(|v| v.len()).unwrap_or(0),
        cmd_status: target.cmd_status.clone(),
    };
    let cache = merge_fetched(
        docs,
        fetched,
        &keep_old_ids,
        &old,
        &base,
        old.fetched_at.clone(),
    );
    Ok((cache, result))
}

pub async fn command_index_refresh(
    core: Arc<AppCore>,
    base_url: String,
    api_key: String,
) -> Result<RefreshResult, String> {
    if core.kb_refreshing.swap(true, Ordering::SeqCst) {
        return Err("正在刷新,请稍候".into());
    }
    let _guard = RefreshGuard {
        core: Arc::clone(&core),
    };
    let (base_url, api_key) = resolve_credentials(&core, &base_url, &api_key);
    let cache_path = core.paths.command_index_file();
    let (cache, stats) = refresh_impl(cache_path, &base_url, &api_key).await?;
    let doc_count = cache
        .documents
        .iter()
        .filter(|d| d.cmd_status == "done")
        .count();
    let cmd_count = cache.commands.len();
    let fetched_at = cache.fetched_at.clone().unwrap_or_default();
    save_and_broadcast(&core, cache).await?;
    Ok(RefreshResult {
        doc_count,
        cmd_count,
        fetched_at,
        failed: stats.failed_titles,
        refreshed: stats.refreshed,
        skipped: stats.skipped,
    })
}

pub async fn command_index_refresh_doc(
    core: Arc<AppCore>,
    base_url: String,
    api_key: String,
    document_id: i64,
) -> Result<RefreshDocResult, String> {
    if core.kb_refreshing.swap(true, Ordering::SeqCst) {
        return Err("正在刷新,请稍候".into());
    }
    let _guard = RefreshGuard {
        core: Arc::clone(&core),
    };
    let (base_url, api_key) = resolve_credentials(&core, &base_url, &api_key);
    let cache_path = core.paths.command_index_file();
    let (cache, result) = refresh_doc_impl(cache_path, &base_url, &api_key, document_id).await?;
    save_and_broadcast(&core, cache).await?;
    Ok(result)
}

async fn save_and_broadcast(core: &AppCore, cache: CommandIndexCache) -> Result<(), String> {
    let cache_path = core.paths.command_index_file();
    tokio::task::spawn_blocking(move || cache.save_to(&cache_path))
        .await
        .map_err(|e| format!("写缓存任务执行异常: {}", e))?
        .map_err(|e| format!("写入缓存失败: {}", e))?;
    core.emit_global(GlobalEvent::CommandIndexChanged);
    Ok(())
}

pub async fn command_index_load(core: Arc<AppCore>) -> Result<CommandIndexCache, String> {
    let cache_path = core.paths.command_index_file();
    tokio::task::spawn_blocking(move || CommandIndexCache::load_from(&cache_path))
        .await
        .map_err(|e| format!("读取缓存任务执行异常: {}", e))
}

pub async fn command_index_test_connection(
    core: Arc<AppCore>,
    base_url: String,
    api_key: String,
) -> Result<String, String> {
    ensure_crypto_provider();
    let (base_url, api_key) = resolve_credentials(&core, &base_url, &api_key);
    let base = normalize_base_url(&base_url);
    let key = api_key.trim().to_string();
    if base.is_empty() || key.is_empty() {
        return Err("请先填写地址和 API Key".into());
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {}", e))?;
    let docs: Vec<ManualDocument> = get_json(
        &client,
        &format!("{}/api/v1/commands/documents", base),
        &key,
    )
    .await?;
    Ok(format!("连通正常 · {} 本手册", docs.len()))
}

pub fn should_auto_refresh(cfg: &CommandIndexSettings, base_url: &str, api_key: &str) -> bool {
    cfg.suggest_enabled
        && cfg.auto_refresh
        && !base_url.trim().is_empty()
        && !api_key.trim().is_empty()
}

pub fn spawn_auto_refresh(core: Arc<AppCore>, cfg: &CommandIndexSettings) {
    let base_url = cfg.effective_base_url();
    let api_key = core
        .shared
        .as_ref()
        .map(|db| db.key_for(&base_url))
        .unwrap_or_else(|| {
            crate::config::secret::effective_api_key_at(&core.paths.credential_file())
        });
    if !should_auto_refresh(cfg, &base_url, &api_key) {
        return;
    }
    let core_task = Arc::clone(&core);
    core.runtime.spawn(async move {
        match command_index_refresh(core_task, base_url, api_key).await {
            Ok(r) => log::info!(
                "启动刷新指令库完成: {} 本手册 {} 条指令, 重拉 {} 本 / 沿用缓存 {} 本, 失败 {} 本",
                r.doc_count,
                r.cmd_count,
                r.refreshed,
                r.skipped,
                r.failed.len()
            ),
            Err(e) => log::warn!("启动刷新指令库失败: {}", e),
        }
    });
}

#[derive(Clone, Debug, Serialize)]
pub struct KbCredentialStatus {
    pub builtin_base_url: bool,
    pub builtin_api_key: bool,
    pub user_key: crate::config::secret::KeyState,
}

pub fn kb_credential_status(core: &AppCore) -> KbCredentialStatus {
    KbCredentialStatus {
        builtin_base_url: !crate::config::settings::builtin_base_url().is_empty(),
        builtin_api_key: crate::config::secret::has_builtin(),
        user_key: core
            .shared
            .as_ref()
            .map(|db| {
                let base = core
                    .settings
                    .lock()
                    .map(|s| s.command_index.effective_base_url())
                    .unwrap_or_default();
                db.key_state(&base)
            })
            .unwrap_or_else(|| crate::config::secret::state_at(&core.paths.credential_file())),
    }
}

pub async fn kb_set_api_key(core: Arc<AppCore>, key: String) -> Result<(), String> {
    if core.shared.is_some() {
        return super::config::commit_dialog(core, serde_json::json!({}), Some(key)).await;
    }
    let cred_path = core.paths.credential_file();
    tokio::task::spawn_blocking(move || crate::config::secret::set_user_key_at(&cred_path, &key))
        .await
        .map_err(|e| format!("写凭据任务执行异常: {}", e))?
}

fn history_limit(core: &AppCore) -> usize {
    core.settings
        .lock()
        .map(|s| s.command_index.history_limit as usize)
        .unwrap_or(crate::config::send_history::SEND_HISTORY_DEFAULT_MAX)
}

fn modify_history(
    state: &AppCore,
    edit: impl FnOnce(&mut crate::config::send_history::SendHistory),
) -> Result<(bool, Vec<String>), String> {
    let mut h = state.send_history.lock().map_err(|e| e.to_string())?;
    let changed = if let Some(db) = &state.shared {
        db.update_history(&mut h, edit)?
    } else {
        let before = h.items().to_vec();
        edit(&mut h);
        let changed = h.items() != before;
        if changed {
            h.save_to(&state.paths.send_history_file())
                .map_err(|e| format!("写入发送历史失败：{e}"))?;
        }
        changed
    };
    Ok((changed, h.items().to_vec()))
}

pub fn enforce_history_limit(core: &AppCore) {
    let limit = history_limit(core);
    match modify_history(core, |h| {
        h.trim_to(limit);
    }) {
        Ok((true, items)) => core.emit_global(GlobalEvent::SendHistoryChanged(items)),
        Err(e) => log::warn!("裁剪发送历史失败：{e}"),
        _ => {}
    }
}

pub async fn send_history_push(core: Arc<AppCore>, text: String) -> Result<Vec<String>, String> {
    let state = core.clone();
    let (changed, items) = tokio::task::spawn_blocking(move || {
        let limit = history_limit(&state);
        modify_history(&state, |h| {
            h.push(&text, limit);
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    if changed {
        core.emit_global(GlobalEvent::SendHistoryChanged(items.clone()));
    }
    Ok(items)
}

pub async fn send_history_remove(core: Arc<AppCore>, text: String) -> Result<Vec<String>, String> {
    let state = core.clone();
    let (changed, items) = tokio::task::spawn_blocking(move || {
        modify_history(&state, |h| {
            h.remove(&text);
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    if changed {
        core.emit_global(GlobalEvent::SendHistoryChanged(items.clone()));
    }
    Ok(items)
}

pub async fn send_history_clear(core: Arc<AppCore>) -> Result<(), String> {
    let state = core.clone();
    let (changed, items) = tokio::task::spawn_blocking(move || {
        modify_history(&state, |h| {
            h.clear();
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    if changed {
        core.emit_global(GlobalEvent::SendHistoryChanged(items.clone()));
    }
    Ok(())
}

pub fn send_history_load(state: &AppCore) -> Result<Vec<String>, String> {
    Ok(state
        .send_history
        .lock()
        .map_err(|e| e.to_string())?
        .items()
        .to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_map_http_error_known_codes() {
        assert_eq!(map_http_error(401), "API Key 无效");
        assert_eq!(map_http_error(403), "应用已禁用");
        assert_eq!(map_http_error(429), "触发限流,请稍后再试");
        assert_eq!(map_http_error(503), "知识库对外 API 已关闭");
        assert_eq!(map_http_error(500), "HTTP 500");
    }

    #[test]
    fn test_normalize_base_url_strips_trailing_slash_and_space() {
        assert_eq!(
            normalize_base_url(" http://127.0.0.1:8200/ "),
            "http://127.0.0.1:8200"
        );
        assert_eq!(normalize_base_url("http://h:8200//"), "http://h:8200");
        assert_eq!(normalize_base_url("   "), "");
    }

    /// rustls-no-provider 特性下,没装全局 crypto provider 时建 Client 直接 panic
    /// (线上踩过:设置页刷新指令库按钮永远"刷新中…")。装了必须能建出来。
    #[test]
    fn test_client_builds_after_crypto_provider_installed() {
        ensure_crypto_provider();
        reqwest::Client::builder()
            .build()
            .expect("装了 provider 后建 Client 不应失败");
    }

    /// 四个条件缺一不可,尤其是 suggest_enabled:扩展关掉后启动不该再连知识库。
    #[test]
    fn test_should_auto_refresh_requires_every_condition() {
        let on = CommandIndexSettings {
            suggest_enabled: true,
            auto_refresh: true,
            ..Default::default()
        };
        assert!(should_auto_refresh(&on, "http://kb", "k"));
        assert!(!should_auto_refresh(&on, "  ", "k"), "地址空不刷");
        assert!(!should_auto_refresh(&on, "http://kb", " "), "Key 空不刷");

        let suggest_off = CommandIndexSettings {
            suggest_enabled: false,
            ..on.clone()
        };
        assert!(
            !should_auto_refresh(&suggest_off, "http://kb", "k"),
            "联想关掉不刷"
        );

        let auto_off = CommandIndexSettings {
            auto_refresh: false,
            ..on.clone()
        };
        assert!(
            !should_auto_refresh(&auto_off, "http://kb", "k"),
            "自动刷新关掉不刷"
        );
    }

    /// 接口 { total, items[] } 形态(items 带 created_at、page_no 有值)能解析。
    #[test]
    fn test_command_list_out_parses_api_shape() {
        let json = r#"{"total":1,"items":[{"id":1,"document_id":3,"command":"AT+MQTTCFG",
            "name":"配置","syntax":"AT+MQTTCFG=\"<param>\"","parameters":[],"example":"",
            "page_no":7,"summary":"s","created_at":"x"}]}"#;
        let out: CommandListOut = serde_json::from_str(json).unwrap();
        assert_eq!(out.total, 1);
        assert_eq!(out.items[0].page_no, Some(7));
        assert_eq!(out.items[0].command, "AT+MQTTCFG");
    }
}
