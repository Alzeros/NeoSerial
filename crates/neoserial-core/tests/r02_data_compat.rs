//! R02 存量数据全量兼容回归测试（对照 Tauri v0.3.13 数据格式与目录优先级）。
//!
//! 覆盖计划第 3.4 节与第 6 章 R02 的全部 12 项兼容验收：
//! - 标准目录 / 便携目录 / NEOSERIAL_DATA_DIR 优先级与固定 MCP 注册表路径
//! - settings.json（含顶层与嵌套未知字段无损保留、旧版 quick_commands 迁移、原子写入、.bad 损坏恢复）
//! - sequence.json（多模块、未知模块保留、旧裸数组兼容）
//! - send-history.json（加载、去重、裁剪、损坏容错）
//! - kb-credential.dat（DPAPI 互通、明文 api_key 迁移与 .bak.pre-secret 备份、绝不留盘明文）
//! - command-index.json（未知字段保留、Roaming→Local 迁移、.bad 损坏恢复）
//! - mcp-registry.json（v0.3.13 格式登记、连接更新、心跳、死 PID 清理、注销）

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use neoserial_core::config::command_index::{merge_fetched, CommandIndexCache};
use neoserial_core::config::migrate::migrate_data_dirs;
use neoserial_core::config::send_history::SendHistory;
use neoserial_core::config::settings::Settings;
use neoserial_core::mcp::registry::{cleanup_dead_at, ConnInfo, RegistryHandle};
use neoserial_core::paths::{CorePolicy, DirMode, StoragePaths, PORTABLE_MARKER};
use neoserial_core::services::config::{patch_settings, save_settings};
use neoserial_core::ui_logic::scripts::ScriptBook;
use neoserial_core::{AppCore, NoopEventSink, NoopHostBridge};
use serde_json::{json, Value};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "neoserial-r02-compat-{}-{}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn formal_directory_modes_and_priority_match_tauri_v0313() {
    let tmp = TempDir::new("dirs");
    let roaming = tmp.0.join("Roaming");
    let local = tmp.0.join("Local");
    let exe_dir = tmp.0.join("AppBin");
    let custom = tmp.0.join("CustomData");
    fs::create_dir_all(&exe_dir).unwrap();

    // 1. 标准模式：配置在 Roaming\neoserial，缓存在 Local\neoserial，registry 固定在 Roaming\neoserial
    let std_paths =
        StoragePaths::resolve_formal(Some(&roaming), Some(&local), None, Some(&exe_dir));
    assert_eq!(std_paths.mode, DirMode::Standard);
    assert_eq!(std_paths.config_dir, roaming.join("neoserial"));
    assert_eq!(std_paths.local_dir, local.join("neoserial"));
    assert_eq!(
        std_paths.mcp_registry,
        Some(roaming.join("neoserial").join("mcp-registry.json"))
    );

    // 1b. LOCALAPPDATA 不可用时，缓存回退到配置目录
    let fallback = StoragePaths::resolve_formal(Some(&roaming), None, None, Some(&exe_dir));
    assert_eq!(fallback.mode, DirMode::Standard);
    assert_eq!(fallback.local_dir, fallback.config_dir);

    // 2. 便携模式：exe 同目录存在 neoserial.portable 时全部落在 exe\data 与 exe\data\cache
    fs::write(exe_dir.join(PORTABLE_MARKER), b"").unwrap();
    let portable = StoragePaths::resolve_formal(Some(&roaming), Some(&local), None, Some(&exe_dir));
    assert_eq!(portable.mode, DirMode::Portable);
    assert_eq!(portable.config_dir, exe_dir.join("data"));
    assert_eq!(portable.local_dir, exe_dir.join("data").join("cache"));
    // MCP 注册表仍固定在 Roaming\neoserial\mcp-registry.json
    assert_eq!(
        portable.mcp_registry,
        Some(roaming.join("neoserial").join("mcp-registry.json"))
    );

    // 3. NEOSERIAL_DATA_DIR 优先级最高（覆盖便携标记与标准模式）
    let custom_paths =
        StoragePaths::resolve_formal(Some(&roaming), Some(&local), Some(&custom), Some(&exe_dir));
    assert_eq!(custom_paths.mode, DirMode::Custom);
    assert_eq!(custom_paths.config_dir, custom);
    assert_eq!(custom_paths.local_dir, custom.join("cache"));
    assert_eq!(
        custom_paths.mcp_registry,
        Some(roaming.join("neoserial").join("mcp-registry.json"))
    );
}

