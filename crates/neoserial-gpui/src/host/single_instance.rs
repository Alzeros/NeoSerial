//! Windows 单实例互斥量与命名管道二次启动唤醒。
//!
//! 隔离原则（计划第 8.1 节）：
//! - 互斥量名 `Local\NeoSerial.{instance_id}.{data_dir_hash}`
//! - 管道名 `\\.\pipe\NeoSerial.{instance_id}.{data_dir_hash}`
//! - 开发版 `instance_id = "neoserial-gpui-dev"`，与 Tauri 正式版 `com.neoserial.app` 绝不冲突；
//! - 不同数据目录的并行测试互不抢占，同一数据目录的重复双击启动必定触发唤醒并快速退出。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::HostEvent;

/// 单实例抢占结果。
pub enum AcquireOutcome {
    /// 当前进程是主实例：持有互斥量并已启动管道监听，收到二次唤醒时经 `rx` 通知 `AppHub`。
    Primary {
        guard: SingleInstanceGuard,
        rx: async_channel::Receiver<HostEvent>,
    },
    /// 已有主实例在运行：已尝试经命名管道唤醒主实例，当前进程应立即正常退出（exit 0）。
    SecondaryNotified { woken: bool },
}

/// 主实例守卫：Drop 或 `shutdown()` 时停止管道监听并释放互斥量。
pub struct SingleInstanceGuard {
    scope_key: String,
    #[cfg(windows)]
    mutex_raw: isize,
    stop: Arc<AtomicBool>,
    pipe_name: String,
    listener: Option<JoinHandle<()>>,
}

impl SingleInstanceGuard {
    pub fn scope_key(&self) -> &str {
        &self.scope_key
    }

    pub fn shutdown(&mut self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        #[cfg(windows)]
        {
            // 发送一次本地连接唤醒阻塞中的 ConnectNamedPipe，保证监听线程瞬时干净退出。
            let _ = wake_pipe_once(&self.pipe_name, b"{\"action\":\"shutdown\"}\n");
        }
        if let Some(handle) = self.listener.take() {
            let _ = handle.join();
        }
        #[cfg(windows)]
        if self.mutex_raw != 0 {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(
                    windows::Win32::Foundation::HANDLE(self.mutex_raw as *mut _),
                );
            }
            self.mutex_raw = 0;
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 根据 `instance_id` 和规范化数据目录生成稳定且可安全放进 Win32 对象名的作用域键。
pub fn compute_scope_key(instance_id: &str, data_dir: &Path) -> String {
    let canonical = data_dir
        .canonicalize()
        .unwrap_or_else(|_| data_dir.to_path_buf());
    let raw = canonical.to_string_lossy();
    let stripped = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix(r"\\.\"))
        .unwrap_or(&raw);
    let normalized = stripped.replace('/', "\\").to_ascii_lowercase();
    let digest = Sha256::digest(format!("{instance_id}|{normalized}").as_bytes());
    let mut hash_hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hash_hex, "{b:02x}");
    }
    let clean_id: String = instance_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{clean_id}.{hash_hex}")
}

/// 尝试抢占单实例互斥量；若已存在主实例则向其命名管道发送唤醒请求。
pub fn acquire(
    instance_id: &str,
    data_dir: &Path,
    launch_args: Vec<String>,
) -> Result<AcquireOutcome, String> {
    let scope_key = compute_scope_key(instance_id, data_dir);
    let mutex_name = format!(r"Local\NeoSerial.{scope_key}");
    let pipe_name = format!(r"\\.\pipe\NeoSerial.{scope_key}");

    #[cfg(windows)]
    {
        acquire_windows(scope_key, mutex_name, pipe_name, launch_args)
    }
    #[cfg(not(windows))]
    {
        let _ = (mutex_name, launch_args);
        let (_tx, rx) = async_channel::unbounded();
        Ok(AcquireOutcome::Primary {
            guard: SingleInstanceGuard {
                scope_key,
                stop: Arc::new(AtomicBool::new(false)),
                pipe_name,
                listener: None,
            },
            rx,
        })
    }
}

#[cfg(windows)]
fn acquire_windows(
    scope_key: String,
    mutex_name: String,
    pipe_name: String,
    launch_args: Vec<String>,
) -> Result<AcquireOutcome, String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;

