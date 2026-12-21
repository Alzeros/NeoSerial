//! 串口列表规范化与热插拔轮询策略（1:1 移植自 `src/lib/connectionPorts.ts`）。

use std::collections::HashMap;

use crate::services::connection::PortEntry;

/// 未连接时持续检测热插拔；若 MCP 先恢复连接而 GUI 端口列表尚为空，也继续补拉。
pub fn should_poll_ports(connected: bool, ports: &[PortEntry]) -> bool {
    !connected || ports.is_empty()
}

/// 规范化端口名并按首次出现顺序去重，同时补齐缺失的设备友好名（不修改入参）。
pub fn normalize_ports(ports: &[PortEntry]) -> Vec<PortEntry> {
    let mut index_by_port: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<PortEntry> = Vec::new();

    for entry in ports {
        let trimmed = entry.port.trim();
        if trimmed.is_empty() {
            continue;
        }
        let port = if is_com_port(trimmed) {
            trimmed.to_ascii_uppercase()
        } else {
            trimmed.to_string()
        };
        let device = entry
            .device
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if let Some(&idx) = index_by_port.get(&port) {
            if out[idx].device.is_none() && device.is_some() {
                out[idx].device = device;
            }
        } else {
            index_by_port.insert(port.clone(), out.len());
            out.push(PortEntry { port, device });
        }
    }
    out
}

fn is_com_port(s: &str) -> bool {
    let Some(rest) = s
        .strip_prefix("COM")
        .or_else(|| s.strip_prefix("com"))
        .or_else(|| (s.len() > 3 && s[..3].eq_ignore_ascii_case("com")).then(|| &s[3..]))
    else {
        return false;
    };
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pe(port: &str, device: Option<&str>) -> PortEntry {
        PortEntry {
            port: port.into(),
            device: device.map(str::to_string),
        }
    }

    #[test]
    fn merges_duplicate_ports_without_losing_names_or_order() {
        let input = vec![
            pe("COM3", None),
            pe("COM3", Some("USB serial device")),
            pe("COM8", Some("Second device")),
            pe("COM3", Some("Other name")),
        ];
        let out = normalize_ports(&input);
        assert_eq!(out.len(), 2);
        assert_eq!(
            (out[0].port.as_str(), out[0].device.as_deref()),
            ("COM3", Some("USB serial device"))
        );
        assert_eq!(
            (out[1].port.as_str(), out[1].device.as_deref()),
            ("COM8", Some("Second device"))
        );
        assert!(input[0].device.is_none());
    }

    #[test]
    fn normalizes_com_spelling_and_ignores_empty_names() {
        let out = normalize_ports(&[
            pe(" com3 ", Some(" ")),
            pe("COM3", Some(" Device ")),
            pe(" ", None),
            pe("/dev/ttyUSB0", None),
        ]);
        assert_eq!(out.len(), 2);
        assert_eq!(
            (out[0].port.as_str(), out[0].device.as_deref()),
            ("COM3", Some("Device"))
        );
        assert_eq!(
            (out[1].port.as_str(), out[1].device.as_deref()),
            ("/dev/ttyUSB0", None)
        );
        assert!(normalize_ports(&[]).is_empty());
    }

    #[test]
    fn polling_policy_matches_ts_spec() {
        assert!(should_poll_ports(true, &[]));
        assert!(!should_poll_ports(
            true,
            &[pe("COM3", None), pe("COM4", None)]
        ));
        assert!(should_poll_ports(false, &[pe("COM3", None)]));
    }
}
