//! 只在主动切换时使用本机一次性事件。普通启动不等待、不抢占、不轮询端口。
//! 用户数据走 shared 文件，切换只协调监听器启停，不传递凭据、串口或 MCP 会话。
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static SWITCHING: AtomicBool = AtomicBool::new(false);
struct Guard;
impl Guard {
    fn enter() -> Result<Self, String> {
        SWITCHING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .map(|_| Self)
            .map_err(|_| "正在切换版本，请稍候".into())
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        SWITCHING.store(false, Ordering::Release);
    }
}
pub fn switching() -> bool {
    SWITCHING.load(Ordering::Acquire)
}

#[cfg(windows)]
mod local {
    use super::Duration;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::*;

    pub struct Event(OwnedHandle);
    impl Event {
        pub fn get(name: &str, create: bool) -> Option<Self> {
            let name: Vec<u16> = format!(r"Local\NeoSerial.{name}")
                .encode_utf16()
                .chain([0])
                .collect();
            // 名称来自固定前缀、端口和本次请求的随机值；句柄仅由 OwnedHandle 释放。
            let raw = unsafe {
                if create {
                    CreateEventW(std::ptr::null(), 1, 0, name.as_ptr())
                } else {
                    OpenEventW(
                        SYNCHRONIZATION_SYNCHRONIZE | EVENT_MODIFY_STATE,
                        0,
                        name.as_ptr(),
                    )
                }
            };
            if raw.is_null() {
                None
            } else {
                Some(Self(unsafe { OwnedHandle::from_raw_handle(raw) }))
            }
        }
        pub fn signal(&self) {
            unsafe {
                SetEvent(self.0.as_raw_handle());
            }
        }
        pub fn wait(&self, other: &Event, timeout: Duration) -> Result<(), String> {
            let handles = [self.0.as_raw_handle(), other.0.as_raw_handle()];
            // 两个句柄在等待期间都由调用方持有。
            match unsafe {
                WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout.as_millis() as u32)
            } {
                WAIT_OBJECT_0 => Ok(()),
                WAIT_TIMEOUT => Err("另一版未及时响应，已取消切换".into()),
                _ => Err(
                    "另一版无法接管 MCP，请确认两版启用了 MCP 且端口相同，或选择同时打开".into(),
                ),
            }
        }
    }
}
#[cfg(not(windows))]
mod local {
    pub struct Event;
    impl Event {
        pub fn get(_: &str, _: bool) -> Option<Self> {
            None
        }
        pub fn signal(&self) {}
        pub fn wait(&self, _: &Self, _: super::Duration) -> Result<(), String> {
            Err("仅支持 Windows".into())
        }
    }
}
pub use local::Event;
pub fn mark_owner(native: bool, port: u16) -> Option<Event> {
    Event::get(&format!("Mcp.{port}.{native}"), true)
}
pub fn occupied(port: u16) -> String {
    for (native, label) in [(true, "原生版 GPUI"), (false, "经典版 Tauri")] {
        if Event::get(&format!("Mcp.{port}.{native}"), false).is_some() {
            return format!("MCP 端口 {port} 正由{label}使用。请在该版本停止 MCP 或从托盘退出，再选择「重新尝试启动」。");
        }
    }
    format!("MCP 端口 {port} 被其他程序占用或系统限制。请释放端口后重试，或修改端口并同步更新 Agent 地址。")
}

const PREFIX: &str = "--neoserial-switch=";
pub struct Request {
    id: u128,
    pub port: u16,
    ready: Event,
    proceed: Event,
    accepted: Event,
    failed: Event,
}
impl Request {
    fn events(id: u128, port: u16, create: bool) -> Option<Self> {
        let get = |part: &str| Event::get(&format!("Switch.{id:032x}.{port}.{part}"), create);
        Some(Self {
            id,
            port,
            ready: get("ready")?,
            proceed: get("go")?,
            accepted: get("accepted")?,
            failed: get("failed")?,
        })
    }
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Option<Self> {
        args.into_iter().find_map(|arg| {
            let (nonce, port) = arg.strip_prefix(PREFIX)?.split_once(':')?;
            if nonce.len() != 32 {
                return None;
            }
            let id = u128::from_str_radix(nonce, 16).ok()?;
            Self::events(id, port.parse().ok()?, false)
        })
    }

