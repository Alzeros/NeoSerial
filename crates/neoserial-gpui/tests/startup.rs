//! 在隔离的工作目录里启动真实程序。拒绝时必须在创建目录和初始化窗口之前退出。
#![cfg(windows)]

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DATA_VAR: &str = if cfg!(feature = "gpui-release") {
    "NEOSERIAL_GPUI_DATA"
} else {
    "NEOSERIAL_GPUI_DEV_DATA"
};
const PROFILE_NAME: &str = if cfg!(feature = "gpui-release") {
    "neoserial-gpui"
} else {
    "neoserial-gpui-dev"
};

struct Fixture(PathBuf);

#[test]
fn packaged_binary_uses_windows_gui_subsystem() {
    use std::io::{Read, Seek, SeekFrom};
    let mut exe = fs::File::open(env!("CARGO_BIN_EXE_neoserial-gpui")).unwrap();
    // e_lfanew 指向 PE 签名，其后依次为 20 字节文件头与可选头。
    let mut offset = [0; 4];
    exe.seek(SeekFrom::Start(0x3c)).unwrap();
    exe.read_exact(&mut offset).unwrap();
    let pe = u32::from_le_bytes(offset) as u64;
    exe.seek(SeekFrom::Start(pe + 4 + 20 + 68)).unwrap();
    let mut subsystem = [0; 2];
    exe.read_exact(&mut subsystem).unwrap();
    let gui = cfg!(feature = "gpui-release") || !cfg!(debug_assertions);
    assert_eq!(u16::from_le_bytes(subsystem), if gui { 2 } else { 3 });
}

impl Fixture {
    fn new(name: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "neoserial-p02-{}-{nonce}-{name}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("sentinel"), b"keep").unwrap();
        Self(dir)
    }

