//! P02 开发版配置与实例隔离。
//!
//! 开发版(NeoSerial GPUI Dev)与正式版(Tauri NeoSerial)必须:
//! - 数据根目录不同(默认 `%LOCALAPPDATA%\neoserial-gpui-dev`,可显式指定)
//! - MCP 服务/正式注册文件读写关闭(P 阶段禁用)
//! - 自动更新关闭
//! - 自动连接关闭(不碰真实串口)
//! - 单实例标识不同(不与正式版互相唤醒)
//!
//! 正式根保护覆盖旧版 `src-tauri/src/config/mod.rs` 的全部数据目录来源:
//! Roaming 配置根(`%APPDATA%\neoserial`)、Local 缓存根(`%LOCALAPPDATA%\neoserial`)、
//! `NEOSERIAL_DATA_DIR` 自定义根、便携根(exe 旁 `neoserial.portable` 标记)。
//! **未创建的根同样参与比较**(先建后用的场景不能漏)。
//!
//! 路径比较按 Windows 语义:大小写不敏感、折叠 `.`/`..` 点段、剥离 `\\?\`
//! verbatim 前缀;已存在的路径用文件系统真实形态(canonicalize)对照。
//! 开发根与任一正式根相同、或双向嵌套 → 拒绝,不回落写正式位置。
//!
//! 目录解析接受注入参数，文件系统只用于读取元数据。
//! `main` 装配时才读一次环境。

use std::io::ErrorKind;
use std::path::{absolute, Component, Path, PathBuf};

/// 正式版数据目录名(正式根为 `%APPDATA%\neoserial` 与 `%LOCALAPPDATA%\neoserial`)。
const FORMAL_DATA_DIR_NAME: &str = "neoserial";

/// 开发版单实例标识。与正式 Tauri identifier(`com.neoserial.app`)不同,
/// 不会互相唤醒或抢占。
pub const DEV_INSTANCE_ID: &str = "neoserial-gpui-dev";

/// 开发版 Windows Toast 通知 AUMID（与正式版 `com.neoserial.app` 严格隔离）。
pub const DEV_APP_USER_MODEL_ID: &str = "com.neoserial.gpui.dev";

/// 开发配置。
///
/// P02 只承载静态开关与路径;随后续任务逐步承载更多开发态(回放目录、
/// 测量特性开关等)。
#[derive(Debug, Clone)]
pub struct DevProfile {
    /// 开发数据根(绝对路径)。
    pub data_dir: PathBuf,
    /// 单实例标识。
    pub instance_id: &'static str,
    /// 默认禁用 MCP，联调时也只允许使用开发目录中的注册文件。
    pub mcp_enabled: bool,
    /// 隔离联调默认使用临时回环端口；宿主日常运行时可改为使用配置端口（默认 34594）。
    pub mcp_ephemeral_port: bool,
    /// 自动更新。开发版恒 false。
    pub updates_enabled: bool,
    /// 自动连接真实串口。P 阶段恒 false。
    pub auto_connect_enabled: bool,
    /// 是否使用自定义 MCP 注册路径(正式注册文件为
    /// `%APPDATA%\neoserial\mcp-registry.json`,固定不随数据目录)。
    /// P 阶段恒 false:完全不触碰注册文件。
    pub registry_custom_path: bool,
}

/// 需要保护的正式版数据根集合。
///
/// 由 [`Self::discover`] 从三个环境来源推导;`main` 装配时调用一次,
/// 测试直接构造。**未创建的根也保留在清单里**:旧版可能先设置
/// `NEOSERIAL_DATA_DIR` 再让旧工程创建目录,开发版不得因为"现在还不存在"
/// 就放行同一路径。
#[derive(Debug, Clone, Default)]
pub struct FormalRoots {
    roots: Vec<PathBuf>,
}

impl FormalRoots {
    /// 从环境来源推导完整正式根清单。
    ///
    /// 参数与来源的对应(与旧版 `resolve_dirs` 一致):
    /// - `appdata`: Roaming 根 → `<appdata>\neoserial`
    /// - `local`: Local 缓存根 → `<local>\neoserial`
    /// - `neoserial_data_dir`: 自定义根(整根都是正式数据)
    ///
    /// 空串按未设置处理。旧版缺少 APPDATA 时以当前工作目录为基准。
    /// 缺少 LOCALAPPDATA 时旧版缓存回退到已受保护的配置目录。
    pub fn discover(
        appdata: Option<String>,
        local: Option<String>,
        neoserial_data_dir: Option<String>,
    ) -> Self {
        let config = clean_env(appdata.as_deref()).unwrap_or_else(|| PathBuf::from("."));
        let mut roots = vec![config.join(FORMAL_DATA_DIR_NAME)];
        if let Some(dir) = clean_env(local.as_deref()) {
            roots.push(dir.join(FORMAL_DATA_DIR_NAME));
        }
        if let Some(custom) = clean_env(neoserial_data_dir.as_deref()) {
            roots.push(custom);
        }
        Self { roots }
    }

