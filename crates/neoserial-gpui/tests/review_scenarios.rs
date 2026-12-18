//! 通过参数注入复核首轮审查中的目录选择规则，所有目录来自临时树。
//! 真实程序的子进程环境、退出码和创建目录行为在 startup.rs 验证。

use neoserial_gpui::dev_profile::{DevProfile, FormalRoots};
use std::path::PathBuf;

#[test]
fn review_table_scenarios_all_fixed() {
    let temp = temp_dir(line!());
    let roaming = temp.join("roaming");
    let local = temp.join("local");
    let prod = roaming.join("neoserial");
    let custom = temp.join("custom-stable");
    std::fs::create_dir_all(&roaming).unwrap();
    std::fs::create_dir_all(&local).unwrap();

    // 正式根集合与 main 装配同源:discover(appdata, local, custom_data_dir)
    let appdata_s = roaming.to_string_lossy().to_string();
    let local_s = local.to_string_lossy().to_string();
    let custom_s = custom.to_string_lossy().to_string();

    // 建立第二阶段目录(existing 场景用)
    std::fs::create_dir_all(&prod).unwrap();
    std::fs::create_dir_all(&custom).unwrap();
    std::fs::create_dir_all(local.join("neoserial")).unwrap();

    let roots_custom = FormalRoots::discover(
        Some(appdata_s),
        Some(local_s.clone()),
        Some(custom_s.clone()),
    );

    // 场景 1:自定义正式根与显式开发根都为同一临时 custom-stable → 拒绝
    assert!(
        DevProfile::new_checked(&custom_s, &roots_v(&roots_custom)).is_err(),
        "场景1:自定义正式根与开发根相同必须拒绝"
    );

    // 场景 2:开发目录为正式缓存根下的 logs → 拒绝
    let logs_dir = local.join("neoserial").join("logs");
    assert!(
        DevProfile::new_checked(&logs_dir.to_string_lossy(), &roots_v(&roots_custom)).is_err(),
        "场景2:正式缓存根下的子目录必须拒绝"
    );

    // 场景 3:正式 Roaming 根未创建时选择其子目录 → 拒绝
    // (用未创建的 roaming 变体)
    let roaming2 = temp.join("roaming2"); // 未创建
    let roots2 = FormalRoots::discover(
        Some(roaming2.to_string_lossy().to_string()),
        Some(local_s.clone()),
        None,
    );
    let uncreated_child = roaming2.join("neoserial").join("cache");
    assert!(
        DevProfile::new_checked(&uncreated_child.to_string_lossy(), &roots_v(&roots2)).is_err(),
        "场景3:未创建正式根的子目录必须拒绝"
    );

    // 场景 4:正式 Roaming 根存在且大小写相同的别名子目录 → 拒绝
    let upper = roaming.join("NEOSERIAL").join("cache");
    assert!(
        DevProfile::new_checked(&upper.to_string_lossy(), &roots_v(&roots_custom)).is_err(),
        "场景4:大小写别名必须拒绝"
    );

    // 场景 5:点段别名 other\..\neoserial\cache → 拒绝
    let dots = roaming
        .join("other")
        .join("..")
        .join("neoserial")
        .join("cache");
    assert!(
        DevProfile::new_checked(&dots.to_string_lossy(), &roots_v(&roots_custom)).is_err(),
        "场景5:点段别名必须拒绝"
    );

    // 场景 6:LOCALAPPDATA=relative,未指定开发根 → 拒绝(不得返回相对路径)
    let roots_rel = FormalRoots::discover(None, Some("relative".to_string()), None);
    assert!(
        DevProfile::resolve_default_root("relative", &roots_rel).is_err(),
        "场景6:相对 LOCALAPPDATA 必须拒绝"
    );

    // 场景 7:独立的同级 dev 目录 → 接受
    let dev = temp.join("dev");
    assert!(
        DevProfile::new_checked(&dev.to_string_lossy(), &roots_v(&roots_custom)).is_ok(),
        "场景7:独立 dev 目录应接受"
    );

    let _ = std::fs::remove_dir_all(&temp);
}

/// FormalRoots → Vec<String>(new_checked 的参数形态)。
fn roots_v(roots: &FormalRoots) -> Vec<String> {
    roots
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect()
}

#[test]
fn injected_explicit_override_takes_precedence() {
    let temp = temp_dir(line!());
    let explicit = temp.join("explicit-dev-root");
    let roots = FormalRoots::discover(None, None, None);
    let dev = DevProfile::resolve_default_root_with_override(
        Some(explicit.to_string_lossy().to_string()),
        "C:\\nonexistent-local".to_string(),
        &roots,
    )
    .expect("显式覆盖应成功");
    assert_eq!(dev.data_dir, explicit);

    // LOCALAPPDATA 相对路径 + 无覆盖 → 拒绝
    let err = DevProfile::resolve_default_root_with_override(None, "relative".to_string(), &roots)
        .expect_err("相对 LOCALAPPDATA 无覆盖时必须拒绝");
    assert!(!err.is_empty());
    let _ = std::fs::remove_dir_all(&temp);
}

/// 测试用临时目录(独立命名,避免并行冲突)。
/// tag 取调用处 line!(),保证每个测试独立目录。
fn temp_dir(tag: u32) -> PathBuf {
    let unique = format!("neoserial-gpui-review-{}-{tag}", std::process::id());
    let base = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&base).unwrap();
    base
}
