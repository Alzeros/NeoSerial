//! 显式路径与运行策略配置（彻底取代旧版 `OnceLock<Dirs>` 全局静态状态）。
//!
//! - `StoragePaths` 描述全部配置/缓存/注册表落盘位置，由宿主启动时解析并注入 `AppCore`。
//! - `CorePolicy` 描述功能开关门控（开发隔离模式默认关闭 MCP / 更新 / 自动连接）。

use std::path::{Path, PathBuf};

/// 便携模式标记文件：放在 exe 同目录即生效。
pub const PORTABLE_MARKER: &str = "neoserial.portable";

/// 正式版应用标识（保留用于与存量单实例、文档兼容对照）。
pub const APP_IDENTIFIER: &str = "com.neoserial.app";

/// 数据目录来源。
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DirMode {
    /// 系统标准位置：配置在 Roaming、缓存在 Local
    Standard,
    /// exe 同目录有 `neoserial.portable` 标记：全部落在 exe 旁边
    Portable,
    /// `NEOSERIAL_DATA_DIR` 或开发隔离根指定
    Custom,
}

/// 进程级数据目录配置（显式注入，支持多实例测试并行互不污染）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoragePaths {
    /// 配置与用户数据：`settings.json` / `sequence.json` / `send-history.json` / `kb-credential.dat`
    pub config_dir: PathBuf,
    /// 缓存与日志：`command-index.json` / 默认串口存盘目录
    pub local_dir: PathBuf,
    /// 目录来源模式
    pub mode: DirMode,
    /// MCP 实例发现注册表路径。
    /// - GPUI 发布版位于自己的数据根，Tauri 兼容路径固定在 `%APPDATA%\neoserial`。
    /// - 开发隔离态或测试态设为 `None`（彻底禁止触碰正式注册表）或显式临时路径
    pub mcp_registry: Option<PathBuf>,
    /// 仅由正式 GPUI 宿主启用，共享数据与私有目录分别解析。
    pub share_user_data: bool,
}

impl StoragePaths {
    /// 按正式版兼容优先级解析：`NEOSERIAL_DATA_DIR` > `neoserial.portable` > 系统标准位置。
    pub fn resolve_formal_from_env() -> Self {
        let appdata = env_path("APPDATA");
        let local_appdata = env_path("LOCALAPPDATA");
        let custom = env_path("NEOSERIAL_DATA_DIR");
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        Self::resolve_formal(
            appdata.as_deref(),
            local_appdata.as_deref(),
            custom.as_deref(),
            exe_dir.as_deref(),
        )
    }

    /// 可测试的纯解析函数。
    pub fn resolve_formal(
        appdata: Option<&Path>,
        local_appdata: Option<&Path>,
        custom_data_dir: Option<&Path>,
        exe_dir: Option<&Path>,
    ) -> Self {
        let mcp_registry = Some(
            appdata
                .unwrap_or_else(|| Path::new("."))
                .join("neoserial")
                .join("mcp-registry.json"),
        );

        if let Some(root) = custom_data_dir {
            return Self {
                config_dir: root.to_path_buf(),
                local_dir: root.join("cache"),
                mode: DirMode::Custom,
                mcp_registry,
                share_user_data: false,
            };
        }
        if let Some(dir) = exe_dir {
            if dir.join(PORTABLE_MARKER).exists() {
                let root = dir.join("data");
                return Self {
                    config_dir: root.clone(),
                    local_dir: root.join("cache"),
                    mode: DirMode::Portable,
                    mcp_registry,
                    share_user_data: false,
                };
            }
        }

        let config_dir = appdata.unwrap_or_else(|| Path::new(".")).join("neoserial");
        let local_dir = local_appdata
            .map(|p| p.join("neoserial"))
            .unwrap_or_else(|| config_dir.clone());
        Self {
            config_dir,
            local_dir,
            mode: DirMode::Standard,
            mcp_registry,
            share_user_data: false,
        }
    }