    /// 追加一个正式根(便携根等运行期才能确定的来源)。
    pub fn add(&mut self, root: PathBuf) {
        self.roots.push(root);
    }

    /// 保护清单的只读视图。
    pub fn iter(&self) -> impl Iterator<Item = &Path> {
        self.roots.iter().map(|p| p.as_path())
    }
}

/// 环境字符串清洗:None/空白 → None,其余转 PathBuf。
fn clean_env(value: Option<&str>) -> Option<PathBuf> {
    let v = value?.trim();
    if v.is_empty() {
        return None;
    }
    Some(PathBuf::from(v))
}

impl DevProfile {
    /// 显式路径和默认路径共用校验。所有检查在 main 创建目录前完成。
    pub fn new_checked(root: &str, formal_roots: &[String]) -> Result<Self, String> {
        Self::checked(
            PathBuf::from(root.trim()),
            formal_roots.iter().map(Path::new),
        )
    }

    fn checked<'a>(
        root: PathBuf,
        formal_roots: impl Iterator<Item = &'a Path>,
    ) -> Result<Self, String> {
        if !root.is_absolute() {
            return Err(format!("开发数据根必须是绝对路径: {}", root.display()));
        }
        let path = absolute_path(&root)?;
        let name = path.file_name().ok_or("开发数据根必须是完整目录")?;
        if name.eq_ignore_ascii_case(FORMAL_DATA_DIR_NAME) {
            return Err(format!("开发数据根目录名与正式版冲突: {}", path.display()));
        }
        check_isolation(&path, formal_roots)?;
        Ok(Self::from_validated_root(path))
    }

    pub fn validate_against_formal(path: &Path, formal_roots: &[String]) -> Result<(), String> {
        check_isolation(&absolute_path(path)?, formal_roots.iter().map(Path::new))
    }

    fn from_validated_root(root: PathBuf) -> Self {
        Self {
            data_dir: root,
            instance_id: DEV_INSTANCE_ID,
            mcp_enabled: false,
            mcp_ephemeral_port: true,
            updates_enabled: false,
            auto_connect_enabled: false,
            registry_custom_path: false,
        }
    }

    /// 默认路径和显式路径都要求绝对路径，拒绝把异常环境回落到工作目录。
    pub fn resolve_default_root(
        local_appdata: &str,
        formal_roots: &FormalRoots,
    ) -> Result<Self, String> {
        let local = clean_env(Some(local_appdata)).ok_or("LOCALAPPDATA 为空，请显式指定开发根")?;
        Self::checked(local.join("neoserial-gpui-dev"), formal_roots.iter())
    }

    pub fn resolve_default_root_with_override(
        explicit: Option<String>,
        local_appdata: String,
        formal_roots: &FormalRoots,
    ) -> Result<Self, String> {
        match clean_env(explicit.as_deref()) {
            Some(path) => Self::checked(path, formal_roots.iter()),
            None => Self::resolve_default_root(&local_appdata, formal_roots),
        }
    }

    /// 导出给 `neoserial-core` 的隔离目录配置：
    /// - 配置与缓存全部落在已校验的 `self.data_dir` 内；
    /// - `mcp_registry` 恒为 `None`（除非后续显式启用测试自定义注册路径），绝不碰正式注册文件。
    pub fn storage_paths(&self) -> neoserial_core::StoragePaths {
        let base = neoserial_core::StoragePaths::isolated(self.data_dir.clone());
        if self.registry_custom_path {
            base.with_mcp_registry(Some(self.data_dir.join("mcp-registry.dev.json")))
        } else {
            base
        }
    }

    /// 导出给 `neoserial-core` 的开发隔离运行策略（默认关闭 MCP / 更新 / 自动连接）。
    pub fn core_policy(&self) -> neoserial_core::CorePolicy {
        neoserial_core::CorePolicy {
            mcp_enabled: self.mcp_enabled,
            mcp_ephemeral_port: self.mcp_ephemeral_port,
            updates_enabled: self.updates_enabled,
            auto_connect_enabled: self.auto_connect_enabled,
        }
    }

    /// 仅供开发/集成测试显式开启隔离态 MCP：
    /// 启用 MCP HTTP 服务，但强制使用临时回环端口且只写开发数据根内的 `mcp-registry.dev.json`，绝不触碰正式注册表。
    pub fn with_isolated_mcp_test(mut self) -> Self {
        self.mcp_enabled = true;
        self.mcp_ephemeral_port = true;
        self.registry_custom_path = true;
        self
    }

    /// 供宿主日常运行启用 MCP 服务：
    /// 使用设置页配置的首选端口（默认 34594，被占用时自动递增），注册表仍隔离写入开发数据根内的 `mcp-registry.dev.json`。
    pub fn with_dev_mcp(mut self) -> Self {
        self.mcp_enabled = true;
        self.mcp_ephemeral_port = false;
        self.registry_custom_path = true;
        self
    }

    /// 仅供隔离态端到端测试显式开启本地更新通道联调（必须配合显式本地端点与公钥）。
    pub fn with_isolated_updater_test(mut self) -> Self {
        self.updates_enabled = true;
        self
    }

    /// 唯一读取启动环境的位置。便携标记只检查 exe 所在位置和候选目录相关路径。
    pub fn assemble_from_env() -> Result<Self, String> {
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let mut formal_roots = FormalRoots::discover(
            std::env::var("APPDATA").ok(),
            Some(local.clone()),
            std::env::var("NEOSERIAL_DATA_DIR").ok(),
        );
        let exe = std::env::current_exe().map_err(|e| format!("无法确定程序位置: {e}"))?;
        if let Some(dir) = exe.parent() {
            if has_portable_marker(dir)? {
                formal_roots.add(dir.join("data"));
            }
        }
        Self::resolve_default_root_with_override(
            std::env::var("NEOSERIAL_GPUI_DEV_DATA").ok(),
            local,
            &formal_roots,
        )
    }
}

