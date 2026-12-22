use neoserial_core::{
    buffer::rx_history::RxHistory,
    config::settings::{FlowControl, Settings},
    connection::{ConnectionHandle, WriteCommand},
    services::{
        config,
        connection::{self, WindowPort},
        send, sequence,
    },
    AppCore, CorePolicy, NoopEventSink, NoopHostBridge, StoragePaths,
};
use serde_json::json;
use std::{
    fs,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, RwLock,
    },
};

fn core() -> Arc<AppCore> {
    let path = std::env::temp_dir().join(format!(
        "neoserial-settings-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    fs::create_dir(&path).unwrap();
    AppCore::new(
        StoragePaths::isolated(path),
        CorePolicy::dev_isolated(),
        tokio::runtime::Handle::current(),
        Arc::new(NoopEventSink),
        Arc::new(NoopHostBridge),
    )
}

#[tokio::test]
async fn gpui_mcp_default_port_is_separate_and_old_default_migrates_only_once() {
    let core = core();
    let paths = core.paths.clone();
    let path = paths.settings_file();
    let open = || {
        AppCore::new(
            paths.clone(),
            CorePolicy::dev_isolated(),
            tokio::runtime::Handle::current(),
            Arc::new(NoopEventSink),
            Arc::new(NoopHostBridge),
        )
    };
    for (old_port, expected) in [(34594, 34694), (35200, 35200)] {
        let mut doc = json!(Settings::default_settings());
        doc["mcp"] = json!({"port":old_port, "auto_start":false, "future":123});
        doc["ui"]["background_mode"] = json!(true);
        fs::write(&path, doc.to_string()).unwrap();
        let upgraded = open();
        let settings = config::get_settings(&upgraded).unwrap();
        assert_eq!(settings.mcp.port, expected);
        assert_eq!(Settings::load_from(&path).mcp.port, expected);
        assert!(!settings.mcp.auto_start);
        assert!(settings.ui.background_mode);
        assert_eq!(settings.mcp.extra["future"], 123);
        config::patch_settings_impl(&upgraded, &json!({"mcp":{"port":34594}})).unwrap();
        assert_eq!(config::get_settings(&open()).unwrap().mcp.port, 34594);
    }
    assert_eq!(config::get_settings(&core).unwrap().mcp.port, 34694);
    let mut doc = json!(Settings::default_settings());
    doc.as_object_mut().unwrap().remove("mcp");
    fs::write(&path, doc.to_string()).unwrap();
    assert_eq!(config::get_settings(&open()).unwrap().mcp.port, 34694);
    fs::remove_dir_all(paths.config_dir).unwrap();
}

#[tokio::test]
async fn mcp_close_choice_survives_stale_settings_and_toggling_from_either_page() {
    let core = core();
    let stale = config::get_settings(&core).unwrap();
    assert!(!stale.mcp.background_prompt_answered);
    config::save_mcp_close_choice(&core, true).unwrap();
    assert!(core.background_mode());
    let mut stale = stale;
    stale.mcp.gpui_port_migrated = false;
    config::save_settings(core.clone(), stale).await.unwrap();
    assert!(!core.background_mode());
    for enabled in [true, false] {
        config::commit_dialog(
            core.clone(),
            json!({"ui":{"background_mode":enabled}}),
            None,
        )
        .await
        .unwrap();
        let saved = Settings::load_from(&core.paths.settings_file());
        assert_eq!(saved.ui.background_mode, enabled);
        assert!(saved.mcp.background_prompt_answered && saved.mcp.gpui_port_migrated);
        assert!(saved.mcp.auto_start);
    }
    fs::remove_dir_all(&core.paths.config_dir).unwrap();
}

#[tokio::test]
async fn disconnected_and_reassigned_windows_cannot_send_or_reset() {
    let core = core();
    let (tx, rx) = crossbeam_channel::bounded(4);
    let handle = ConnectionHandle {
        running: Arc::new(AtomicBool::new(true)),
        tx_bytes: Arc::new(AtomicU64::new(7)),
        rx_bytes: Arc::new(AtomicU64::new(3)),
        exit: Arc::new((Mutex::new(true), Condvar::new())),
        write_tx: tx,
        port: "COM71".into(),
        baud: 115200,
        rx_history: Arc::new(RxHistory::with_conn_id(64, "new".into())),
        window_label: Arc::new(RwLock::new("win-1".into())),
        line_index: Arc::new(AtomicU64::new(0)),
        mcp_origin: Arc::new(AtomicBool::new(false)),
        flow_control: FlowControl::None,
        status_port: None,
    };
    core.connections
        .lock()
        .unwrap()
        .insert("COM71".into(), handle);
    let active = WindowPort {
        port: "COM71".into(),
        label: "win-1".into(),
        conn_id: "new".into(),
    };
    let path = core.paths.config_dir.join("payload.bin");
    fs::write(&path, b"must-not-send").unwrap();
    for stale in [
        WindowPort {
            label: "main".into(),
            ..active.clone()
        },
        WindowPort {
            conn_id: "old".into(),
            ..active.clone()
        },
    ] {
        assert!(connection::reset_stats(&core, &stale).is_err());
        assert!(send::send(&core, "AT".into(), "Crlf", false, &stale).is_err());
        assert!(send::send_file(
            core.clone(),
            path.to_string_lossy().to_string(),
            stale.clone()
        )
        .await
        .is_err());
        let row = sequence::SequenceCommand {
            enabled: true,
            command: "AT".into(),
            hex: false,
            enter: true,
            delay_ms: 0,
        };
        assert!(sequence::run_for_window(&core, vec![row], 1, 0, &stale).is_err());
    }
    assert!(rx.is_empty());
    assert!(core.sequences.lock().unwrap().is_empty());
    assert_eq!(
        core.connections.lock().unwrap()["COM71"]
            .tx_bytes
            .load(Ordering::SeqCst),
        7
    );
    assert_eq!(
        send::send(&core, "AT".into(), "Crlf", false, &active).unwrap(),
        4
    );
    assert!(matches!(rx.try_recv().unwrap(),WriteCommand::SendSilent(b) if b==b"AT\r\n"));
    connection::reset_stats(&core, &active).unwrap();
    assert_eq!(
        core.connections.lock().unwrap()["COM71"]
            .tx_bytes
            .load(Ordering::SeqCst),
        0
    );
    connection::disconnect_port(&core, "COM71").unwrap();
    assert!(send::send(&core, "AT".into(), "Crlf", false, &active).is_err());
    fs::remove_dir_all(&core.paths.config_dir).unwrap();
}

#[tokio::test]
async fn commit_validation_and_preset_preserve_existing_custom_colors() {
    let core = core();
    for patch in [
        json!({"mcp":{"port":2}}),
        json!({"mcp":{"port":70000}}),
        json!({"ui":{"sms_default_smsc":"abc"}}),
        json!({"command_index":{"base_url":"file:///test"}}),
    ] {
        assert!(config::commit_dialog(core.clone(), patch, None)
            .await
            .is_err());
    }
    assert!(!core.paths.settings_file().exists());
    let legacy = json!({"primary":"#416AC7","radius":"12","future-color":"#123456"});
    config::patch_settings_impl(
        &core,
        &json!({"presets":{"theme":"custom","custom_theme":legacy}}),
    )
    .unwrap();
    config::commit_dialog(
        core.clone(),
        json!({"presets":{"theme":"preset-2"},"ui":{"log_font_size":19}}),
        None,
    )
    .await
    .unwrap();
    let saved = Settings::load_from(&core.paths.settings_file());
    assert_eq!(saved.ui.log_font_size, 19);
    assert_eq!(saved.presets.theme, "preset-2");
    assert_eq!(json!(saved.presets.custom_theme), legacy);
    fs::remove_dir_all(&core.paths.config_dir).unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn failed_apply_rolls_back_credential_and_settings_without_leaking_key() {
    let core = core();
    let path = core.paths.credential_file();
    let key = "m07-local-fixture-only";
    config::commit_dialog(
        core.clone(),
        json!({"ui":{"log_font_size":17}}),
        Some(key.into()),
    )
    .await
    .unwrap();
    assert!(!fs::read_to_string(core.paths.settings_file())
        .unwrap()
        .contains(key));
    assert!(!json!(config::get_settings(&core).unwrap())
        .to_string()
        .contains(key));
    let encrypted = fs::read(&path).unwrap();
    assert!(!encrypted.windows(key.len()).any(|x| x == key.as_bytes()));
    let tmp = core.paths.settings_file().with_extension("json.tmp");
    fs::create_dir(&tmp).unwrap();
    for changed in ["another-test-value", ""] {
        assert!(config::commit_dialog(
            core.clone(),
            json!({"ui":{"log_font_size":20}}),
            Some(changed.into())
        )
        .await
        .is_err());
        assert_eq!(fs::read(&path).unwrap(), encrypted);
        assert_eq!(config::get_settings(&core).unwrap().ui.log_font_size, 17);
    }
    fs::remove_dir(tmp).unwrap();
    config::commit_dialog(core.clone(), json!({}), Some(String::new()))
        .await
        .unwrap();
    assert!(!path.exists());
    fs::remove_dir_all(&core.paths.config_dir).unwrap();
}
