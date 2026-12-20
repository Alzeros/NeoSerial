//! 核心引擎向桌面宿主查询/同步的极简回调边界。
//!
//! 文件选择器、系统通知、窗口构建等界面能力均留在宿主层，不渗入 `neoserial-core`。

/// 宿主桥接接口（仅暴露 core 必需的 2 个极小能力）。
pub trait HostBridge: Send + Sync + 'static {
    /// 查询指定 `window_label` 对应的串口窗口当前是否仍然存活。
    /// `auto_connect` 在注册新连接前调用，防止窗口关闭途中仍把连接挂到已销毁窗口。
    fn window_exists(&self, label: &str) -> bool;

    /// 当设置中 `ui.background_mode` 变化时通知宿主即时同步托盘可见性。
    fn sync_background_mode(&self, enabled: bool);
}

/// 无头/单测默认实现。
#[derive(Default)]
pub struct NoopHostBridge;

impl HostBridge for NoopHostBridge {
    fn window_exists(&self, _label: &str) -> bool {
        true
    }

    fn sync_background_mode(&self, _enabled: bool) {}
}
