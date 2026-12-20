//! NeoSerial GPUI 串口工作台、业务侧栏、设置和主题窗口。

pub mod bottom_panel;
pub mod command_detail;
pub mod connection_bar;
pub mod data_processing;
pub mod log_view;
pub mod mcp_call_log;
pub mod notifications;
pub mod quick_commands;
pub mod serial_window;
pub mod settings;
pub mod status_bar;

pub use serial_window::SerialWindow;
