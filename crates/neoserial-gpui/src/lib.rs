//! NeoSerial GPUI 原生客户端库。
//!
//! - `dev_profile`: P02 开发配置隔离校验与正式根保护
//! - `theme`: M02 4 套预设 + 自定义 14 色主题引擎与 `gpui-component` 运行时映射
//! - `app_hub`: M02 进程级核心宿主上下文（`AppCore` + `GpuiHostBridge` + 帧级事件泵）
//! - `components`: M02 可复用基础业务控件库（下拉框/连接分裂按钮/折叠组/帮助气泡/复制反馈/右键菜单）
//! - `views`: M03 串口主界面 MVP（标题栏、连接栏、日志视口、通知浮层、底部发送与存盘区、状态栏）
//! - `spike`: P03 五大技术风险压测工作台（通过 `--spike` 参数启动）

pub mod app_hub;
pub mod components;
pub mod dev_profile;
pub mod host;
mod script_draft;
pub mod spike;
pub mod theme;
pub mod views;

pub use dev_profile::DevProfile;
