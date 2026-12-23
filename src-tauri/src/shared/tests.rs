use super::*;
use serde_json::json;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "neo-share-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn open(&self) -> Store {
        Store::open(
            self.0.join("common"),
            &self.0.join("classic"),
            &self.0.join("native"),
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn book(a: &str, b: &str) -> Value {
    json!([{"type":"quick_commands","id":"quick_commands","name":"快捷指令","pages":[{"name":"A","commands":[{"command":a},{"command":b}]}]}])
}
#[test]
fn migrate_two_profiles_and_keep_both_when_they_differ() {
    let f = Fixture::new();
    for (name, cmd) in [("classic", "one"), ("native", "two")] {
        fs::create_dir(f.0.join(name)).unwrap();
        fs::write(f.0.join(name).join(SEQUENCE), book(cmd, "same").to_string()).unwrap();
        fs::write(
            f.0.join(name).join(HISTORY),
            json!([cmd, "same"]).to_string(),
        )
        .unwrap();
    }
    let db = f.open();
    let data = db.read_sequence().unwrap();
    assert_eq!(data[0]["pages"][0]["commands"][0]["command"], "one");
    assert_eq!(data[0]["pages"][1]["commands"][0]["command"], "two");
    assert_eq!(db.history().unwrap().len(), 3);
    assert_eq!(f.open().read_sequence().unwrap(), data);
    assert!(db.root.join("backup/native/sequence.json").is_file());
}
#[test]
fn concurrent_different_rows_merge_and_same_row_is_recoverable() {
    let f = Fixture::new();
    let a = f.open();
    let b = f.open();
    let base = book("a", "b");
    a.save_sequence(&json!([]), &base).unwrap();
    a.save_sequence(&base, &book("c", "b")).unwrap();
    let result = b.save_sequence(&base, &book("a", "d")).unwrap();
    assert_eq!(result, book("c", "d"));
    assert!(a.save_sequence(&base, &book("other", "b")).is_err());
    assert_eq!(a.read_sequence().unwrap(), result);
    let path = fs::read_dir(a.root.join("conflicts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap(),
        book("other", "b")
    );
}
#[test]
fn broken_shared_data_cannot_be_replaced_by_a_default() {
    let f = Fixture::new();
    let db = f.open();
    fs::write(db.root.join(SEQUENCE), "{bad").unwrap();
    assert!(db.save_sequence(&json!([]), &book("a", "b")).is_err());
    assert_eq!(fs::read_to_string(db.root.join(SEQUENCE)).unwrap(), "{bad");
}
#[test]
fn preferences_are_whitelisted() {
    let v = json!({"mcp":{"port":99},"updater":{"ignored_version":"2"},"serial_defaults":{"baud_rate":9600},"ui":{"background_mode":true},"command_index":{"api_key":"must not leave the app"},"presets":{"theme":"dark","baud_rates":[1200]}});
    let p = preferences(&v);
    assert!(p.get("ui").is_none() && p.get("mcp").is_none() && p.get("updater").is_none());
    assert!(p["command_index"].get("api_key").is_none());
    assert!(p["presets"].get("theme").is_none());
    assert_eq!(p["serial_defaults"]["baud_rate"], 9600);
}

#[test]
fn peer_writer() {
    let Ok(dir) = std::env::var("NEOSERIAL_FIXTURE_PEER") else {
        return;
    };
    let root = PathBuf::from(dir);
    assert!(root
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("neo-share-"));
    let db = Store::open(
        root.join("common"),
        &root.join("classic"),
        &root.join("native"),
    )
    .unwrap();
    let label = std::env::var("NEOSERIAL_FIXTURE_SIDE").unwrap();
    let target = if label == "a" {
        book("A", "b")
    } else {
        book("a", "B")
    };
    db.save_sequence(&book("a", "b"), &target).unwrap();
    let mut h = SendHistory::default();
    for i in 0..18 {
        db.update_history(&mut h, |items| {
            items.push(&format!("{label}{i}"), 200);
        })
        .unwrap();
    }
}
#[test]
fn cross_process_edits_and_monitor() {
    let f = Fixture::new();
    let db = f.open();
    db.save_sequence(&json!([]), &book("a", "b")).unwrap();
    let mut monitor = Monitor::default();
    assert_eq!(monitor.changes(&db), [true; 3]);
    assert_eq!(monitor.changes(&db), [false; 3]);
    let mut peers = ["a", "b"].map(|label| {
        let bin = match std::env::var_os("NEOSERIAL_TEST_COUNTERPART") {
            Some(bin) if label == "b" => PathBuf::from(bin),
            _ => std::env::current_exe().unwrap(),
        };
        std::process::Command::new(bin)
            .args(["--exact", "shared::tests::peer_writer", "--quiet"])
            .env("NEOSERIAL_FIXTURE_PEER", &f.0)
            .env("NEOSERIAL_FIXTURE_SIDE", label)
            .spawn()
            .unwrap()
    });
    for child in &mut peers {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(db.history().unwrap().len(), 36);
    assert_eq!(db.read_sequence().unwrap(), book("A", "B"));
    assert_eq!(monitor.changes(&db), [true, true, false]);
    assert_eq!(monitor.changes(&db), [false; 3]);
}
#[test]
#[cfg(windows)]
fn credentials_stay_encrypted_and_bound_to_the_chosen_address() {
    let f = Fixture::new();
    for (name, endpoint, key) in [
        ("classic", "https://a.invalid", "fake-key-a"),
        ("native", "https://b.invalid", "fake-key-b"),
    ] {
        let path = f.0.join(name);
        fs::create_dir(&path).unwrap();
        let mut settings = Settings::default_settings();
        settings.command_index.base_url = endpoint.to_string();
        settings.save_to(&path.join("settings.json")).unwrap();
        secret::set_user_key_at(&path.join(KEY), key).unwrap();
    }
    let db = f.open();
    assert!(db.root.join("backup/native/kb-credential.dat").is_file());
    assert!(db.root.join("backup/classic/kb-credential.dat").is_file());
    assert_eq!(db.key_for("https://a.invalid"), "fake-key-a");
    assert!(db.key_for("https://b.invalid").is_empty());
    let mut s = Settings::default_settings();
    db.refresh(&mut s).unwrap();
    let mut changed = s.clone();
    changed.command_index.base_url = "https://b.invalid".to_string();
    changed.mcp.port = 36202;
    changed.ui.background_mode = true;
    changed.serial_defaults.baud_rate = 9600;
    db.commit(&s, &mut changed, Some("fake-key-new"), |_| Ok(()))
        .unwrap();
    assert!(db.key_for("https://a.invalid").is_empty());
    assert_eq!(db.key_for("https://b.invalid"), "fake-key-new");
    assert!(!fs::read_to_string(db.root.join(PREFS))
        .unwrap()
        .contains("fake-key-"));
    let other = f.open();
    db.refresh(&mut s).unwrap();
    assert_eq!(s.serial_defaults.baud_rate, 9600);
    assert_eq!(s.command_index.base_url, "https://b.invalid");
    assert_ne!(s.mcp.port, 36202);
    assert!(!s.ui.background_mode);
    assert!(other
        .commit(&s, &mut s.clone(), Some(""), |_| Err(io::Error::other(
            "full"
        )))
        .is_err());
    assert_eq!(other.key_for("https://b.invalid"), "fake-key-new");
    other
        .commit(&s, &mut s.clone(), Some(""), |_| Ok(()))
        .unwrap();
    assert!(db.key_for("https://b.invalid").is_empty());
}
#[test]
fn switch_checks_running_work_and_keeps_ports_by_default() {
    assert!(switch::guard(true, &[], true).is_err());
    let ports = vec!["COM7".to_string()];
    assert!(switch::guard(false, &ports, false).is_err());
    assert!(switch::guard(false, &ports, true).is_ok());
    assert!(switch::guard(false, &[], false).is_ok());
    assert!(switch::compatible("0.4.0"));
    assert!(switch::compatible("0.5.1"));
    assert!(!switch::compatible("0.3.14"));
    assert!(!switch::compatible("0.4.0-beta.3"));
}

#[test]
fn templates_with_same_name_are_both_kept_and_portable_paths_cannot_overlap() {
    let f = Fixture::new();
    assert!(Store::open(
        f.0.join("classic"),
        &f.0.join("classic"),
        &f.0.join("native")
    )
    .is_err());
    for (name, header) in [("classic", "00"), ("native", "01")] {
        let dir = f.0.join(name);
        fs::create_dir(&dir).unwrap();
        let t = json!([{"id":"data_processing","type":"data_processing","tools":[{"kind":"frame_builder","templates":[{"name":"frame","config":{"header_hex":header}}]}]}]);
        fs::write(dir.join(SEQUENCE), t.to_string()).unwrap();
    }
    let db = f.open();
    let doc = db.read_sequence().unwrap();
    let items = doc[0]["tools"][0]["templates"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_ne!(items[0]["name"], items[1]["name"]);
    assert!(db.protected_path(&db.sequence_path()));
    assert!(!db.protected_path(&db.root.join("my-backup.json")));
}
#[test]
fn detect_installed_peers_without_launching_them() {
    for native in [true, false] {
        let status = switch::info(native, None, vec![], false);
        println!("target native={native} version={:?}", status.version);
        assert_eq!(
            status.compatible,
            status.version.as_deref().is_some_and(switch::compatible)
        );
    }
}

// 独立进程运行时可以用另一分支编译的同名测试程序作为对端。
#[test]
fn peer_preferences() {
    let Ok(dir) = std::env::var("NEOSERIAL_FIXTURE_PREFS") else {
        return;
    };
    let root = PathBuf::from(dir);
    assert!(root
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("neo-share-"));
    let db = Store::open(
        root.join("common"),
        &root.join("classic"),
        &root.join("native"),
    )
    .unwrap();
    let mut settings = Settings::default_settings();
    db.refresh(&mut settings).unwrap();
    assert_eq!(settings.error_keywords, ["SYNTHETIC"]);
    assert_eq!(db.key_for("https://kb.invalid"), "test-only-value");
    let mut next = settings.clone();
    next.presets.baud_rates.push(87654);
    db.commit(&settings, &mut next, None, |_| Ok(())).unwrap();
}
#[test]
#[cfg(windows)]
fn application_pair_roundtrip() {
    let f = Fixture::new();
    let db = f.open();
    let classic = Settings::default_settings();
    let mut next = classic.clone();
    next.error_keywords = vec!["SYNTHETIC".into()];
    next.command_index.base_url = "https://kb.invalid".into();
    db.commit(&classic, &mut next, Some("test-only-value"), |_| Ok(()))
        .unwrap();
    let bin = std::env::var_os("NEOSERIAL_TEST_COUNTERPART")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_exe().unwrap());
    let status = std::process::Command::new(bin)
        .args(["--exact", "shared::tests::peer_preferences", "--quiet"])
        .env("NEOSERIAL_FIXTURE_PREFS", &f.0)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(db.refresh(&mut next).unwrap());
    assert!(next.presets.baud_rates.contains(&87654));
    assert_eq!(next.mcp.port, classic.mcp.port);
}

#[test]
fn switch_can_only_release_the_confirmed_idle_connection() {
    let mut info = switch::info(false, None, vec!["COM7".into()], false);
    assert!(switch::check_release(&info, "a").is_err());
    info.release_id = Some("b".into());
    assert!(switch::check_release(&info, "a").is_err());
    assert_eq!(switch::check_release(&info, "b").unwrap(), "COM7");
    info.busy = true;
    assert!(switch::check_release(&info, "b").is_err());
    info.busy = false;
    info.ports.push("COM8".into());
    assert!(switch::check_release(&info, "b").is_err());
}

#[test]
fn unsafe_or_ambiguous_shared_snapshots_do_not_overwrite_data() {
    let f = Fixture::new();
    let db = f.open();
    let base = book("a", "b");
    db.save_sequence(&json!([]), &base).unwrap();
    let mut invalid = base.clone();
    invalid[0]["pages"][0]["commands"][0]["enabled"] = json!("wrong");
    assert!(db.save_sequence(&base, &invalid).is_err());
    assert_eq!(db.read_sequence().unwrap(), base);
    let invalid_tools = json!([{"id":"data_processing","type":"data_processing","tools":[false]}]);
    assert!(db.save_sequence(&base, &invalid_tools).is_err());
    assert_eq!(db.read_sequence().unwrap(), base);
    assert!(db.save_sequence(&base, &json!([])).is_err());
    assert_eq!(db.read_sequence().unwrap(), base);
}

#[test]
fn concurrent_preferences_merge_and_conflict_copy_excludes_credentials() {
    let f = Fixture::new();
    let db = f.open();
    let base = Settings::default_settings();
    let mut a = base.clone();
    let mut b = base.clone();
    a.serial_defaults.baud_rate = 9600;
    b.error_keywords = vec!["keyword".into()];
    db.commit(&base, &mut a, None, |_| Ok(())).unwrap();
    db.commit(&base, &mut b, None, |_| Ok(())).unwrap();
    assert_eq!(b.serial_defaults.baud_rate, 9600);
    let mut stale = base.clone();
    stale.serial_defaults.baud_rate = 230400;
    assert!(db.commit(&base, &mut stale, None, |_| Ok(())).is_err());
    let path = fs::read_dir(db.root.join("conflicts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let conflict = parse(&fs::read(path).unwrap()).unwrap();
    assert!(conflict.get("credential").is_none());
    assert_eq!(conflict["serial_defaults"]["baud_rate"], 230400);
    assert_eq!(
        db.read(PREFS).unwrap()["serial_defaults"]["baud_rate"],
        9600
    );
}