    let wide_name = HSTRING::from(&mutex_name);
    let handle = unsafe { CreateMutexW(None, false, &wide_name) }
        .map_err(|e| format!("创建单实例互斥量失败 ({mutex_name}): {e}"))?;
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;

    if already_exists {
        unsafe {
            let _ = CloseHandle(handle);
        }
        let payload = serde_json::json!({
            "action": "activate",
            "args": launch_args,
        })
        .to_string()
            + "\n";
        let woken =
            wake_pipe_with_retry(&pipe_name, payload.as_bytes(), Duration::from_millis(1500));
        return Ok(AcquireOutcome::SecondaryNotified { woken });
    }

    let (tx, rx) = async_channel::unbounded::<HostEvent>();
    let stop = Arc::new(AtomicBool::new(false));
    // 在返回前先创建首个命名管道实例，消除“主实例已拿锁但管道未就绪”的竞态窗口。
    let initial_pipe = create_pipe_instance(&pipe_name)?;
    let initial_raw = initial_pipe.0 as isize;

    let stop_bg = Arc::clone(&stop);
    let pipe_bg = pipe_name.clone();
    let listener = std::thread::Builder::new()
        .name("neoserial-single-inst".into())
        .spawn(move || {
            run_pipe_server(initial_raw, || create_pipe_instance(&pipe_bg), stop_bg, tx);
        })
        .map_err(|e| {
            unsafe {
                let _ = CloseHandle(initial_pipe);
                let _ = CloseHandle(handle);
            }
            format!("启动单实例唤醒监听线程失败: {e}")
        })?;

    Ok(AcquireOutcome::Primary {
        guard: SingleInstanceGuard {
            scope_key,
            mutex_raw: handle.0 as isize,
            stop,
            pipe_name,
            listener: Some(listener),
        },
        rx,
    })
}

