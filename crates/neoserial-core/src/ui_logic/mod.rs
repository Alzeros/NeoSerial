//! 从原前端 TypeScript 迁入的纯业务逻辑模块（与 GUI 框架无关，可独立单测）。

pub mod ai_log_ref;
pub mod log_backfill;
pub mod log_diagnostics;
pub mod log_retention;
pub mod log_selection;
pub mod mcp_activity;
pub mod mcp_setup;
pub mod notifications;
pub mod ports;
pub mod scripts;
pub mod settings_draft;
pub mod suggest;
pub mod theme;
pub mod updater;
