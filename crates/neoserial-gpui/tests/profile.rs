//! P02 开发环境隔离测试。
//!
//! 固定输入 `X:\fixture\gpui`(开发)与 `X:\fixture\stable`(模拟正式根),
//! 覆盖审查报告(review-P01-P02.md 第 1 节)的全部失败场景:
//! - 未创建的正式根子目录 / 已创建的正式根子目录
//! - 大小写不同的目录别名(`NEOSERIAL` vs `neoserial`)
//! - 点段路径别名(`other\..\neoserial\cache`)
//! - 自定义正式根(NEOSERIAL_DATA_DIR)与开发根相同
//! - 正式缓存根(%LOCALAPPDATA%\neoserial)下的子目录
//! - 独立目录应正常接受
//! - LOCALAPPDATA 为相对路径时的默认根拒绝
//!
//! 测试通过参数注入配置根，不修改进程的启动环境。

use neoserial_gpui::dev_profile::{DevProfile, FormalRoots};
use std::path::PathBuf;

/// 固定夹具:开发根。
fn dev_root() -> String {
    r"X:\fixture\gpui".to_string()
}

/// 固定夹具:模拟正式根(Roaming 配置)。
fn stable_root() -> String {
    r"X:\fixture\stable".to_string()
}

/// 标准模式正式根集合:Roaming 配置根 + Local 缓存根(未创建也参与保护)。
fn standard_formal_roots() -> Vec<String> {
    vec![
        r"X:\formal\roaming\neoserial".to_string(), // config_dir
        r"X:\formal\local\neoserial".to_string(),   // local_dir
    ]
}

/// 自定义模式:NEOSERIAL_DATA_DIR 显式指定的正式根。
fn custom_formal_root() -> String {
    r"X:\formal\custom-stable".to_string()
}

#[test]
fn dev_profile_uses_distinct_root() {
    let dev =
        DevProfile::new_checked(&dev_root(), &standard_formal_roots()).expect("开发配置应构建成功");
    assert_eq!(dev.data_dir.to_string_lossy(), dev_root());
    assert_ne!(dev.data_dir.to_string_lossy(), stable_root());
}

#[test]
fn dev_profile_disables_mcp_updates_and_auto_connect() {
    let dev =
        DevProfile::new_checked(&dev_root(), &standard_formal_roots()).expect("开发配置应构建成功");
    assert!(!dev.mcp_enabled, "开发配置必须关闭 MCP 服务");
    assert!(!dev.updates_enabled, "开发配置必须关闭自动更新");
    assert!(!dev.auto_connect_enabled, "开发配置必须关闭自动连接");
    assert!(
        !dev.registry_custom_path,
        "开发配置不得写入正式 MCP 注册文件"
    );
}

#[test]
fn dev_profile_instance_identity_differs_from_stable() {
    let dev =
        DevProfile::new_checked(&dev_root(), &standard_formal_roots()).expect("开发配置应构建成功");
    // 正式 Tauri 版单实例标识为 com.neoserial.app
    // (src-tauri/src/config/mod.rs APP_IDENTIFIER),
    // 开发版必须使用独立标识,避免与正式版互相唤醒/抢占。
    assert_eq!(dev.instance_id, "neoserial-gpui-dev");
    assert_ne!(dev.instance_id, "com.neoserial.app");
    assert_ne!(dev.instance_id, "neoserial");
}

#[test]
fn same_root_as_formal_is_rejected() {
    // stable_root 即清单中的正式根:相同 → 拒绝
    let mut roots = standard_formal_roots();
    roots.push(stable_root());
    let err = DevProfile::new_checked(&stable_root(), &roots).expect_err("相同根必须被拒绝");
    assert!(
        err.contains("正式"),
        "错误信息应说明与正式版冲突,实际:{err}"
    );
    // 审查场景:自定义正式根与开发根相同
    let custom = custom_formal_root();
    let err = DevProfile::new_checked(&custom, std::slice::from_ref(&custom))
        .expect_err("与自定义正式根相同必须被拒绝");
    assert!(
        err.contains("正式"),
        "错误信息应说明与正式版冲突,实际:{err}"
    );
}

#[test]
fn dev_root_nested_inside_formal_root_is_rejected() {
    // 审查场景 1:正式 Roaming 根尚未创建,选择其子目录 → 拒绝
    // (未创建的正式根同样参与比较)
    let roots = standard_formal_roots();
    let err = DevProfile::new_checked(r"X:\formal\roaming\neoserial\cache", &roots)
        .expect_err("未创建正式根的子目录必须被拒绝");
    assert!(
        err.contains("正式"),
        "错误信息应说明与正式版冲突,实际:{err}"
    );

    // 审查场景 2:正式缓存根(local)下的 logs 子目录 → 拒绝
    let err = DevProfile::new_checked(r"X:\formal\local\neoserial\logs", &roots)
        .expect_err("正式缓存根的子目录必须被拒绝");
    assert!(
        err.contains("正式"),
        "错误信息应说明与正式缓存冲突,实际:{err}"
    );

    // 嵌套(双向):开发根之下包含正式根也拒绝
    let err =
        DevProfile::new_checked(r"X:\formal", &roots).expect_err("包含正式根的父目录必须被拒绝");
    assert!(
        err.contains("正式"),
        "错误信息应说明与正式版冲突,实际:{err}"
    );
}