#[cfg(windows)]
fn create_pipe_instance(pipe_name: &str) -> Result<windows::Win32::Foundation::HANDLE, String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    let wide = HSTRING::from(pipe_name);
    let h = unsafe {
        CreateNamedPipeW(
            &wide,
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            8,
            4096,
            4096,
            0,
            None,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(format!(
            "创建单实例唤醒管道失败 ({pipe_name}): {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(h)
}

#[cfg(windows)]
fn run_pipe_server(
    initial_raw: isize,
    next_pipe: impl Fn() -> Result<windows::Win32::Foundation::HANDLE, String>,
    stop: Arc<AtomicBool>,
    tx: async_channel::Sender<HostEvent>,
) {
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, HANDLE};
    use windows::Win32::Storage::FileSystem::{FlushFileBuffers, ReadFile, WriteFile};
    use windows::Win32::System::Pipes::{ConnectNamedPipe, DisconnectNamedPipe};

    let mut current = Some(HANDLE(initial_raw as *mut _));

    while !stop.load(Ordering::SeqCst) {
        let pipe = match current.take() {
            Some(h) => h,
            None => match next_pipe() {
                Ok(h) => h,
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            },
        };

        // shutdown() 可能在两次创建管道之间发出了唤醒，此时没有可连接的管道。
        // 新管道可用后再检查一次停止标志，避免退出时阻塞在 ConnectNamedPipe。
        let connected = !stop.load(Ordering::SeqCst)
            && (unsafe { ConnectNamedPipe(pipe, None) }.is_ok()
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED);

        if connected && !stop.load(Ordering::SeqCst) {
            let mut buf = [0u8; 4096];
            let mut n = 0u32;
            let _ = unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut n), None) };
            let raw = std::str::from_utf8(&buf[..n as usize]).unwrap_or("").trim();
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
                if val.get("action").and_then(|v| v.as_str()) == Some("activate") {
                    let args = val
                        .get("args")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    let _ = tx.try_send(HostEvent::ActivateFromSecondaryLaunch { args });
                }
            }
            let mut written = 0u32;
            let _ = unsafe { WriteFile(pipe, Some(b"OK\n"), Some(&mut written), None) };
            let _ = unsafe { FlushFileBuffers(pipe) };
            let _ = unsafe { DisconnectNamedPipe(pipe) };
        }

        unsafe {
            let _ = CloseHandle(pipe);
        }
    }

    if let Some(h) = current.take() {
        unsafe {
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(windows)]
fn wake_pipe_with_retry(pipe_name: &str, payload: &[u8], timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if wake_pipe_once(pipe_name, payload) {
            return true;
        }
        use windows::core::HSTRING;
        use windows::Win32::System::Pipes::WaitNamedPipeW;
        let wide = HSTRING::from(pipe_name);
        let _ = unsafe { WaitNamedPipeW(&wide, 100) };
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

#[cfg(windows)]
fn wake_pipe_once(pipe_name: &str, payload: &[u8]) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ,
        FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING,
    };

    let wide = HSTRING::from(pipe_name);
    let Ok(handle) = (unsafe {
        CreateFileW(
            &wide,
            (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }) else {
        return false;
    };

    let mut written = 0u32;
    let write_ok = unsafe { WriteFile(handle, Some(payload), Some(&mut written), None) }.is_ok();
    let mut ack = [0u8; 16];
    let mut read_n = 0u32;
    let _ = unsafe { ReadFile(handle, Some(&mut ack), Some(&mut read_n), None) };
    unsafe {
        let _ = CloseHandle(handle);
    }
    write_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_key_is_case_insensitive_and_distinct_per_instance_id() {
        let a = compute_scope_key("neoserial-gpui-dev", Path::new(r"C:\Temp\NeoDev"));
        let b = compute_scope_key("neoserial-gpui-dev", Path::new(r"c:/temp/neodev"));
        let c = compute_scope_key("com.neoserial.app", Path::new(r"C:\Temp\NeoDev"));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with("neoserial-gpui-dev."));
    }

    #[cfg(windows)]
    #[test]
    fn shutdown_during_pipe_recreation_does_not_wait_for_another_client() {
        let name = format!(r"\\.\pipe\NeoSerial.reopen-test-{}", std::process::id());
        let initial = create_pipe_instance(&name).unwrap().0 as isize;
        let (done, finished) = std::sync::mpsc::channel();
        let worker_name = name.clone();
        let listener = std::thread::spawn(move || {
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, _rx) = async_channel::unbounded();
            run_pipe_server(
                initial,
                || {
                    // 此刻旧管道已关闭，退出通知没有监听者。
                    stop.store(true, Ordering::SeqCst);
                    assert!(!wake_pipe_once(&worker_name, b"shutdown"));
                    create_pipe_instance(&worker_name)
                },
                stop.clone(),
                tx,
            );
            done.send(()).unwrap();
        });
        assert!(wake_pipe_once(&name, b"{}"));
        let timely = finished.recv_timeout(Duration::from_secs(2)).is_ok();
        if !timely {
            let _ = wake_pipe_once(&name, b"cleanup");
        }
        listener.join().unwrap();
        assert!(timely, "退出时不应等待新客户端连接");
    }

    #[cfg(windows)]
    #[test]
    fn secondary_acquire_wakes_primary_and_releases_cleanly() {
        let dir =
            std::env::temp_dir().join(format!("neoserial-single-inst-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);

        let (mut primary, rx) = match acquire("neoserial-gpui-unit", &dir, vec![]).unwrap() {
            AcquireOutcome::Primary { guard, rx } => (guard, rx),
            AcquireOutcome::SecondaryNotified { .. } => panic!("首次抢占应为主实例"),
        };

        // 第二次抢占应识别为主实例已存在并经命名管道唤醒主实例
        match acquire("neoserial-gpui-unit", &dir, vec!["--focus".into()]).unwrap() {
            AcquireOutcome::Primary { .. } => panic!("二次抢占不得成为主实例"),
            AcquireOutcome::SecondaryNotified { woken } => assert!(woken, "应成功唤醒主实例"),
        }

        let ev = rx.try_recv().expect("主实例应收到二次唤醒事件");
        assert_eq!(
            ev,
            HostEvent::ActivateFromSecondaryLaunch {
                args: vec!["--focus".into()]
            }
        );

        // 主实例退出释放互斥量后，新的抢占应重新成为主实例
        primary.shutdown();
        match acquire("neoserial-gpui-unit", &dir, vec![]).unwrap() {
            AcquireOutcome::Primary { mut guard, .. } => guard.shutdown(),
            AcquireOutcome::SecondaryNotified { .. } => panic!("释放后应允许重新成为主实例"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
