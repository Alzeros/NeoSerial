//! 进程内独立的 MCP 生命周期。热停止即关闭监听器和旧 HTTP 会话，不释放串口。
use super::{
    registry::{ConnInfo, RegistryHandle},
    server,
    state::McpShared,
};
use crate::shared::handoff;
use std::{
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, serde::Serialize)]
pub struct Status {
    pub running: bool,
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

struct Worker {
    port: u16,
    cancel: CancellationToken,
    task: JoinHandle<()>,
    registry: Option<RegistryHandle>,
    gates: [Arc<tokio::sync::Semaphore>; 2],
    _owner: Option<handoff::Event>,
}

#[derive(Default)]
pub struct Service {
    // join 期间不持有 worker 锁，避免串口和 MCP 回调正好在读取状态。
    operation: Mutex<()>,
    worker: Mutex<Option<Worker>>,
    error: Mutex<Option<String>>,
}

fn snapshot(shared: &McpShared, reg: &RegistryHandle) {
    let data = shared.connections.lock().ok().map(|map| {
        map.values()
            .map(|h| ConnInfo {
                com: h.port.clone(),
                baud: h.baud,
            })
            .collect()
    });
    if let Some(connections) = data {
        let _ = reg.update_connections(connections);
    }
}

impl Service {
    pub fn port(&self) -> Option<u16> {
        self.worker
            .lock()
            .ok()?
            .as_ref()
            .filter(|w| !w.task.is_finished())
            .map(|w| w.port)
    }
    pub fn registry(&self) -> Option<RegistryHandle> {
        self.worker.lock().ok()?.as_ref()?.registry.clone()
    }
    pub fn status(&self) -> Status {
        let port = self.port();
        let error = if port.is_none() {
            self.error.lock().ok().and_then(|v| v.clone())
        } else {
            None
        };
        Status {
            running: port.is_some(),
            port,
            error,
        }
    }
    pub fn start(
        &self,
        native: bool,
        port: u16,
        temporary: bool,
        create: impl FnOnce(u16) -> Arc<McpShared>,
    ) -> Result<u16, String> {
        let _op = self.operation.lock().map_err(|e| e.to_string())?;
        if let Some(active) = self.port() {
            return Ok(active);
        }
        self.stop_inner();
        let result = (|| -> Result<u16, String> {
            if !temporary && port < 1024 {
                return Err("MCP 端口应为 1024–65535".into());
            }
            let (port, listener) = server::bind_port(if temporary { 0 } else { port })?;
            let owner = handoff::mark_owner(native, port);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            let shared = create(port);
            let gates = [shared.tool_gate.clone(), shared.tool_gate_priority.clone()];
            let registry = shared.registry.clone();
            if let Some(reg) = &registry {
                snapshot(&shared, reg);
            }
            let cancel = CancellationToken::new();
            let done = cancel.clone();
            let (ready, check) = std::sync::mpsc::channel();
            let task = std::thread::Builder::new()
                .name("neoserial-mcp".into())
                .spawn(move || {
                    runtime.block_on(async move {
                        let heart = shared.clone();
                        let heartbeat = async move {
                            loop {
                                tokio::time::sleep(Duration::from_secs(5)).await;
                                if let Some(reg) = &heart.registry {
                                    snapshot(&heart, reg);
                                }
                            }
                        };
                        tokio::select! {
                            _=done.cancelled()=>{},
                            _=heartbeat=>{},
                            result=server::run_server(shared,listener,ready)=>{
                                if let Err(error)=result{log::error!("MCP 服务停止：{error}");}
                            },
                        }
                    });
                    // 独立运行时同时丢弃已接入的 HTTP keep-alive 连接，避免旧会话继续收命令。
                    runtime.shutdown_timeout(Duration::from_millis(500));
                })
                .map_err(|e| {
                    if let Some(reg) = &registry {
                        let _ = reg.unregister();
                    }
                    e.to_string()
                })?;
            if check.recv_timeout(Duration::from_secs(3)).is_err() {
                cancel.cancel();
                if let Some(reg) = &registry {
                    let _ = reg.unregister();
                }
                return Err("MCP 服务启动未完成".into());
            }
            *self.worker.lock().map_err(|e| e.to_string())? = Some(Worker {
                port,
                cancel,
                task,
                registry,
                gates,
                _owner: owner,
            });
            Ok(port)
        })();
        *self.error.lock().map_err(|e| e.to_string())? = result.as_ref().err().cloned();
        result
    }
    fn stop_inner(&self) {
        let old = self.worker.lock().ok().and_then(|mut w| w.take());
        if let Some(w) = old {
            w.cancel.cancel();
            let _ = w.task.join();
            if let Some(reg) = w.registry {
                let _ = reg.unregister();
            }
        }
    }
    /// 一次取得普通工具与优先工具的全部配额，直到监听和会话关闭才释放。
    /// 不单靠界面上的活动快照，以免检查后、停止前恰有新调用进入。
    pub fn stop_when_idle(&self) -> Result<(), String> {
        let _op = self.operation.lock().map_err(|e| e.to_string())?;
        let gates = self
            .worker
            .lock()
            .map_err(|e| e.to_string())?
            .as_ref()
            .map(|w| w.gates.clone());
        if let Some([normal, priority]) = gates {
            let busy = "MCP 正在执行工具，请稍后重试";
            let _normal = normal
                .try_acquire_many(server::MCP_MAX_CONCURRENT_REQUESTS as u32)
                .map_err(|_| busy)?;
            let _priority = priority
                .try_acquire_many(server::MCP_PRIORITY_TOOL_CONCURRENCY as u32)
                .map_err(|_| busy)?;
            self.stop_inner();
        }
        *self.error.lock().map_err(|e| e.to_string())? = None;
        Ok(())
    }
    pub fn stop(&self) {
        let Ok(_op) = self.operation.lock() else {
            return;
        };
        self.stop_inner();
        if let Ok(mut e) = self.error.lock() {
            *e = None;
        }
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::state::test_support::test_shared;
    #[test]
    fn stop_and_retry_reuses_exact_port_and_does_not_steal_it() {
        let a = Service::default();
        let b = Service::default();
        let port = a.start(false, 0, true, |_| test_shared()).unwrap();
        let error = b.start(true, port, false, |_| test_shared()).unwrap_err();
        assert!(!b.status().running && b.status().port.is_none());
        #[cfg(windows)]
        assert!(error.contains("经典版"), "{error}");
        assert_eq!(a.port(), Some(port));
        let socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        a.stop();
        assert_eq!(a.port(), None);
        assert!(b.port().is_none());
        assert_eq!(b.start(true, port, false, |_| test_shared()).unwrap(), port);
        assert!(b.status().error.is_none());
        assert_eq!(
            b.start(true, port, false, |_| panic!("duplicate start")),
            Ok(port)
        );
        drop(socket);
        b.stop();
        assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok());
    }

    #[test]
    fn manual_stop_cannot_interrupt_an_inflight_tool() {
        let service = Service::default();
        let shared = test_shared();
        let port = service.start(true, 0, true, |_| shared.clone()).unwrap();
        let permit = shared.tool_gate.try_acquire().unwrap();
        assert!(service.stop_when_idle().is_err());
        assert_eq!(service.port(), Some(port));
        drop(permit);
        let permit = shared.tool_gate_priority.try_acquire().unwrap();
        assert!(service.stop_when_idle().is_err());
        drop(permit);
        service.stop_when_idle().unwrap();
        assert_eq!(service.port(), None);
    }
}