#[test]
fn case_and_dot_segment_aliases_of_formal_root_are_rejected() {
    let roots = standard_formal_roots();
    // 审查场景:目录大小写不同的正式根别名
    let err = DevProfile::new_checked(r"X:\formal\ROAMING\NEOSERIAL\cache", &roots)
        .expect_err("大小写别名必须被拒绝");
    assert!(
        err.contains("正式"),
        "错误信息应说明与正式版冲突,实际:{err}"
    );

    // 审查场景:点段路径别名 other\..\neoserial\cache
    let err = DevProfile::new_checked(r"X:\formal\roaming\other\..\neoserial\cache", &roots)
        .expect_err("点段别名必须被拒绝");
    assert!(
        err.contains("正式"),
        "错误信息应说明与正式版冲突,实际:{err}"
    );

    // Verbatim 前缀别名
    let err = DevProfile::new_checked(r"\\?\X:\formal\roaming\neoserial\cache", &roots)
        .expect_err("verbatim 前缀别名必须被拒绝");
    assert!(
        err.contains("正式"),
        "错误信息应说明与正式版冲突,实际:{err}"
    );
}

#[test]
fn unrooted_and_empty_paths_are_rejected() {
    for bad in ["", "  ", "relative\\path", "X:"] {
        assert!(
            DevProfile::new_checked(bad, &standard_formal_roots()).is_err(),
            "非绝对目录输入应被拒绝:{bad:?}"
        );
    }
}

#[test]
fn independent_dev_dir_is_accepted() {
    // 审查场景:独立同级 dev 目录 → 接受
    let dev = DevProfile::new_checked(r"X:\formal\dev", &standard_formal_roots())
        .expect("独立目录应被接受");
    assert_eq!(dev.data_dir.to_string_lossy(), r"X:\formal\dev");
}