    /// 构造完全隔离的单根目录配置（用于开发隔离态 `DevProfile` 或单元测试）。
    ///
    /// 默认 `mcp_registry = None`，确保绝不读写 `%APPDATA%\neoserial\mcp-registry.json`。
    pub fn isolated(root: PathBuf) -> Self {
        Self {
            local_dir: root.join("cache"),
            config_dir: root,
            mode: DirMode::Custom,
            mcp_registry: None,
            share_user_data: false,
        }
    }

    /// 在隔离/测试场景下显式指定自定义 MCP 注册表临时路径。
    pub fn with_mcp_registry(mut self, path: Option<PathBuf>) -> Self {
        self.mcp_registry = path;
        self
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    pub fn send_history_file(&self) -> PathBuf {
        self.config_dir.join("send-history.json")
    }

    pub fn sequence_auto_file(&self) -> PathBuf {
        self.config_dir.join("sequence.json")
    }

    pub fn credential_file(&self) -> PathBuf {
        self.config_dir.join(crate::config::secret::CREDENTIAL_FILE)
    }

    pub fn command_index_file(&self) -> PathBuf {
        self.local_dir.join("command-index.json")
    }

    pub fn default_logs_dir(&self) -> PathBuf {
        self.local_dir.join("logs")
    }

    pub fn diagnostics_dir(&self) -> PathBuf {
        self.local_dir.join("diagnostics")
    }

    pub fn diagnostics_panics_dir(&self) -> PathBuf {
        self.diagnostics_dir().join("panics")
    }

    pub fn updater_staging_dir(&self) -> PathBuf {
        self.local_dir.join("updates")
    }
}

/// 核心能力运行门控策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CorePolicy {
    /// 是否允许启动 MCP HTTP 服务及读写 registry
    pub mcp_enabled: bool,
    /// 隔离联调由系统分配临时回环端口，不占用配置中的正式端口。
    pub mcp_ephemeral_port: bool,
    /// 是否允许检查与执行自动更新
    pub updates_enabled: bool,
    /// 是否允许启用自动重连循环
    pub auto_connect_enabled: bool,
}

impl CorePolicy {
    /// 正式版默认策略（全量开放）。
    pub const fn formal() -> Self {
        Self {
            mcp_enabled: true,
            mcp_ephemeral_port: false,
            updates_enabled: true,
            auto_connect_enabled: true,
        }
    }

    /// 开发隔离态默认策略（关闭 MCP、更新、自动连接）。
    pub const fn dev_isolated() -> Self {
        Self {
            mcp_enabled: false,
            mcp_ephemeral_port: true,
            updates_enabled: false,
            auto_connect_enabled: false,
        }
    }
}

impl Default for CorePolicy {
    fn default() -> Self {
        Self::formal()
    }
}

fn env_path(key: &str) -> Option<PathBuf> {
    let v = std::env::var(key).ok()?;
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    Some(PathBuf::from(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_paths_disable_formal_mcp_registry() {
        let p = StoragePaths::isolated(PathBuf::from(r"X:\dev\gpui"));
        assert_eq!(p.config_dir, PathBuf::from(r"X:\dev\gpui"));
        assert_eq!(p.local_dir, PathBuf::from(r"X:\dev\gpui\cache"));
        assert_eq!(p.mode, DirMode::Custom);
        assert!(p.mcp_registry.is_none());
    }

    #[test]
    fn formal_paths_priority_custom_over_standard() {
        let p = StoragePaths::resolve_formal(
            Some(Path::new(r"C:\Roaming")),
            Some(Path::new(r"C:\Local")),
            Some(Path::new(r"D:\CustomData")),
            None,
        );
        assert_eq!(p.config_dir, PathBuf::from(r"D:\CustomData"));
        assert_eq!(p.local_dir, PathBuf::from(r"D:\CustomData\cache"));
        assert_eq!(p.mode, DirMode::Custom);
        // registry 始终固定在 APPDATA\neoserial\mcp-registry.json
        assert_eq!(
            p.mcp_registry,
            Some(PathBuf::from(r"C:\Roaming\neoserial\mcp-registry.json"))
        );
    }
}
