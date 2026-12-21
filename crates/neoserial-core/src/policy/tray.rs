//! 托盘文案、端口菜单与关窗口生命周期纯策略（从原 `tray.rs` 剥离，零 GUI 依赖）。

use crate::connection::is_detached_label;

pub const APP_NAME: &str = "NeoSerial";
const PORT_MENU_ID_PREFIX: &str = "tray-port:";

/// 串口窗口 label：启动时的 `main` 与 `+` 号开的 `win-N`。设置窗等辅助窗口不算。
pub fn is_serial_window_label(label: &str) -> bool {
    label == "main" || label.starts_with("win-")
}

/// 托盘悬停提示：无连接只显应用名，有连接列出端口（按 COM 序号自然排序）。
pub fn format_tray_tooltip(ports: &[String]) -> String {
    if ports.is_empty() {
        return APP_NAME.to_string();
    }
    format!("{} · {}", APP_NAME, join_ports(ports, ", "))
}

/// 首次收进托盘时的系统通知正文。
pub fn format_tray_hint_body(ports: &[String]) -> String {
    if ports.is_empty() {
        return "MCP 服务保持运行;右键托盘图标可退出应用。".to_string();
    }
    format!(
        "{} 仍保持连接(其他工具打不开该端口),MCP 服务保持运行;右键托盘图标可退出应用。",
        join_ports(ports, "、")
    )
}

/// 建菜单用的连接快照（锁内取，锁外建菜单）。
#[derive(Clone, Debug)]
pub struct TrayConn {
    pub port: String,
    pub baud: u32,
    pub window_label: String,
}

/// 一条端口菜单项：id 带端口名，点击时按端口名重查连接表决定动作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuEntry {
    pub id: String,
    pub text: String,
}

/// 连接 → 菜单项：无窗口的“打开”，有窗口的“切到”；按 COM 号自然排序。
pub fn menu_entries(conns: &[TrayConn]) -> Vec<MenuEntry> {
    let mut sorted: Vec<&TrayConn> = conns.iter().collect();
    sorted.sort_by_key(|c| port_sort_key(&c.port));
    sorted
        .into_iter()
        .map(|c| {
            let verb = if is_detached_label(&c.window_label) {
                "打开"
            } else {
                "切到"
            };
            MenuEntry {
                id: format!("{}{}", PORT_MENU_ID_PREFIX, c.port),
                text: format!("{} {} · {}", verb, c.port, c.baud),
            }
        })
        .collect()
}

pub fn port_from_menu_id(id: &str) -> Option<&str> {
    id.strip_prefix(PORT_MENU_ID_PREFIX)
        .filter(|p| !p.is_empty())
}

/// 关窗口时对该窗口所持连接的处理。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ConnPolicy {
    /// 后台模式：一律不断，label 回到无窗口态，留给托盘/红点重新打开。
    DetachAll,
    /// 轻量模式：窗口自己连的断开释放，agent 建的交还 agent（改回无窗口 label）。
    ReleaseGuiKeepAgent,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ClosePlan {
    pub connections: ConnPolicy,
    /// 关的是最后一个串口窗口且为轻量模式 → 退出应用。
    pub exit_app: bool,
    /// 后台模式下关掉最后一个窗口 → 该发“仍在后台运行”提示。
    pub tray_hint: bool,
    /// 轻量模式关最后一个窗口、但 agent 建的连接还活着：先弹确认，本次不退出也不动连接。
    pub confirm_exit: bool,
}

pub fn close_plan(
    background_mode: bool,
    is_last_window: bool,
    has_agent_connections: bool,
) -> ClosePlan {
    if background_mode {
        ClosePlan {
            connections: ConnPolicy::DetachAll,
            exit_app: false,
            tray_hint: is_last_window,
            confirm_exit: false,
        }
    } else {
        let would_exit = is_last_window;
        let confirm_exit = would_exit && has_agent_connections;
        ClosePlan {
            connections: ConnPolicy::ReleaseGuiKeepAgent,
            exit_app: would_exit && !confirm_exit,
            tray_hint: false,
            confirm_exit,
        }
    }
}

/// 端口名按“字母前缀 + 末尾数字”排序：COM5 < COM7 < COM13。
pub fn sort_ports_natural(ports: &mut [String]) {
    ports.sort_by_key(|p| port_sort_key(p));
}

fn join_ports(ports: &[String], sep: &str) -> String {
    let mut sorted = ports.to_vec();
    sort_ports_natural(&mut sorted);
    sorted.join(sep)
}

