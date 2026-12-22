//! GPUI 客户端接入向导。使用独立的配置名，方便与 Tauri 版并行使用。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpClient {
    Generic,
    Claude,
    Codex,
    Cursor,
    Vscode,
}

impl McpClient {
    pub const ALL: [McpClient; 5] = [
        Self::Generic,
        Self::Claude,
        Self::Codex,
        Self::Cursor,
        Self::Vscode,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Generic => "通用 MCP 客户端",
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::Vscode => "VS Code Copilot",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpScope {
    User,
    Project,
}

pub const MCP_VERIFY_PROMPT: &str = "请调用 neoserial-gpui 的 list_ports，列出可用串口。只读取端口列表，不要连接串口，不要发送数据；如果工具不可用，请说明，不要猜测结果。";

pub fn mcp_endpoint(running: bool, port: Option<u16>) -> Option<String> {
    if !running {
        return None;
    }
    let p = port.filter(|&p| p > 0)?;
    Some(format!("http://127.0.0.1:{p}/mcp"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupBlock {
    pub label: String,
    pub code: String,
    pub location: String,
    pub merge: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupGuide {
    pub instructions: String,
    pub blocks: Vec<SetupBlock>,
    pub verification: String,
    pub notes: String,
    pub docs: String,
}

pub fn mcp_setup_guide(client: McpClient, scope: McpScope, url: &str) -> SetupGuide {
    let user = scope == McpScope::User;
    match client {
        McpClient::Claude => SetupGuide {
            instructions: if user {
                "在终端运行，注册到当前用户，供各项目使用。".into()
            } else {
                "先在终端进入目标项目目录，再运行。仅当前用户在该项目可用。".into()
            },
            blocks: vec![SetupBlock {
                label: "终端命令".into(),
                location: if user {
                    "系统终端（PowerShell 等）".into()
                } else {
                    "系统终端，先进入目标项目目录".into()
                },
                code: format!(
                    "claude mcp add --scope {} --transport http neoserial-gpui {url}",
                    if user { "user" } else { "local" }
                ),
                merge: false,
            }],
            verification:
                "在目标项目的终端运行 claude mcp get neoserial-gpui；在 Claude 会话中用 /mcp 检查连接和工具。"
                    .into(),
            notes: "同名项已存在时，add 不会更新旧地址。先用 get 核对范围；项目中的同名项会优先于用户配置。配置后新建会话验证。"
                .into(),
            docs: "https://code.claude.com/docs/en/mcp".into(),
        },
        McpClient::Codex => {
            let mut blocks = Vec::new();
            if user {
                blocks.push(SetupBlock {
                    label: "终端命令".into(),
                    location: "系统终端（PowerShell 等）".into(),
                    code: format!("codex mcp add neoserial-gpui --url {url}"),
                    merge: false,
                });
            }
            blocks.push(SetupBlock {
                label: "config.toml 配置".into(),
                location: if user {
                    "~/.codex/config.toml（~ 表示用户主目录）".into()
                } else {
                    "目标项目的 .codex/config.toml".into()
                },
                code: format!("[mcp_servers.neoserial-gpui]\nurl = \"{url}\""),
                merge: true,
            });
            SetupGuide {
                instructions: if user {
                    "推荐在系统终端执行下方命令，添加到当前用户配置。无需再填写手动配置。".into()
                } else {
                    "将配置合并到目标项目的 .codex/config.toml。".into()
                },
                blocks,
                verification:
                    "codex mcp get neoserial-gpui 可核对配置；在目标项目新建 Codex 会话，用 /mcp 检查实际连接。"
                        .into(),
                notes: "已有 [mcp_servers.neoserial-gpui] 时更新该段，避免重复添加。项目配置需在信任项目后生效；自定义配置目录以客户端环境为准。"
                    .into(),
                docs: "https://developers.openai.com/codex/mcp".into(),
            }
        }
        McpClient::Cursor => {
            let code = serde_json::to_string_pretty(&serde_json::json!({
                "mcpServers": { "neoserial-gpui": { "url": url } }
            }))
            .unwrap_or_default();
            SetupGuide {
                instructions: format!(
                    "合并到 {}。",
                    if user {
                        "~/.cursor/mcp.json（当前用户，各项目可用）"
                    } else {
                        "目标项目的 .cursor/mcp.json"
                    }
                ),
                blocks: vec![SetupBlock {
                    label: "mcp.json 配置".into(),
                    location: if user {
                        "~/.cursor/mcp.json（~ 表示用户主目录）".into()
                    } else {
                        "目标项目的 .cursor/mcp.json".into()
                    },
                    code,
                    merge: true,
                }],
                verification: "在 Cursor 的 MCP 设置中检查 neoserial-gpui 状态与工具列表；必要时重启客户端。"
                    .into(),
                notes: "将 neoserial-gpui 合并到已有 mcpServers 中，保留其他服务。已有同名项时更新它，并检查项目配置是否覆盖用户配置。"
                    .into(),
                docs: "https://cursor.com/docs/mcp".into(),
            }
        }
        McpClient::Vscode => {
            let code = serde_json::to_string_pretty(&serde_json::json!({
                "servers": { "neoserial-gpui": { "type": "http", "url": url } }
            }))
            .unwrap_or_default();
            SetupGuide {
                instructions: if user {
                    "在命令面板执行 MCP: Open User Configuration，打开当前用户配置文件。".into()
                } else {
                    "将配置合并到目标工作区的 .vscode/mcp.json。".into()
                },
                blocks: vec![SetupBlock {
                    label: "mcp.json 配置".into(),
                    location: if user {
                        "VS Code 命令面板 → MCP: Open User Configuration".into()
                    } else {
                        "目标工作区的 .vscode/mcp.json".into()
                    },
                    code,
                    merge: true,
                }],
                verification:
                    "执行 MCP: List Servers，选择 neoserial-gpui 检查或启动；在 Copilot 的工具列表中确认可用。"
                        .into(),
                notes: "将 neoserial-gpui 合并到已有 servers 中，保留其他服务。用户配置按 VS Code 配置文件区分；远程工作区需核对服务运行位置。"
                    .into(),
                docs: "https://code.visualstudio.com/docs/agent-customization/mcp-servers".into(),
            }
        }
        McpClient::Generic => SetupGuide {
            instructions:
                "在客户端的“添加 MCP 服务”中选择 Streamable HTTP，名称填 neoserial-gpui，URL 使用上方服务地址。"
                    .into(),
            blocks: vec![],
            verification:
                "保存后，在客户端检查连接状态及工具列表是否出现 list_ports、get_status 等工具。"
                    .into(),
            notes: "不同客户端的配置格式和作用范围不同。上方地址供本机客户端使用；WSL、容器或远程客户端需要先确认能访问此服务。"
                .into(),
            docs: "https://modelcontextprotocol.io/docs/develop/connect-local-servers".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_and_all_five_clients_match_spec() {
        assert_eq!(
            mcp_endpoint(true, Some(34601)).as_deref(),
            Some("http://127.0.0.1:34601/mcp")
        );
        assert_eq!(mcp_endpoint(true, Some(0)), None);
        assert_eq!(mcp_endpoint(true, None), None);
        assert_eq!(mcp_endpoint(false, Some(34694)), None);

        let url = "http://127.0.0.1:34600/mcp";
        assert_eq!(McpClient::ALL[0], McpClient::Generic);
        assert!(mcp_setup_guide(McpClient::Generic, McpScope::User, url)
            .blocks
            .is_empty());

        let claude_u = mcp_setup_guide(McpClient::Claude, McpScope::User, url);
        assert_eq!(
            claude_u.blocks[0].code,
            format!("claude mcp add --scope user --transport http neoserial-gpui {url}")
        );
        let claude_p = mcp_setup_guide(McpClient::Claude, McpScope::Project, url);
        assert!(claude_p.blocks[0].code.contains("--scope local"));

        let codex_u = mcp_setup_guide(McpClient::Codex, McpScope::User, url);
        assert_eq!(codex_u.blocks.len(), 2);
        assert_eq!(
            codex_u.blocks[0].code,
            format!("codex mcp add neoserial-gpui --url {url}")
        );
        assert!(codex_u.blocks[1]
            .code
            .starts_with("[mcp_servers.neoserial-gpui]"));
        let codex_p = mcp_setup_guide(McpClient::Codex, McpScope::Project, url);
        assert_eq!(codex_p.blocks.len(), 1);
        assert!(codex_p.blocks[0].merge);

        let cursor = mcp_setup_guide(McpClient::Cursor, McpScope::User, url);
        let parsed: serde_json::Value = serde_json::from_str(&cursor.blocks[0].code).unwrap();
        assert_eq!(parsed["mcpServers"]["neoserial-gpui"]["url"], url);

        let vscode = mcp_setup_guide(McpClient::Vscode, McpScope::Project, url);
        let parsed: serde_json::Value = serde_json::from_str(&vscode.blocks[0].code).unwrap();
        assert_eq!(parsed["servers"]["neoserial-gpui"]["type"], "http");
        assert_eq!(parsed["servers"]["neoserial-gpui"]["url"], url);
    }
}