    fn junction(&self, target: &Path) -> PathBuf {
        let alias = self.0.join("alias");
        let result = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:TEST_ALIAS -Target $env:TEST_TARGET | Out-Null"])
            .env("TEST_ALIAS", &alias)
            .env("TEST_TARGET", target)
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            alias.canonicalize().unwrap(),
            target.canonicalize().unwrap()
        );
        alias
    }

    fn app(&self) -> Command {
        let mut app = Command::new(env!("CARGO_BIN_EXE_neoserial-gpui"));
        app.current_dir(&self.0)
            .env("APPDATA", self.0.join("roaming"))
            .env("LOCALAPPDATA", self.0.join("local"))
            .env_remove("NEOSERIAL_DATA_DIR")
            .env_remove("NEOSERIAL_GPUI_DEV_DATA")
            .env_remove("NEOSERIAL_GPUI_DATA")
            .env("NEOSERIAL_GPUI_MCP", "0")
            .env("NEOSERIAL_GPUI_DEV_MCP", "0")
            .creation_flags(0x08000000)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        app
    }

    fn expect_rejected(&self, app: &mut Command) {
        let before = inventory(&self.0);
        let mut child = app.spawn().unwrap();
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(10) || inventory(&self.0) != before {
                // 错误放行时可能进入 GUI 事件循环。只终止本测试创建的子进程。
                let _ = child.kill();
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(fs::read(self.0.join("sentinel")).unwrap(), b"keep");
        assert_eq!(inventory(&self.0), before, "启动失败时不得改写模拟目录");
        assert_eq!(
            out.status.code(),
            Some(2),
            "stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stderr).contains(PROFILE_NAME));
    }
}

fn inventory(dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        paths.push(entry.path());
        if entry.file_type().unwrap().is_dir() && !entry.path().is_symlink() {
            paths.extend(inventory(&entry.path()));
        }
    }
    paths.sort();
    paths
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let alias = self.0.join("alias");
        if alias.symlink_metadata().is_ok() {
            let _ = fs::remove_dir(alias);
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn rejects_other_gpui_profile_before_creating_directories() {
    let f = Fixture::new("profile-overlap");
    let other = if cfg!(feature = "gpui-release") {
        "neoserial-gpui-dev"
    } else {
        "neoserial-gpui"
    };
    f.expect_rejected(
        f.app()
            .env(DATA_VAR, f.0.join("local").join(other).join("nested")),
    );
    let shared = f.0.join("shared");
    f.expect_rejected(
        f.app()
            .env("NEOSERIAL_GPUI_DATA", &shared)
            .env("NEOSERIAL_GPUI_DEV_DATA", &shared),
    );
}

#[test]
fn junction_to_formal_root_rejects_missing_child() {
    let f = Fixture::new("junction");
    let stable = f.0.join("formal");
    fs::create_dir(&stable).unwrap();
    let alias = f.junction(&stable);
    f.expect_rejected(
        f.app()
            .env("NEOSERIAL_DATA_DIR", &stable)
            .env(DATA_VAR, alias.join("new-cache")),
    );
}

#[test]
fn junction_to_parent_of_missing_formal_root() {
    let f = Fixture::new("future");
    let parent = f.0.join("parent");
    fs::create_dir(&parent).unwrap();
    let alias = f.junction(&parent);
    f.expect_rejected(
        f.app()
            .env("NEOSERIAL_DATA_DIR", parent.join("Stable"))
            .env(DATA_VAR, alias.join("stable")),
    );
}

#[test]
fn relative_custom_root_uses_process_working_directory() {
    let f = Fixture::new("custom");
    f.expect_rejected(
        f.app()
            .env("NEOSERIAL_DATA_DIR", "relative-stable")
            .env(DATA_VAR, f.0.join(r"relative-stable\new")),
    );
}

#[test]
fn absent_appdata_protects_legacy_working_directory_fallback() {
    let f = Fixture::new("fallback");
    f.expect_rejected(
        f.app()
            .env_remove("APPDATA")
            .env(DATA_VAR, f.0.join(r"neoserial\new")),
    );
}

#[test]
fn separate_portable_marker_protects_its_data_tree() {
    let f = Fixture::new("portable");
    let portable = f.0.join("portable");
    fs::create_dir(&portable).unwrap();
    fs::write(portable.join("neoserial.portable"), b"").unwrap();
    f.expect_rejected(f.app().env(DATA_VAR, portable.join(r"data\new")));
}

#[test]
fn junction_cannot_hide_a_portable_data_tree() {
    let f = Fixture::new("portable-alias");
    let portable = f.0.join("portable");
    let data = portable.join("data");
    fs::create_dir_all(&data).unwrap();
    fs::write(portable.join("neoserial.portable"), b"").unwrap();
    let alias = f.junction(&data);
    f.expect_rejected(f.app().env(DATA_VAR, alias.join("new")));
}

#[test]
fn broken_junction_is_not_treated_as_an_uncreated_directory() {
    let f = Fixture::new("dangling");
    let target = f.0.join("old");
    fs::create_dir(&target).unwrap();
    let alias = f.junction(&target);
    fs::remove_dir(&target).unwrap();
    let candidate = alias.join("child");
    assert!(neoserial_gpui::DevProfile::new_checked(&candidate.to_string_lossy(), &[]).is_err());
    f.expect_rejected(f.app().env(DATA_VAR, &candidate));
}

#[test]
fn portable_sibling_through_junction_is_valid() {
    let f = Fixture::new("valid");
    let parent = f.0.join("portable");
    fs::create_dir(&parent).unwrap();
    fs::write(parent.join("neoserial.portable"), b"").unwrap();
    let alias = f.junction(&parent);
    let candidate = alias.join("data-dev");
    let formal = parent.join("data").to_string_lossy().into_owned();
    let profile =
        neoserial_gpui::DevProfile::new_checked(&candidate.to_string_lossy(), &[formal]).unwrap();
    assert_eq!(profile.data_dir, candidate);
    assert!(!candidate.exists(), "校验阶段不创建目录");
}

#[test]
fn cannot_fall_back_when_default_root_is_occupied() {
    let f = Fixture::new("default");
    let occupied = f.0.join("local").join(PROFILE_NAME);
    fs::create_dir(occupied.parent().unwrap()).unwrap();
    fs::write(&occupied, b"keep").unwrap();
    f.expect_rejected(&mut f.app());
    assert_eq!(fs::read(occupied).unwrap(), b"keep");
}