// 旧版允许相对的 NEOSERIAL_DATA_DIR。必须先按相同工作目录转为绝对路径，
// 否则即使最终会创建同一目录，两个字符串也可能完全没有公共前缀。
fn absolute_path(path: &Path) -> Result<PathBuf, String> {
    absolute(path).map_err(|e| format!("无法确定绝对路径 {}: {e}", path.display()))
}

fn has_portable_marker(dir: &Path) -> Result<bool, String> {
    dir.join("neoserial.portable")
        .try_exists()
        .map_err(|e| format!("无法检查便携标记 {}: {e}", dir.display()))
}

fn check_portable_tree(path: &Path) -> Result<(), String> {
    // 候选本身为便携程序目录，或位于该目录下的 data 子树中。
    // 允许同级的 data-dev 等独立目录，不扫描磁盘上的其他安装。
    if has_portable_marker(path)? {
        return Err(format!(
            "开发数据根包含正式便携版数据目录: {}",
            path.display()
        ));
    }
    for ancestor in path.ancestors() {
        if ancestor
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("data"))
        {
            if let Some(parent) = ancestor.parent() {
                if has_portable_marker(parent)? {
                    return Err(format!(
                        "开发数据根位于正式便携版数据目录: {}",
                        ancestor.display()
                    ));
                }
            }
        }
    }
    Ok(())
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn check_isolation<'a>(
    path: &Path,
    formal_roots: impl Iterator<Item = &'a Path>,
) -> Result<(), String> {
    let actual = fs_canonical(path)?;
    check_portable_tree(path)?;
    check_portable_tree(&actual)?;
    let logical_key = normalize(path);
    let actual_key = normalize(&actual);
    for root in formal_roots {
        let formal = absolute_path(root)?;
        if overlaps(&logical_key, &normalize(&formal))
            || overlaps(&actual_key, &normalize(&fs_canonical(&formal)?))
        {
            return Err(format!("开发数据根与正式版目录重叠: {}", formal.display()));
        }
    }
    Ok(())
}