#[test]
fn formal_root_discovery_covers_uncreated_and_all_modes() {
    // FormalRoots::discover 收集完整正式根清单:
    // Roaming 配置根、Local 缓存根、NEOSERIAL_DATA_DIR 自定义根。
    // 未创建的根也必须参与比较(不能只收集 exists 的)。
    let temp = temp_dir(line!());
    let roaming = temp.join("roaming");
    let local = temp.join("local");
    let custom = temp.join("custom-stable");
    // 全部未创建
    std::fs::create_dir_all(&roaming).unwrap();
    std::fs::create_dir_all(&local).unwrap();

    let roots = FormalRoots::discover(
        Some(roaming.to_string_lossy().to_string()),
        Some(local.to_string_lossy().to_string()),
        Some(custom.to_string_lossy().to_string()),
    );
    let collected: Vec<String> = roots
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    assert!(
        collected.contains(&custom.to_string_lossy().to_string()),
        "自定义正式根(NEOSERIAL_DATA_DIR)必须进入保护清单,实际:{collected:?}"
    );
    assert!(
        collected.contains(&roaming.join("neoserial").to_string_lossy().to_string()),
        "Roaming 配置根必须进入保护清单,实际:{collected:?}"
    );
    assert!(
        collected.contains(&local.join("neoserial").to_string_lossy().to_string()),
        "Local 缓存根必须进入保护清单,实际:{collected:?}"
    );

    // 清理
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn default_root_with_relative_localappdata_is_rejected_or_safe() {
    // 审查场景:LOCALAPPDATA 为相对路径,未指定开发根
    // → 拒绝(不得返回相对路径,也不得静默换到别的绝对路径)
    let roots = FormalRoots::discover(None, Some("relative".to_string()), None);
    let err = DevProfile::resolve_default_root("relative", &roots)
        .expect_err("相对 LOCALAPPDATA 必须被拒绝");
    assert!(
        err.contains("绝对") || err.contains("LOCALAPPDATA"),
        "错误应说明相对路径问题,实际:{err}"
    );
}

#[test]
fn default_root_is_local_appdata_neoserial_gpui_dev() {
    // 默认根解析:注入 LOCALAPPDATA,不读环境变量
    let temp = temp_dir(line!());
    let local = temp.join("local");
    let roaming = temp.join("roaming");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::create_dir_all(&roaming).unwrap();

    let roots = FormalRoots::discover(
        Some(roaming.to_string_lossy().to_string()),
        Some(local.to_string_lossy().to_string()),
        None,
    );
    let dev = DevProfile::resolve_default_root(&local.to_string_lossy(), &roots)
        .expect("默认根应解析成功");
    assert!(
        dev.data_dir.ends_with("neoserial-gpui-dev"),
        "默认根应带 neoserial-gpui-dev 标记:{:?}",
        dev.data_dir
    );
    assert!(dev.data_dir.is_absolute(), "默认根必须是绝对路径");
    // 默认根不得与正式根相同或嵌套
    assert_ne!(
        dev.data_dir,
        local.join("neoserial"),
        "默认根不得等于正式缓存根"
    );

    // 显式环境变量优先:注入显式开发根,结果必须用它
    let explicit = temp.join("explicit-dev");
    let dev = DevProfile::resolve_default_root_with_override(
        Some(explicit.to_string_lossy().to_string()),
        local.to_string_lossy().to_string(),
        &roots,
    )
    .expect("显式开发根应被采用");
    assert_eq!(dev.data_dir, explicit);

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn path_occupied_by_file_is_rejected() {
    // 审查建议:路径被普通文件占用 → 拒绝
    let temp = temp_dir(line!());
    let occupied = temp.join("occupied-file");
    std::fs::write(&occupied, b"not a dir").unwrap();
    let roots: Vec<String> = vec![];
    let err = DevProfile::new_checked(&occupied.to_string_lossy(), &roots)
        .expect_err("被文件占用的路径必须被拒绝");
    assert!(!err.is_empty(), "错误信息非空");
    let _ = std::fs::remove_file(&occupied);
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn occupied_default_root_is_rejected_by_the_same_validator() {
    let local = temp_dir(line!());
    let occupied = local.join("neoserial-gpui-dev");
    std::fs::write(&occupied, b"keep").unwrap();
    let roots = FormalRoots::default();
    let result = DevProfile::resolve_default_root(&local.to_string_lossy(), &roots);
    let _ = std::fs::remove_dir_all(&local);
    assert!(result.is_err(), "默认目录也要在解析时拒绝普通文件");
}

#[test]
fn portable_sibling_is_an_independent_dev_root() {
    let temp = temp_dir(line!());
    std::fs::write(temp.join("neoserial.portable"), b"").unwrap();
    let dev = temp.join("data-dev");
    let result = DevProfile::new_checked(&dev.to_string_lossy(), &[]);
    let _ = std::fs::remove_dir_all(&temp);
    assert_eq!(result.unwrap().data_dir, dev);
}

#[test]
fn real_alias_tree_is_rejected() {
    // 现存目录真实别名(大小写 + 点段)的临时树测试:
    // 正式根已创建,开发目录用别名指进去 → 拒绝
    let temp = temp_dir(line!());
    let formal = temp.join("formal-root");
    std::fs::create_dir_all(&formal).unwrap();
    let roots = vec![formal.to_string_lossy().to_string()];
    let base = temp.to_string_lossy().to_string();
    for alias in ["FORMAL-ROOT", "formal-root\\.", ".\\formal-root"] {
        let candidate = format!("{base}\\{alias}");
        let result = DevProfile::new_checked(&candidate, &roots);
        // 大小写别名与点段别名在现存目录上都必须被拒绝
        assert!(result.is_err(), "现存正式目录的别名必须被拒绝:{candidate}");
    }
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn no_writes_to_formal_roots_when_rejected() {
    // 哨兵验证:被拒绝的构造不得在模拟正式根写入任何内容。
    // 写入哨兵后带重试地等它对 read_dir 可见(Windows 目录枚举存在
    // 元数据延迟,裸 read 可能读到空,造成 before/after 假不等)。
    let temp = temp_dir(line!());
    let formal = temp.join("formal-sentinel");
    std::fs::create_dir_all(&formal).unwrap();
    std::fs::write(formal.join("sentinel.txt"), b"keep").unwrap();
    let list_dir = |p: &std::path::Path| -> Vec<String> {
        std::fs::read_dir(p)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect()
    };
    let mut before = list_dir(&formal);
    for _ in 0..50 {
        if before.len() == 1 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        before = list_dir(&formal);
    }
    assert_eq!(before.len(), 1, "哨兵文件应可见:{before:?}");
    let roots = vec![formal.to_string_lossy().to_string()];
    // 各种被拒绝的形态
    assert!(DevProfile::new_checked(&formal.to_string_lossy(), &roots).is_err());
    assert!(DevProfile::new_checked(&formal.join("child").to_string_lossy(), &roots).is_err());
    let after = list_dir(&formal);
    assert_eq!(before, after, "拒绝时不得写入模拟正式根");
    let _ = std::fs::remove_dir_all(&temp);
}

/// 每个测试单独创建临时目录。
/// tag 取调用处的 line!(),保证每个测试拿到独立目录
/// (函数体内的 line!() 展开为定义行,会让所有调用者共享同一目录,
/// 并行测试互相 remove_dir_all 造成假失败)。
fn temp_dir(tag: u32) -> PathBuf {
    let unique = format!("neoserial-gpui-test-{}-{tag}", std::process::id());
    let base = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&base).unwrap();
    base
}