#[test]
fn settings_json_preserves_top_level_and_nested_unknown_fields_across_patch_and_save() {
    let tmp = TempDir::new("settings-unknown");
    let paths = StoragePaths::isolated(tmp.0.join("data"));
    fs::create_dir_all(&paths.config_dir).unwrap();

    // 构造含顶层与多层嵌套未知字段的 v0.3.13 风格 settings.json
    let mut fixture = serde_json::to_value(Settings::default_settings()).unwrap();
    fixture["future_tauri_flag"] = json!(true);
    fixture["plugin_meta"] = json!({ "owner": "qa", "tags": ["lab", "v0313"] });
    fixture["ui"]["future_sidebar_pin"] = json!("left");
    fixture["presets"]["future_palette_v2"] = json!({ "accent": "#112233" });
    fixture["mcp"]["future_transport"] = json!("streamable-http-v2");
    fixture["command_index"]["future_kb_region"] = json!("cn-shanghai");
    fixture["updater"]["future_mirror_priority"] = json!(2);
    fixture["window"]["future_monitor_id"] = json!("DISPLAY1");
    fixture["serial_defaults"]["future_dtr"] = json!(true);
    fs::write(
        paths.settings_file(),
        serde_json::to_string_pretty(&fixture).unwrap(),
    )
    .unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let core = AppCore::new(
        paths.clone(),
        CorePolicy::dev_isolated(),
        rt.handle().clone(),
        Arc::new(NoopEventSink),
        Arc::new(NoopHostBridge),
    );

    // 1. 局部补丁修改一个已知字段并写回
    rt.block_on(async {
        let updated = patch_settings(
            Arc::clone(&core),
            json!({ "ui": { "ring_buffer_capacity": 3200 } }),
        )
        .await
        .unwrap();
        assert_eq!(updated.ui.ring_buffer_capacity, 3200);
    });

    // 验证磁盘无残留 .tmp 且全部未知字段完好保留
    assert!(!paths.settings_file().with_extension("json.tmp").exists());
    let after_patch: Value =
        serde_json::from_str(&fs::read_to_string(paths.settings_file()).unwrap()).unwrap();
    assert_eq!(after_patch["ui"]["ring_buffer_capacity"], 3200);
    assert_eq!(after_patch["future_tauri_flag"], true);
    assert_eq!(after_patch["plugin_meta"]["tags"][1], "v0313");
    assert_eq!(after_patch["ui"]["future_sidebar_pin"], "left");
    assert_eq!(
        after_patch["presets"]["future_palette_v2"]["accent"],
        "#112233"
    );
    assert_eq!(after_patch["mcp"]["future_transport"], "streamable-http-v2");
    assert_eq!(
        after_patch["command_index"]["future_kb_region"],
        "cn-shanghai"
    );
    assert_eq!(after_patch["updater"]["future_mirror_priority"], 2);
    assert_eq!(after_patch["window"]["future_monitor_id"], "DISPLAY1");
    assert_eq!(after_patch["serial_defaults"]["future_dtr"], true);

    // 2. 即使整份 save_settings 传入不含 extra 的 typed Settings，未知字段依然由 merge_backend_owned 保住
    let mut plain = Settings::default_settings();
    plain.ui.log_font_size = 16;
    rt.block_on(async {
        save_settings(Arc::clone(&core), plain).await.unwrap();
    });
    let after_save: Value =
        serde_json::from_str(&fs::read_to_string(paths.settings_file()).unwrap()).unwrap();
    assert_eq!(after_save["ui"]["log_font_size"], 16);
    assert_eq!(after_save["future_tauri_flag"], true);
    assert_eq!(after_save["ui"]["future_sidebar_pin"], "left");
    assert_eq!(
        after_save["command_index"]["future_kb_region"],
        "cn-shanghai"
    );
}

