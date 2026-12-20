//! Windows 原生资源编译脚本（图标 ID=1 + VS_VERSION_INFO）。
//!
//! 严禁在此再次嵌入应用程序清单（RT_MANIFEST）：`gpui 0.3.0` 已默认内嵌
//! `PerMonitorV2` + `SegmentHeap` + `ComCtl32 v6` 清单。

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=resources/neoserial.rc");
    println!("cargo:rerun-if-changed=resources/icon.ico");
    println!("cargo:rerun-if-env-changed=NEOSERIAL_GPUI_UPDATE_ENDPOINTS");
    println!("cargo:rerun-if-env-changed=NEOSERIAL_GPUI_UPDATE_PUBKEY");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let major = std::env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "0".into());
    let minor = std::env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "1".into());
    let patch = std::env::var("CARGO_PKG_VERSION_PATCH").unwrap_or_else(|_| "0".into());
    let ver_str = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".into());

    let macros = [
        format!("NEOSERIAL_VER_MAJOR={major}"),
        format!("NEOSERIAL_VER_MINOR={minor}"),
        format!("NEOSERIAL_VER_PATCH={patch}"),
        format!("NEOSERIAL_VER_STR=\"{ver_str}.0\""),
    ];
    let include_dirs = ["resources"];

    embed_resource::compile(
        "resources/neoserial.rc",
        embed_resource::ParamsMacrosAndIncludeDirs(&macros, &include_dirs),
    )
    .manifest_optional()
    .expect("编译 NeoSerial GPUI Windows 图标与版本资源失败");
}