    // 目标版已经启动并拥有可用窗口后才确认，避免源进程因另一版崩溃或启动过慢退出。
    pub fn receive(
        self,
        enabled: bool,
        configured: u16,
        running: Option<u16>,
        start: impl FnOnce() -> Result<u16, String> + Send + 'static,
    ) {
        let Ok(guard) = Guard::enter() else {
            self.failed.signal();
            return;
        };
        if self.port != 0 && (!enabled || configured != self.port || running.is_some()) {
            self.failed.signal();
            return;
        }
        std::thread::spawn(move || {
            let _guard = guard;
            self.ready.signal();
            if self
                .proceed
                .wait(&self.failed, Duration::from_secs(12))
                .is_err()
            {
                return;
            }
            if self.port == 0 || start() == Ok(self.port) {
                self.accepted.signal();
            } else {
                self.failed.signal();
            }
        });
    }
}

/// 源进程只有在目标就绪且成功监听后才可退出。失败时尽量恢复原监听地址。
pub fn transfer(
    port: Option<u16>,
    launch: impl FnOnce(String) -> Result<(), String>,
    validate: impl FnOnce() -> Result<(), String>,
    stop: impl FnOnce() -> Result<(), String>,
    restore: impl FnOnce() -> Result<u16, String>,
) -> Result<(), String> {
    let _guard = Guard::enter()?;
    let request =
        Request::events(rand::random(), port.unwrap_or(0), true).ok_or("无法创建切换通知")?;
    launch(format!("{PREFIX}{:032x}:{}", request.id, request.port))?;
    request
        .ready
        .wait(&request.failed, Duration::from_secs(20))?;
    let prepare = validate().and_then(|_| if port.is_some() { stop() } else { Ok(()) });
    if let Err(error) = prepare {
        request.failed.signal();
        return Err(error);
    }
    request.proceed.signal();
    if let Err(error) = request
        .accepted
        .wait(&request.failed, Duration::from_secs(8))
    {
        request.failed.signal();
        if let Some(port) = port {
            match restore() {
                Ok(active) if active == port => {
                    return Err(format!("{error}。原 MCP 服务已恢复。"))
                }
                _ => return Err(format!("{error}。请在设置中确认端口 {port} 的服务状态。")),
            }
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Mutex;

    #[test]
    fn switch_receiver() {
        let Ok(arg) = std::env::var("NEOSERIAL_TEST_SWITCH") else {
            return;
        };
        let req = Request::from_args([arg]).unwrap();
        let port = req.port;
        let mode = std::env::var("NEOSERIAL_TEST_MODE").unwrap();
        req.receive(mode != "disabled", port, None, move || {
            if mode == "failure" {
                return Err("simulate failure".into());
            }
            let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
            let actual = listener.local_addr().unwrap().port();
            assert_eq!(actual, port);
            Ok(actual)
        });
        for _ in 0..300 {
            if !switching() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("target did not complete");
    }

    #[test]
    fn switch_keeps_source_on_rejection_restores_on_failure_and_passes_exact_port() {
        let bin = std::env::var_os("NEOSERIAL_TEST_COUNTERPART")
            .unwrap_or_else(|| std::env::current_exe().unwrap().into_os_string());
        for mode in ["disabled", "failure", "success"] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let owner = Mutex::new(Some(listener));
            let mut child = None;
            let result = transfer(
                Some(port),
                |arg| {
                    child = Some(
                        std::process::Command::new(&bin)
                            .args([
                                "--exact",
                                "shared::handoff::tests::switch_receiver",
                                "--quiet",
                            ])
                            .env("NEOSERIAL_TEST_SWITCH", arg)
                            .env("NEOSERIAL_TEST_MODE", mode)
                            .spawn()
                            .unwrap(),
                    );
                    Ok(())
                },
                || Ok(()),
                || {
                    assert_ne!(mode, "disabled");
                    owner.lock().unwrap().take();
                    Ok(())
                },
                || {
                    assert_eq!(mode, "failure");
                    *owner.lock().unwrap() = Some(TcpListener::bind(("127.0.0.1", port)).unwrap());
                    Ok(port)
                },
            );
            assert!(child.unwrap().wait().unwrap().success());
            assert_eq!(result.is_ok(), mode == "success", "{result:?}");
            assert_eq!(owner.lock().unwrap().is_some(), mode != "success");
        }
        assert!(Request::from_args(["--neoserial-switch=bad:34594".to_string()]).is_none());
        assert!(!switching());
    }
}