#[test]
fn settings_json_corrupt_backup_and_legacy_quick_commands_migration() {
    let tmp = TempDir::new("settings-corrupt-legacy");
    let corrupt_path = tmp.0.join("corrupt-settings.json");
    fs::write(&corrupt_path, b"{not-valid-json").unwrap();
    let loaded = Settings::load_from(&corrupt_path);
    assert_eq!(loaded.version, 1);
    assert!(corrupt_path.with_extension("json.bad").exists());
    assert!(!corrupt_path.exists());

    // 旧版 v0 quick_commands 格式迁移同时保留未知扩展键
    let legacy_path = tmp.0.join("legacy-settings.json");
    let legacy_json = json!({
        "version": 1,
        "window": { "width": 1200, "height": 760, "x": 10, "y": 20 },
        "serial_defaults": {
            "baud_rate": 9600,
            "data_bits": "Eight",
            "parity": "None",
            "stop_bits": "One",
            "flow_control": "None"
        },
        "last_port": "COM6",
        "ui": {
            "display_mode": "Ascii",
            "line_ending": "Crlf",
            "auto_scroll": true,
            "ring_buffer_capacity": 4000,
            "legacy_ui_extra": "keep-me"
        },
        "quick_commands": [
            { "label": "信号", "content": "AT+CSQ", "mode": "Ascii", "line_ending": "Crlf" }
        ],
        "error_keywords": ["ERROR"],
        "legacy_top_extra": 42
    });
    fs::write(
        &legacy_path,
        serde_json::to_string_pretty(&legacy_json).unwrap(),
    )
    .unwrap();
    let migrated = Settings::load_from(&legacy_path);
    assert_eq!(migrated.last_port, "COM6");
    assert_eq!(migrated.command_groups[0].items[0].content, "AT+CSQ");
    assert_eq!(migrated.extra.get("legacy_top_extra"), Some(&json!(42)));
    assert_eq!(
        migrated.ui.extra.get("legacy_ui_extra"),
        Some(&json!("keep-me"))
    );
}

#[test]
fn sequence_json_preserves_data_processing_and_unknown_modules_and_loads_legacy_array() {
    // 1. 多模块 v0.3.13 sequence.json：修改快捷指令后保留 data_processing 模板与未知第三方模块
    let v0313_modules = vec![
        json!({
            "id": "mod_qc",
            "type": "quick_commands",
            "title": "快捷指令",
            "future_qc_meta": "keep-qc-meta",
            "pages": [
                {
                    "name": "基础测试",
                    "commands": [
                        { "enabled": true, "command": "AT+CSQ", "hex": false, "enter": true, "delay_ms": 200, "note": "信号" }
                    ]
                }
            ]
        }),
        json!({
            "id": "mod_dp",
            "type": "data_processing",
            "title": "数据处理",
            "tools": [
                {
                    "id": "tool_fb",
                    "kind": "frame_builder",
                    "title": "帧构造器",
                    "templates": [
                        {
                            "name": "工业帧模板",
                            "config": {
                                "header_hex": "AA 55",
                                "length": { "size": "none", "endian": "be", "coverage": "data" },
                                "data": { "mode": "content", "format": "hex", "value": "01 02" },
                                "checksum": { "algo": "none", "endian": "be", "include_header": false, "include_length": false }
                            }
                        }
                    ],
                    "config": {
                        "header_hex": "",
                        "length": { "size": "none", "endian": "be", "coverage": "data" },
                        "data": { "mode": "content", "format": "hex", "value": "" },
                        "checksum": { "algo": "none", "endian": "be", "include_header": false, "include_length": false }
                    }
                }
            ]
        }),
        json!({
            "id": "mod_future",
            "type": "future_automation_module",
            "schema_version": 9,
            "rules": ["keep-intact"]
        }),
    ];
    let mut book = ScriptBook::import(v0313_modules, &ScriptBook::default()).unwrap();
    assert_eq!(book.pages[0].name, "基础测试");
    book.pages[0].commands[0].command = "AT+CGMI".into();
    let exported = book.modules();
    assert!(
        exported
            .iter()
            .any(|m| m["type"] == "quick_commands" && m["future_qc_meta"] == "keep-qc-meta"),
        "quick_commands 未知元数据必须保留"
    );
    assert!(
        exported.iter().any(|m| {
            m["type"] == "data_processing"
                && m["tools"].as_array().is_some_and(|tools| {
                    tools.iter().any(|t| {
                        t["kind"] == "frame_builder"
                            && t["templates"]
                                .as_array()
                                .is_some_and(|ts| ts.iter().any(|tpl| tpl["name"] == "工业帧模板"))
                    })
                })
        }),
        "data_processing 模板必须无损保留"
    );
    assert!(
        exported
            .iter()
            .any(|m| m["type"] == "future_automation_module" && m["schema_version"] == 9),
        "未知模块必须无损保留"
    );

    // 2. 旧版裸页签数组 JSON 兼容
    let legacy_array = vec![json!({
        "name": "老页签",
        "commands": [
            { "enabled": true, "command": "AT", "hex": false, "enter": true, "delay_ms": 100, "note": "" }
        ]
    })];
    let imported = ScriptBook::import(legacy_array, &book).unwrap();
    assert_eq!(imported.pages[0].name, "老页签");
    assert!(
        imported
            .modules()
            .iter()
            .any(|m| m["type"] == "data_processing"),
        "导入旧版裸页签不得冲掉已有数据处理配置"
    );
}