/// 未创建的路径只解析到最长已存在祖先。先取得祖先的真实路径，再补上尾部。
/// 不跳过悬空联接或权限错误，否则无法确定后续创建操作实际会落到哪里。
fn fs_canonical(path: &Path) -> Result<PathBuf, String> {
    let fail = |e| format!("无法确认目录 {} 的实际位置: {e}", path.display());
    for ancestor in path.ancestors() {
        match ancestor.symlink_metadata() {
            Ok(_) => {
                let mut base = ancestor.canonicalize().map_err(fail)?;
                if !base.is_dir() {
                    return Err(format!("数据目录被文件占用: {}", ancestor.display()));
                }
                let tail = path.strip_prefix(ancestor).expect("路径祖先必是其前缀");
                if !tail.as_os_str().is_empty() {
                    base.push(tail);
                }
                return Ok(base);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(fail(e)),
        }
    }
    // 整个盘符均不存在时没有可解析的别名，保留绝对路径作逻辑比较。
    Ok(path.to_path_buf())
}

/// 逻辑规范化(不访问文件系统):
/// - 剥离 `\\?\` / `\\.\` verbatim 前缀
/// - 折叠 `.` 段与 `..` 段
/// - 统一分隔符与大小写(Windows 不区分大小写)
fn normalize(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy().to_string();
    let unc;
    let stripped = if let Some(tail) = raw.strip_prefix(r"\\?\UNC\") {
        unc = format!(r"\\{tail}");
        &unc
    } else {
        raw.strip_prefix(r"\\?\")
            .or_else(|| raw.strip_prefix(r"\\.\"))
            .unwrap_or(&raw)
    };
    let p = Path::new(stripped);
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Prefix(prefix) => {
                out.push(prefix.as_os_str().to_string_lossy().to_lowercase());
            }
            Component::RootDir => out.push(std::path::MAIN_SEPARATOR_STR),
            Component::CurDir => {}
            Component::ParentDir => {
                // 折叠:弹出上一个普通组件(不动前缀/根)
                let mut popped = false;
                if let Some(last) = out.file_name() {
                    let last_str = last.to_string_lossy().to_string();
                    // 前缀(盘符)不是可弹出的普通段
                    if !last_str.ends_with(':') {
                        out.pop();
                        popped = true;
                    }
                }
                if !popped {
                    out.push("..");
                }
            }
            Component::Normal(seg) => {
                out.push(seg.to_string_lossy().to_lowercase());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_root_roundtrip() {
        let p = DevProfile::new_checked(r"X:\fixture\gpui", &[r"X:\fixture\stable".to_string()])
            .unwrap();
        assert_eq!(p.data_dir.to_string_lossy(), r"X:\fixture\gpui");
        assert!(!p.mcp_enabled && !p.updates_enabled && !p.auto_connect_enabled);
        assert!(p.mcp_ephemeral_port && !p.registry_custom_path);
    }

    #[test]
    fn with_dev_mcp_uses_configured_port_and_dev_registry() {
        let p = DevProfile::new_checked(r"X:\fixture\gpui", &[r"X:\fixture\stable".to_string()])
            .unwrap()
            .with_dev_mcp();
        let policy = p.core_policy();
        let paths = p.storage_paths();
        assert!(policy.mcp_enabled);
        assert!(!policy.mcp_ephemeral_port);
        assert!(!policy.updates_enabled && !policy.auto_connect_enabled);
        assert_eq!(
            paths.mcp_registry.as_deref(),
            Some(Path::new(r"X:\fixture\gpui\mcp-registry.dev.json"))
        );
    }

    #[test]
    fn formal_dir_rejected() {
        // 目录名恰为 neoserial(正式数据目录名)
        assert!(DevProfile::new_checked(r"X:\fixture\stable\neoserial", &[]).is_err());
        // 与模拟正式根相同
        assert!(
            DevProfile::new_checked(r"X:\fixture\stable", &[r"X:\fixture\stable".to_string()])
                .is_err()
        );
        // 嵌套
        assert!(DevProfile::new_checked(
            r"X:\fixture\stable\dev",
            &[r"X:\fixture\stable".to_string()]
        )
        .is_err());
    }

    #[test]
    fn instance_id_is_dev() {
        assert_eq!(DEV_INSTANCE_ID, "neoserial-gpui-dev");
    }

    #[test]
    fn normalize_folds_case_dots_and_prefix() {
        let a = normalize(Path::new(r"\\?\X:\FORMAL\roaming\other\..\neoserial"));
        let b = normalize(Path::new(r"x:\formal\roaming\neoserial"));
        assert_eq!(a, b, "verbatim 前缀+大小写+点段应规范化为同一路径");
    }

    #[test]
    fn normalize_keeps_bounded_parent() {
        // .. 越过根的部分保留(不静默改变语义)
        let n = normalize(Path::new(r"X:\a\..\..\b"));
        // X:\a\.. → X:,再 .. 越过盘符被保留
        assert!(n.to_string_lossy().contains("b"));
    }
}
