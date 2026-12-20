//! MCP 工具调用记录与活动状态服务。

use crate::events::GlobalEvent;
use crate::mcp::activity::McpActivityState;
use crate::mcp::call_log::McpCallRecord;
use crate::state::AppCore;

pub fn get_mcp_call_log(core: &AppCore) -> Vec<McpCallRecord> {
    core.call_log
        .lock()
        .map(|log| log.snapshot())
        .unwrap_or_default()
}

pub fn clear_mcp_call_log(core: &AppCore) -> Result<(), String> {
    let running = core
        .mcp_port
        .lock()
        .map_err(|error| error.to_string())?
        .is_some();
    let activity = {
        let mut log = core.call_log.lock().map_err(|error| error.to_string())?;
        log.clear();
        log.activity.snapshot()
    };
    core.emit_global(GlobalEvent::McpCallLogCleared);
    core.emit_global(GlobalEvent::McpActivity(McpActivityState {
        running,
        activity,
    }));
    Ok(())
}

pub fn get_mcp_activity(core: &AppCore) -> Result<McpActivityState, String> {
    let running = core
        .mcp_port
        .lock()
        .map_err(|error| error.to_string())?
        .is_some();
    let activity = core
        .call_log
        .lock()
        .map_err(|error| error.to_string())?
        .activity
        .snapshot();
    Ok(McpActivityState { running, activity })
}