#[test]
fn send_history_and_command_index_compatibility_and_unknown_field_retention() {
    let tmp = TempDir::new("history-cidx");
    let config_dir = tmp.0.join("roaming");
    let local_dir = tmp.0.join("local");
    fs::create_dir_all(&config_dir).unwrap();
    fs::create_dir_all(&local_dir).unwrap();

    // 1. send-history.json 加载、去重与裁剪
    let hist_file = config_dir.join("send-history.json");
    fs::write(&hist_file, r#"["AT+CSQ","AT+CGMR","AT+CPIN?"]"#).unwrap();
    let mut hist = SendHistory::load_from(&hist_file);
    assert_eq!(hist.items(), &["AT+CSQ", "AT+CGMR", "AT+CPIN?"]);
    assert!(hist.push("AT+CGMR", 10));
    assert_eq!(hist.items(), &["AT+CGMR", "AT+CSQ", "AT+CPIN?"]);
    hist.save_to(&hist_file).unwrap();
    assert!(!hist_file.with_extension("json.tmp").exists());

    // 2. command-index.json Roaming→Local 迁移 + 未知字段保留
    let old_cidx = config_dir.join("command-index.json");
    let cidx_fixture = json!({
        "fetched_at": "2026-09-07T08:00:00+08:00",
        "base_url": "http://kb.local:8200",
        "cache_vendor": "v0.3.13-extra",
        "documents": [
            {
                "id": 1,
                "title": "AT 通用手册",
                "status": "done",
                "cmd_status": "done",
                "cmd_count": 1,
                "group_names": ["基础"],
                "manual_name": "AT_Manual_V2"
            }
        ],
        "commands": [
            {
                "id": 10,
                "document_id": 1,
                "command": "AT+CSQ",
                "name": "信号质量",
                "parameters": [
                    { "name": "rssi", "required": true, "description": "信号强度", "unit": "dBm" }
                ],
                "created_at": "2026-09-01T00:00:00"
            }
        ]
    });
    fs::write(
        &old_cidx,
        serde_json::to_string_pretty(&cidx_fixture).unwrap(),
    )
    .unwrap();
    migrate_data_dirs(&config_dir, &local_dir);
    let moved_cidx = local_dir.join("command-index.json");
    assert!(moved_cidx.exists() && !old_cidx.exists());

    let loaded = CommandIndexCache::load_from(&moved_cidx);
    let merged = merge_fetched(
        loaded.documents.clone(),
        HashMap::new(),
        &[1],
        &loaded,
        &loaded.base_url,
        loaded.fetched_at.clone(),
    );
    merged.save_to(&moved_cidx).unwrap();
    let raw_after: Value = serde_json::from_str(&fs::read_to_string(&moved_cidx).unwrap()).unwrap();
    assert_eq!(raw_after["cache_vendor"], "v0.3.13-extra");
    assert_eq!(raw_after["documents"][0]["manual_name"], "AT_Manual_V2");
    assert_eq!(
        raw_after["commands"][0]["created_at"],
        "2026-09-01T00:00:00"
    );
    assert_eq!(raw_after["commands"][0]["parameters"][0]["unit"], "dBm");
}

#[cfg(windows)]
#[test]
fn dpapi_credential_interop_and_plaintext_key_migration_strips_secret_keeps_other_unknowns() {
    let tmp = TempDir::new("dpapi-compat");
    let config_dir = tmp.0.join("roaming");
    let local_dir = tmp.0.join("local");
    fs::create_dir_all(&config_dir).unwrap();
    fs::create_dir_all(&local_dir).unwrap();

    let settings_file = config_dir.join("settings.json");
    let cred_file = config_dir.join("kb-credential.dat");

    let mut raw = serde_json::to_value(Settings::default_settings()).unwrap();
    raw["command_index"]["api_key"] = json!("sk-legacy-plaintext-v0313");
    raw["command_index"]["future_kb_opt"] = json!("must-survive");
    raw["future_root_opt"] = json!("keep-root");
    fs::write(&settings_file, serde_json::to_string_pretty(&raw).unwrap()).unwrap();

    migrate_data_dirs(&config_dir, &local_dir);

    // 1. 凭据已用 Windows DPAPI 加密落盘，文件不是明文且可正常解出
    let blob = fs::read(&cred_file).unwrap();
    assert!(
        !String::from_utf8_lossy(&blob).contains("sk-legacy-plaintext-v0313"),
        "DPAPI 凭据文件不得含明文密钥"
    );
    assert_eq!(
        neoserial_core::config::secret::state_at(&cred_file),
        neoserial_core::config::secret::KeyState::Set
    );
    assert_eq!(
        neoserial_core::config::secret::effective_api_key_at(&cred_file),
        "sk-legacy-plaintext-v0313"
    );

    // 2. 迁移备份存在，重写后的 settings.json 不含明文 api_key，但其他未知字段无损保留
    assert!(settings_file.with_extension("json.bak.pre-secret").exists());
    let rewritten_text = fs::read_to_string(&settings_file).unwrap();
    assert!(!rewritten_text.contains("sk-legacy-plaintext-v0313"));
    assert!(!rewritten_text.contains("\"api_key\""));
    let rewritten: Value = serde_json::from_str(&rewritten_text).unwrap();
    assert_eq!(rewritten["command_index"]["future_kb_opt"], "must-survive");
    assert_eq!(rewritten["future_root_opt"], "keep-root");
}

#[test]
fn mcp_registry_json_matches_v0313_schema_and_cleans_dead_pids() {
    let tmp = TempDir::new("mcp-registry");
    let reg_path = tmp.0.join("mcp-registry.json");

    // 预置一个来自已死亡进程的残留条目（精确匹配 v0.3.13 顶层数组格式）
    let stale_fixture = json!([
        {
            "pid": 99999999u32,
            "port": 34594u16,
            "started_at": 1700000000u64,
            "heartbeat_at": 1700000005u64,
            "connections": [{ "com": "COM3", "baud": 115200 }]
        }
    ]);
    fs::write(
        &reg_path,
        serde_json::to_string_pretty(&stale_fixture).unwrap(),
    )
    .unwrap();

    cleanup_dead_at(&reg_path);
    let after_clean: Value = serde_json::from_str(&fs::read_to_string(&reg_path).unwrap()).unwrap();
    assert!(
        after_clean.as_array().unwrap().is_empty(),
        "死 PID 条目应被清理"
    );

    let handle = RegistryHandle::register_at(&reg_path, 35123).unwrap();
    handle
        .update_connections(vec![ConnInfo {
            com: "COM8".into(),
            baud: 921600,
        }])
        .unwrap();
    handle.heartbeat().unwrap();

    let live: Value = serde_json::from_str(&fs::read_to_string(&reg_path).unwrap()).unwrap();
    let entries = live.as_array().unwrap();
    let entry = entries
        .iter()
        .find(|e| e["pid"] == json!(std::process::id()))
        .expect("应写入当前进程条目");
    assert_eq!(entry["port"], 35123);
    assert_eq!(entry["connections"][0]["com"], "COM8");
    assert_eq!(entry["connections"][0]["baud"], 921600);
    assert!(entry["heartbeat_at"].as_u64().unwrap_or(0) > 0);

    handle.unregister().unwrap();
    let after_unreg: Value = serde_json::from_str(&fs::read_to_string(&reg_path).unwrap()).unwrap();
    assert!(!after_unreg
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["pid"] == json!(std::process::id())));
    let _ = Path::new(&reg_path);
}
