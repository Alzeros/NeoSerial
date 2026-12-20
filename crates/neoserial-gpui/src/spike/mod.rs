//! P03 五大技术风险 Spike 验证模块。
//!
//! 覆盖：
//! - Spike 1 (`log_viewport`): 10,000 行高频虚拟列表 + 跨行文本选区（`ShapedLine` 命中测试与复制）
//! - Spike 2 (`ime_input`): Windows 中文 IME 组合态 + 联想弹层快捷键拦截
//! - Spike 3 (`log_viewport`): DirectWrite Mono + CJK 混排与精确字符宽 / 自适应 HEX 列宽
//! - Spike 4 (`workbench`): 无边框自定义标题栏、最小尺寸约束与 PerMonitorV2 多屏 DPI 观测
//! - Spike 5 (`bridge`): 后台 `tokio` Runtime ↔ GPUI `async-channel` 帧级合并桥接与优雅退出

pub mod bridge;
pub mod ime_input;
pub mod log_viewport;
pub mod workbench;