fn port_sort_key(port: &str) -> (String, u32) {
    let digits_start = port
        .rfind(|c: char| !c.is_ascii_digit())
        .map(|i| i + 1)
        .unwrap_or(0);
    let (prefix, num) = port.split_at(digits_start);
    (prefix.to_string(), num.parse().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ports(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn tooltip_without_connections_is_app_name() {
        assert_eq!(format_tray_tooltip(&[]), "NeoSerial");
    }

    #[test]
    fn tooltip_lists_ports_in_natural_order() {
        assert_eq!(
            format_tray_tooltip(&ports(&["COM13", "COM5", "COM7"])),
            "NeoSerial · COM5, COM7, COM13"
        );
    }

    #[test]
    fn hint_body_without_connections_mentions_mcp_and_exit() {
        let body = format_tray_hint_body(&[]);
        assert!(body.contains("MCP 服务保持运行"));
        assert!(body.contains("右键托盘图标可退出"));
        assert!(!body.contains("COM"));
    }

    #[test]
    fn hint_body_names_connected_ports() {
        let body = format_tray_hint_body(&ports(&["COM13", "COM5"]));
        assert!(body.starts_with("COM5、COM13 仍保持连接"), "实际: {}", body);
        assert!(body.contains("右键托盘图标可退出"));
    }

    fn conn(port: &str, baud: u32, label: &str) -> TrayConn {
        TrayConn {
            port: port.into(),
            baud,
            window_label: label.into(),
        }
    }

    #[test]
    fn menu_entries_empty_without_connections() {
        assert!(menu_entries(&[]).is_empty());
    }

    #[test]
    fn menu_entries_distinguish_detached_and_attached_in_natural_order() {
        let entries = menu_entries(&[
            conn("COM13", 9600, "win-2"),
            conn("COM5", 115200, "mcp-COM5"),
            conn("COM7", 921600, "main"),
        ]);
        let texts: Vec<&str> = entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "打开 COM5 · 115200",
                "切到 COM7 · 921600",
                "切到 COM13 · 9600"
            ]
        );
        let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["tray-port:COM5", "tray-port:COM7", "tray-port:COM13"]);
    }

    #[test]
    fn port_menu_id_roundtrip() {
        assert_eq!(port_from_menu_id("tray-port:COM5"), Some("COM5"));
        assert_eq!(port_from_menu_id("tray-quit"), None);
        assert_eq!(port_from_menu_id("tray-port:"), None);
    }

    #[test]
    fn close_plan_background_mode_detaches_and_never_exits() {
        let not_last = close_plan(true, false, true);
        assert_eq!(not_last.connections, ConnPolicy::DetachAll);
        assert!(!not_last.exit_app);
        assert!(!not_last.tray_hint);
        assert!(!not_last.confirm_exit);
        let last = close_plan(true, true, true);
        assert_eq!(last.connections, ConnPolicy::DetachAll);
        assert!(!last.exit_app);
        assert!(last.tray_hint);
        assert!(!last.confirm_exit);
    }

    #[test]
    fn close_plan_classic_mode_releases_and_exits_on_last_window() {
        let not_last = close_plan(false, false, false);
        assert_eq!(not_last.connections, ConnPolicy::ReleaseGuiKeepAgent);
        assert!(!not_last.exit_app);
        assert!(!not_last.tray_hint);
        assert!(!not_last.confirm_exit);
        let last = close_plan(false, true, false);
        assert!(last.exit_app);
        assert!(!last.tray_hint);
        assert!(!last.confirm_exit);
    }

    #[test]
    fn close_plan_classic_last_window_with_agent_asks_first() {
        let plan = close_plan(false, true, true);
        assert!(plan.confirm_exit);
        assert!(!plan.exit_app);
    }

    #[test]
    fn close_plan_classic_non_last_window_with_agent_does_not_ask() {
        let plan = close_plan(false, false, true);
        assert!(!plan.confirm_exit);
        assert_eq!(plan.connections, ConnPolicy::ReleaseGuiKeepAgent);
        assert!(!plan.exit_app);
    }

    #[test]
    fn sort_ports_natural_orders_by_number() {
        let mut p = ports(&["COM13", "COM5", "COM7"]);
        sort_ports_natural(&mut p);
        assert_eq!(p, ports(&["COM5", "COM7", "COM13"]));
    }
}
