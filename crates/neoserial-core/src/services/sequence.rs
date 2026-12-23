use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::connection::WriteCommand;
use crate::events::{GlobalEvent, WindowEvent};
use crate::services::connection::resolve_port;
use crate::services::send::emit_tx_line;
use crate::state::AppCore;
use crate::util::codec::{ascii_to_bytes, hex_to_bytes, punct_to_halfwidth, LineEnding};

pub type SequenceMap = Arc<Mutex<HashMap<String, SequenceState>>>;

#[derive(Clone, Debug, Serialize)]
pub struct SequenceProgress {
    pub row: usize,
    pub total: usize,
    pub port: String,
    pub run_id: u64,
    pub round: u32,
    pub rounds: u32,
    pub sent: u64,
    pub planned: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SequenceDone {
    pub aborted: bool,
}

/// 序列运行状态。per-port 隔离,记录当前执行位置,供 get_sequence_status 查询。
/// 断开/stop 导致中止时 current_index 停在最后执行的位置,agent 可据此定位问题指令。
#[derive(Clone)]
pub struct SequenceState {
    /// 本次 run 的代际号(全局单调递增)。线程与 [`RunningGuard`] 改写 state 前都先比对它:
    /// stop 只是把 running 置 false,旧线程可能还在 delay/loop_interval 里睡,若此时同 port
    /// 新 run 插入了 running=true 的新 state,旧线程醒来看到的就是新序列的 true——没有代际号
    /// 它会继续跑自己的命令(幻影 Tx、覆盖 current_index),跑完再把新序列的 running 清掉。
    pub run_id: u64,
    /// true = 序列正在运行
    pub running: bool,
    /// 当前/最后执行的命令索引 (0-based)
    pub current_index: usize,
    /// 命令总数
    pub total: usize,
    /// true = 全部命令执行完毕(正常结束)
    pub completed: bool,
    /// stop 唤醒信号:序列线程的行间延时/循环间隔睡在它上面,stop 一到立刻醒。
    pub stop_signal: StopSignal,
}

impl SequenceState {
    fn new(run_id: u64, total: usize) -> Self {
        SequenceState {
            run_id,
            running: true,
            current_index: 0,
            total,
            completed: false,
            stop_signal: StopSignal::new(),
        }
    }
}

/// 可被 stop 打断的睡眠:Mutex<已停止> + Condvar。stop 置位并 notify,
/// 线程的 wait_timeout 即刻返回,不用等 delay_ms/loop_interval 自然到点
/// (循环间隔常设几秒,原先 stop 后界面要卡到那时才收到 sequence-done)。
#[derive(Clone)]
pub struct StopSignal(Arc<(Mutex<bool>, Condvar)>);

impl StopSignal {
    fn new() -> Self {
        StopSignal(Arc::new((Mutex::new(false), Condvar::new())))
    }

    fn signal(&self) {
        let (lock, cv) = &*self.0;
        if let Ok(mut stopped) = lock.lock() {
            *stopped = true;
        }
        cv.notify_all();
    }

    /// 睡 `dur`,期间被 signal 则提前返回。
    fn sleep(&self, dur: Duration) {
        let (lock, cv) = &*self.0;
        let deadline = Instant::now() + dur;
        let Ok(mut stopped) = lock.lock() else { return };
        while !*stopped {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            match cv.wait_timeout(stopped, deadline - now) {
                Ok((g, _)) => stopped = g,
                Err(_) => return,
            }
        }
    }
}

fn is_current_run(sequences: &SequenceMap, port: &str, run_id: u64) -> bool {
    sequences
        .lock()
        .map(|g| {
            g.get(port)
                .map(|s| s.run_id == run_id && s.running)
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

fn with_current_run(
    sequences: &SequenceMap,
    port: &str,
    run_id: u64,
    f: impl FnOnce(&mut SequenceState),
) {
    if let Ok(mut g) = sequences.lock() {
        if let Some(state) = g.get_mut(port) {
            if state.run_id == run_id {
                f(state);
            }
        }
    }
}

struct RunningGuard {
    sequences: SequenceMap,
    port: String,
    run_id: u64,
}
impl Drop for RunningGuard {
    fn drop(&mut self) {
        with_current_run(&self.sequences, &self.port, self.run_id, |state| {
            state.running = false
        });
    }
}

pub fn sequence_run(
    core: &Arc<AppCore>,
    commands: Vec<SequenceCommand>,
    run_count: u32,
    loop_interval: u32,
    port: Option<String>,
) -> Result<(), String> {
    let resolved = {
        let conns = core.connections.lock().map_err(|e| e.to_string())?;
        resolve_port(&conns, port)?
    };
    run_commands(core, commands, run_count, loop_interval, &resolved, None)
}

pub fn run_for_window(
    core: &Arc<AppCore>,
    commands: Vec<SequenceCommand>,
    run_count: u32,
    loop_interval: u32,
    target: &super::connection::WindowPort,
) -> Result<(), String> {
    run_commands(
        core,
        commands,
        run_count,
        loop_interval,
        &target.port,
        Some(target),
    )
}

fn run_commands(
    core: &Arc<AppCore>,
    commands: Vec<SequenceCommand>,
    run_count: u32,
    loop_interval: u32,
    resolved: &str,
    target: Option<&super::connection::WindowPort>,
) -> Result<(), String> {
    let halfwidth = core
        .settings
        .lock()
        .map(|s| s.ui.send_halfwidth_punct)
        .unwrap_or(true);
    let commands = if halfwidth {
        commands
            .into_iter()
            .map(|mut c| {
                if !c.hex {
                    c.command = punct_to_halfwidth(&c.command);
                }
                c
            })
            .collect()
    } else {
        commands
    };
    start_sequence(
        Arc::clone(core),
        &core.connections,
        resolved,
        commands,
        run_count,
        loop_interval,
        target,
    )
}

pub fn sequence_run_inner(
    core: Arc<AppCore>,
    connections: &Arc<Mutex<HashMap<String, crate::connection::ConnectionHandle>>>,
    port: &str,
    commands: Vec<SequenceCommand>,
    run_count: u32,
    loop_interval: u32,
) -> Result<(), String> {
    start_sequence(
        core,
        connections,
        port,
        commands,
        run_count,
        loop_interval,
        None,
    )
}

fn start_sequence(
    core: Arc<AppCore>,
    connections: &Arc<Mutex<HashMap<String, crate::connection::ConnectionHandle>>>,
    port: &str,
    commands: Vec<SequenceCommand>,
    run_count: u32,
    loop_interval: u32,
    target: Option<&super::connection::WindowPort>,
) -> Result<(), String> {
    let conns = connections.lock().map_err(|e| e.to_string())?;
    let (write_tx, rx_history, window_label, line_index) = {
        let handle = conns.get(port).ok_or("未连接串口")?;
        if let Some(target) = target {
            target.check(handle)?;
        }
        (
            handle.write_tx.clone(),
            handle.rx_history.clone(),
            handle.window_label.clone(),
            handle.line_index.clone(),
        )
    };
    let port = port.to_string();

    let run_id = core.sequence_run_seq.fetch_add(1, Ordering::SeqCst) + 1;
    let sequences = core.sequences.clone();
    let stop_signal = {
        let mut states = sequences.lock().map_err(|e| e.to_string())?;
        if states.get(&port).map(|s| s.running).unwrap_or(false) {
            return Err("该端口序列已在运行".to_string());
        }
        let state = SequenceState::new(run_id, commands.len());
        let signal = state.stop_signal.clone();
        states.insert(port.clone(), state);
        signal
    };

    drop(conns);
    thread::spawn(move || {
        let _guard = RunningGuard {
            sequences: sequences.clone(),
            port: port.clone(),
            run_id,
        };

        let mut aborted = false;
        let planned = commands.iter().filter(|c| c.enabled).count() as u64 * run_count as u64;
        let mut sent = 0;
        'rounds: for round in 1..=run_count {
            if !is_current_run(&sequences, &port, run_id) {
                aborted = true;
                break;
            }
            for (i, cmd) in commands.iter().enumerate() {
                if !is_current_run(&sequences, &port, run_id) {
                    aborted = true;
                    break 'rounds;
                }
                if !cmd.enabled {
                    continue;
                }

                let mut data = if cmd.hex {
                    hex_to_bytes(&cmd.command).unwrap_or_default()
                } else {
                    ascii_to_bytes(&cmd.command)
                };
                let line_ending = if cmd.enter {
                    LineEnding::Crlf
                } else {
                    LineEnding::None
                };
                line_ending.append_bytes(&mut data);

                if !data.is_empty() {
                    if write_tx
                        .send(WriteCommand::SendSilent(data.clone()))
                        .is_err()
                    {
                        aborted = true;
                        break 'rounds;
                    }
                    emit_tx_line(&core, &port, &rx_history, &window_label, &line_index, data);
                    with_current_run(&sequences, &port, run_id, |state| state.current_index = i);
                    sent += 1;
                    let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
                    core.emit_to(
                        &wl,
                        WindowEvent::SequenceProgress(SequenceProgress {
                            row: i + 1,
                            total: commands.len(),
                            port: port.clone(),
                            run_id,
                            round,
                            rounds: run_count,
                            sent,
                            planned,
                        }),
                    );
                }

                if cmd.delay_ms > 0 {
                    stop_signal.sleep(Duration::from_millis(cmd.delay_ms as u64));
                }
            }
            if round < run_count && loop_interval > 0 {
                stop_signal.sleep(Duration::from_millis(loop_interval as u64));
            }
        }

        let mut finished = false;
        with_current_run(&sequences, &port, run_id, |state| {
            aborted |= !state.running;
            state.completed = !aborted;
            state.running = false;
            finished = true;
        });
        if finished {
            let wl = window_label.read().map(|s| s.clone()).unwrap_or_default();
            core.emit_to(&wl, WindowEvent::SequenceDone(SequenceDone { aborted }));
        }
    });

    Ok(())
}

pub fn sequence_stop(core: &AppCore, port: Option<String>) -> Result<(), String> {
    let resolved = {
        let conns = core.connections.lock().map_err(|e| e.to_string())?;
        resolve_port(&conns, port)?
    };
    sequence_stop_inner(&core.connections, &core.sequences, &resolved).map(|_| ())
}

pub fn sequence_get_state(sequences: &SequenceMap, port: &str) -> (bool, bool, usize, usize) {
    sequences
        .lock()
        .map(|g| {
            g.get(port)
                .map(|s| (s.running, s.completed, s.current_index, s.total))
                .unwrap_or((false, false, 0, 0))
        })
        .unwrap_or((false, false, 0, 0))
}

pub fn sequence_stop_inner(
    connections: &Arc<Mutex<HashMap<String, crate::connection::ConnectionHandle>>>,
    sequences: &SequenceMap,
    port: &str,
) -> Result<bool, String> {
    {
        let conns = connections.lock().map_err(|e| e.to_string())?;
        if !conns.contains_key(port) {
            return Err(format!("端口 {} 未连接", port));
        }
    }
    Ok(sequence_abort(sequences, port))
}

pub fn sequence_abort(sequences: &SequenceMap, port: &str) -> bool {
    sequence_abort_run(sequences, port, None)
}

/// 窗口只能停止按钮对应的那一次运行，避免点按期间同端口切换到另一条序列。
pub fn sequence_abort_run(sequences: &SequenceMap, port: &str, run_id: Option<u64>) -> bool {
    sequences
        .lock()
        .map(|mut g| {
            if let Some(state) = g
                .get_mut(port)
                .filter(|s| run_id.is_none_or(|id| id == s.run_id))
            {
                let was = state.running;
                state.running = false;
                state.stop_signal.signal();
                was
            } else {
                false
            }
        })
        .unwrap_or(false)
}

pub async fn save_sequence_config(
    path: String,
    data: Vec<serde_json::Value>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let text = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("保存序列任务执行异常: {}", e))?
}

/// 反转义 QSettings ini 值。单遍左到右扫描,保证 `\\x1A`(转义反斜杠 + 字面 x1A)
/// 不被误当作 `\xHHHH` Unicode 转义。支持 \\ \" \n \r \t \; \, \= \xHHHH(1-4 位 hex)。
fn unescape_qsettings(raw: &str) -> String {
    // 剥外层引号:QSettings 在值含空格/逗号等特殊字符时加,成对出现才剥
    let s = if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        &raw[1..raw.len() - 1]
    } else {
        raw
    };
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '\\' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        i += 1; // 跳过反斜杠
        if i >= chars.len() {
            out.push('\\');
            break;
        }
        match chars[i] {
            '\\' => out.push('\\'),
            '"' => out.push('"'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            ';' | ',' | '=' => out.push(chars[i]),
            'x' => {
                // 贪婪吃最多 4 位十六进制
                let mut hex = String::new();
                while hex.len() < 4 && i + 1 < chars.len() && chars[i + 1].is_ascii_hexdigit() {
                    i += 1;
                    hex.push(chars[i]);
                }
                if !hex.is_empty() {
                    if let Ok(n) = u32::from_str_radix(&hex, 16) {
                        if let Some(c) = char::from_u32(n) {
                            out.push(c);
                        }
                    }
                } else {
                    out.push('x'); // 孤立的 \x,原样保留 x
                }
            }
            other => {
                out.push('\\');
                out.push(other); // 未知转义原样保留
            }
        }
        i += 1;
    }
    out
}

/// 从 ini 段的 key-value 列表里取 bool 值。
fn ini_bool(kvs: &[(String, String)], key: &str, dflt: bool) -> bool {
    for (k, v) in kvs {
        if k == key {
            return match v.trim().to_lowercase().as_str() {
                "true" | "1" => true,
                "false" | "0" => false,
                _ => dflt,
            };
        }
    }
    dflt
}

/// 从 ini 段的 key-value 列表里取原始字符串值(未反转义)。
fn ini_str<'a>(kvs: &'a [(String, String)], key: &str) -> &'a str {
    for (k, v) in kvs {
        if k == key {
            return v;
        }
    }
    ""
}

/// 解析旧串口工具导出的 QSettings ini 配置,转换为 ScriptModule 结构。
/// 只迁移命令文本/hex/回车/勾选/页签名;delay 与 note 不迁移(置 0/空)。
/// 分页:命令段(纯数字段名 [1] [2] ...)按数字序平均切分到 [TabName] 指定的页签。
fn parse_cmiot_ini(text: &str) -> Result<Vec<serde_json::Value>, String> {
    // BOM 剥除
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);

    // 解析 ini:段名 → key-value 列表(值保持原始转义文本)
    let mut sections: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut cur_name = String::new();

    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with(';') || t.starts_with('#') {
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') {
            cur_name = t[1..t.len() - 1].to_string();
            sections.entry(cur_name.clone()).or_default();
            continue;
        }
        if let Some(eq) = t.find('=') {
            let key = t[..eq].trim().to_string();
            let val = t[eq + 1..].to_string();
            if let Some(kvs) = sections.get_mut(&cur_name) {
                kvs.push((key, val));
            }
        }
    }

    // 页签名:从 [TabName] 取 0=xxx 1=xxx ...,按数字序
    let mut page_names: Vec<String> = Vec::new();
    if let Some(tab) = sections.get("TabName") {
        let mut indexed: Vec<(u32, &str)> = tab
            .iter()
            .filter_map(|(k, v)| k.parse::<u32>().ok().map(|n| (n, v.as_str())))
            .collect();
        indexed.sort_by_key(|(n, _)| *n);
        page_names = indexed.iter().map(|(_, v)| unescape_qsettings(v)).collect();
    }
    if page_names.is_empty() {
        page_names.push("Page0".to_string());
    }

    // 命令段:纯数字段名,按数字序
    let mut cmd_keys: Vec<u32> = sections
        .keys()
        .filter_map(|n| n.parse::<u32>().ok())
        .collect();
    cmd_keys.sort();
    if cmd_keys.is_empty() {
        return Err("未找到命令段([1]、[2]...),这可能不是旧串口工具导出的配置".to_string());
    }

    // 每页行数 = 命令段数 ÷ 页签数(旧工具每页行数固定)
    if !cmd_keys.len().is_multiple_of(page_names.len()) {
        return Err(format!(
            "命令段 {} 条除不尽页签数 {},无法推断每页行数",
            cmd_keys.len(),
            page_names.len()
        ));
    }
    let rows_per_page = cmd_keys.len() / page_names.len();

    // 仅 NeoSerial 导出的扩展 INI 恢复备注与延时。原 QSettings 的 delay 单位不确定。
    let extension = sections
        .get("NeoSerial")
        .filter(|s| ini_str(s, "version") == "1");
    // 构建 pages
    let mut pages: Vec<serde_json::Value> = Vec::new();
    for (p, page_name) in page_names.iter().enumerate() {
        let mut commands: Vec<serde_json::Value> = Vec::new();
        for r in 0..rows_per_page {
            let idx = p * rows_per_page + r;
            if idx >= cmd_keys.len() {
                break; // 末页不足一页
            }
            let sec_name = cmd_keys[idx].to_string();
            if let Some(kvs) = sections.get(&sec_name) {
                commands.push(serde_json::json!({
                    "enabled": ini_bool(kvs, "select", false),
                    "command": unescape_qsettings(ini_str(kvs, "cmd")),
                    "hex": ini_bool(kvs, "hex", false),
                    "enter": ini_bool(kvs, "enter", true),
                    "delay_ms": extension.and_then(|_| ini_str(kvs, "delay_ms").parse::<u32>().ok()).unwrap_or(0),
                    "note": extension.map(|_| unescape_qsettings(ini_str(kvs, "note"))).unwrap_or_default(),
                }));
            }
        }
        // 裁掉尾部空行(命令为空);面板要求每页至少 1 行
        if let Some(n) =
            extension.and_then(|s| ini_str(s, &format!("rows{p}")).parse::<usize>().ok())
        {
            commands.truncate(n.max(1));
        }
        while extension.is_none() && commands.len() > 1 {
            let is_empty = commands
                .last()
                .and_then(|c| c["command"].as_str())
                .map(|s| s.is_empty())
                .unwrap_or(true);
            if is_empty {
                commands.pop();
            } else {
                break;
            }
        }
        if commands.is_empty() {
            commands.push(serde_json::json!({
                "enabled": true, "command": "", "hex": false,
                "enter": true, "delay_ms": 0, "note": "",
            }));
        }
        pages.push(serde_json::json!({ "name": page_name, "commands": commands }));
    }

    Ok(vec![serde_json::json!({
        "id": "quick_commands",
        "name": "快捷指令",
        "type": "quick_commands",
        "pages": pages,
    })])
}

/// 加载序列配置。支持 JSON(本工具导出)与 INI(旧串口工具导出)两种格式:
/// - .json:原样返回 serde_json::Value 数组,结构判定/旧格式迁移由前端完成
///   (旧文件是裸 ScriptPage[],前端检测无 id/pages 字段则包进默认模块)
/// - .ini:解析旧串口工具(QSettings ini)格式,转换为 ScriptModule 结构返回。
///   只迁移命令文本/hex/回车/勾选/页签名;delay 与 note 不迁移(置 0/空)。
pub async fn load_sequence_config(path: String) -> Result<Vec<serde_json::Value>, String> {
    let is_ini = path.to_lowercase().ends_with(".ini");
    let text = tokio::task::spawn_blocking(move || {
        std::fs::read_to_string(&path).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("加载序列任务执行异常: {}", e))??;
    if is_ini {
        return parse_cmiot_ini(&text);
    }
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
}

pub async fn save_sequence_auto(
    core: Arc<AppCore>,
    source: String,
    data: Vec<serde_json::Value>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || save_sequence_snapshot(&core, source, data))
        .await
        .map_err(|e| format!("自动保存序列任务执行异常: {}", e))?
}

pub fn save_sequence_snapshot(
    core: &AppCore,
    source: String,
    data: Vec<serde_json::Value>,
) -> Result<(), String> {
    if let Some(db) = &core.shared {
        let base = db.read_sequence()?;
        db.save_sequence(&base, &serde_json::Value::Array(data))?;
        core.emit_global(GlobalEvent::SequenceChanged { source });
        return Ok(());
    }
    let path = core.paths.sequence_auto_file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
    static SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SAVE_LOCK.lock().map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    core.emit_global(GlobalEvent::SequenceChanged { source });
    Ok(())
}

pub async fn load_sequence_auto(core: Arc<AppCore>) -> Result<Vec<serde_json::Value>, String> {
    if let Some(db) = &core.shared {
        return serde_json::from_value(db.read_sequence()?).map_err(|e| e.to_string());
    }
    let path = core.paths.sequence_auto_file();
    let text = tokio::task::spawn_blocking(move || {
        if !path.exists() {
            return Ok(None);
        }
        std::fs::read_to_string(&path)
            .map(Some)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("加载序列任务执行异常: {}", e))??;
    match text {
        Some(t) => serde_json::from_str(&t).map_err(|e| e.to_string()),
        None => Ok(Vec::new()),
    }
}

#[derive(serde::Deserialize)]
pub struct SequenceCommand {
    pub enabled: bool,
    pub command: String,
    pub hex: bool,
    pub enter: bool,
    pub delay_ms: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_map() -> SequenceMap {
        Arc::new(Mutex::new(HashMap::new()))
    }

    fn insert_running(map: &SequenceMap, port: &str, total: usize) {
        insert_running_with_id(map, port, 1, total);
    }

    fn insert_running_with_id(map: &SequenceMap, port: &str, run_id: u64, total: usize) {
        map.lock()
            .unwrap()
            .insert(port.to_string(), SequenceState::new(run_id, total));
    }

    #[test]
    fn test_same_port_duplicate_run_rejected() {
        let map = new_map();
        let port = "COM3";
        insert_running(&map, port, 10);
        let already_running = map
            .lock()
            .unwrap()
            .get(port)
            .map(|s| s.running)
            .unwrap_or(false);
        assert!(already_running, "同 port 重复 run 应检测到已在运行");
    }

    #[test]
    fn test_different_ports_can_run_parallel() {
        let map = new_map();
        insert_running(&map, "COM3", 10);
        insert_running(&map, "COM5", 5);
        assert_eq!(map.lock().unwrap().len(), 2);
    }

    #[test]
    fn test_stop_sets_running_false() {
        let map = new_map();
        let port = "COM3";
        insert_running(&map, port, 10);
        if let Some(state) = map.lock().unwrap().get_mut(port) {
            state.running = false;
        }
        let running = map
            .lock()
            .unwrap()
            .get(port)
            .map(|s| s.running)
            .unwrap_or(false);
        assert!(!running, "stop 后 running 应为 false");
    }

    #[test]
    fn test_cleanup_allows_rerun_same_port() {
        let map = new_map();
        let port = "COM3";
        insert_running(&map, port, 10);
        {
            let mut g = map.lock().unwrap();
            if let Some(state) = g.get_mut(port) {
                state.running = false;
                state.completed = true;
            }
        }
        insert_running(&map, port, 5);
        let state = map.lock().unwrap().get(port).unwrap().clone();
        assert!(state.running);
        assert!(!state.completed);
        assert_eq!(state.total, 5);
    }

    #[test]
    fn test_stop_one_port_keeps_others() {
        let map = new_map();
        insert_running(&map, "COM3", 10);
        insert_running(&map, "COM5", 10);
        if let Some(state) = map.lock().unwrap().get_mut("COM3") {
            state.running = false;
        }
        let b_running = map
            .lock()
            .unwrap()
            .get("COM5")
            .map(|s| s.running)
            .unwrap_or(false);
        assert!(b_running);
    }

    #[test]
    fn test_running_guard_drop_sets_running_false() {
        let map = new_map();
        let port = "COM-TEST".to_string();
        insert_running(&map, &port, 10);
        assert!(map.lock().unwrap().get(&port).unwrap().running);
        {
            let _guard = RunningGuard {
                sequences: map.clone(),
                port: port.clone(),
                run_id: 1,
            };
        }
        assert!(!map.lock().unwrap().get(&port).unwrap().running);
    }

    #[test]
    fn test_stale_run_cannot_touch_newer_state() {
        let map = new_map();
        let port = "COM3";
        insert_running_with_id(&map, port, 1, 10);
        assert!(sequence_abort(&map, port));
        assert!(!is_current_run(&map, port, 1));
        insert_running_with_id(&map, port, 2, 5);
        assert!(!is_current_run(&map, port, 1));
        assert!(is_current_run(&map, port, 2));
        with_current_run(&map, port, 1, |s| s.current_index = 9);
        {
            let _stale = RunningGuard {
                sequences: map.clone(),
                port: port.to_string(),
                run_id: 1,
            };
        }
        let state = map.lock().unwrap().get(port).unwrap().clone();
        assert!(state.running);
        assert_eq!(state.current_index, 0);
        assert_eq!(state.run_id, 2);
    }

    #[test]
    fn test_stop_signal_interrupts_sleep() {
        let sig = StopSignal::new();
        let sig2 = sig.clone();
        let t = std::thread::spawn(move || {
            let start = Instant::now();
            sig2.sleep(Duration::from_secs(10));
            start.elapsed()
        });
        std::thread::sleep(Duration::from_millis(50));
        sig.signal();
        let elapsed = t.join().unwrap();
        assert!(elapsed < Duration::from_secs(5));
        let start = Instant::now();
        sig.sleep(Duration::from_secs(10));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn test_abort_without_connection_stops_running_only() {
        let map = new_map();
        insert_running(&map, "COM3", 10);
        let signal = map.lock().unwrap().get("COM3").unwrap().stop_signal.clone();
        assert!(sequence_abort(&map, "COM3"));
        assert!(!is_current_run(&map, "COM3", 1));
        let start = Instant::now();
        signal.sleep(Duration::from_secs(10));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(!sequence_abort(&map, "COM3"));
        assert!(!sequence_abort(&map, "COM9"));
    }

    #[test]
    fn test_get_state_returns_progress() {
        let map = new_map();
        let (running, completed, idx, total) = sequence_get_state(&map, "COM3");
        assert!(!running && !completed && idx == 0 && total == 0);

        let mut running_state = SequenceState::new(1, 10);
        running_state.current_index = 3;
        map.lock().unwrap().insert("COM3".into(), running_state);
        let (running, completed, idx, total) = sequence_get_state(&map, "COM3");
        assert!(running && !completed && idx == 3 && total == 10);

        {
            let mut g = map.lock().unwrap();
            g.get_mut("COM3").unwrap().running = false;
        }
        let (running, completed, idx, total) = sequence_get_state(&map, "COM3");
        assert!(!running && !completed && idx == 3 && total == 10);

        {
            let mut g = map.lock().unwrap();
            let s = g.get_mut("COM3").unwrap();
            s.running = false;
            s.completed = true;
        }
        let (running, completed, idx, total) = sequence_get_state(&map, "COM3");
        assert!(!running && completed && idx == 3 && total == 10);
    }

    // ============ ini 导入测试 ============

    /// QSettings 值反转义:基本转义、引号剥离、Unicode 转义、`\\x1A` 陷阱。
    #[test]
    fn test_unescape_qsettings() {
        // 无转义
        assert_eq!(unescape_qsettings("AT+CFUN?"), "AT+CFUN?");
        // 引号 + 转义引号
        assert_eq!(
            unescape_qsettings(r#""AT+MPING=\"www.baidu.com\"""#),
            r#"AT+MPING="www.baidu.com""#
        );
        // `\\x1A`:转义反斜杠 + 字面 x1A,不是 Unicode 转义
        assert_eq!(unescape_qsettings(r"D5\\x1A"), r"D5\x1A");
        // `\x8bc1`:Unicode 转义 → 证(U+8BC1)
        assert_eq!(unescape_qsettings(r"\x8bc1"), "证");
        // `\x41`:不足 4 位也认(A = U+0041)
        assert_eq!(unescape_qsettings(r"\x41"), "A");
        // 尾部孤立反斜杠
        assert_eq!(unescape_qsettings(r"AT\"), r"AT\");
    }

    /// 完整 ini 解析:页签切分、字段映射、delay/note 不迁移。
    #[test]
    fn test_parse_cmiot_ini_basic() {
        let ini = r#"
[TabName]
0=Page0
1=Page1

[globalSetting]
runTimes=1
delay=500

[1]
select=true
cmd=AT+CFUN?
hex=false
enter=true
delay=1000

[2]
select=false
cmd="AT+MPING=\"www.baidu.com\""
hex=false
enter=true
delay=

[3]
select=false
cmd=AT+CGSN
hex=false
enter=false
delay=500

[4]
select=true
cmd=ATI
hex=false
enter=true
delay=2000
"#;
        let result = parse_cmiot_ini(ini).unwrap();
        assert_eq!(result.len(), 1);
        let module = &result[0];
        assert_eq!(module["id"], "quick_commands");
        assert_eq!(module["name"], "快捷指令");
        assert_eq!(module["type"], "quick_commands");
        let pages = module["pages"].as_array().unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0]["name"], "Page0");
        assert_eq!(pages[1]["name"], "Page1");
        // Page0: [1] [2]
        let p0 = pages[0]["commands"].as_array().unwrap();
        assert_eq!(p0.len(), 2);
        assert_eq!(p0[0]["command"], "AT+CFUN?");
        assert_eq!(p0[0]["enabled"], true);
        assert_eq!(p0[0]["hex"], false);
        assert_eq!(p0[0]["enter"], true);
        assert_eq!(p0[0]["delay_ms"], 0);
        assert_eq!(p0[0]["note"], "");
        assert_eq!(p0[1]["command"], r#"AT+MPING="www.baidu.com""#);
        assert_eq!(p0[1]["enabled"], false);
        // Page1: [3] [4]
        let p1 = pages[1]["commands"].as_array().unwrap();
        assert_eq!(p1.len(), 2);
        assert_eq!(p1[0]["command"], "AT+CGSN");
        assert_eq!(p1[0]["enter"], false);
        assert_eq!(p1[1]["command"], "ATI");
        assert_eq!(p1[1]["enabled"], true);
    }

    /// 尾部空行裁剪:末页空命令不保留,每页至少 1 行。
    #[test]
    fn test_parse_cmiot_ini_trim_empty() {
        let ini = r#"
[TabName]
0=Page0

[1]
select=false
cmd=AT+CFUN?
hex=false
enter=true
delay=

[2]
select=false
cmd=
hex=false
enter=true
delay=
"#;
        let result = parse_cmiot_ini(ini).unwrap();
        let pages = result[0]["pages"].as_array().unwrap();
        let cmds = pages[0]["commands"].as_array().unwrap();
        assert_eq!(cmds.len(), 1, "尾部空行应裁掉");
        assert_eq!(cmds[0]["command"], "AT+CFUN?");
    }

    /// 除不尽时报错:3 条命令 2 个页签 → 无法推断每页行数。
    #[test]
    fn test_parse_cmiot_ini_indivisible() {
        let ini = r#"
[TabName]
0=Page0
1=Page1

[1]
select=false
cmd=AT+CFUN?
hex=false
enter=true
delay=

[2]
select=false
cmd=ATI
hex=false
enter=true
delay=

[3]
select=false
cmd=AT+CGSN
hex=false
enter=true
delay=
"#;
        let err = parse_cmiot_ini(ini).unwrap_err();
        assert!(err.contains("除不尽"), "应报除不尽错误,实际: {}", err);
    }

    /// 无命令段时报错。
    #[test]
    fn test_parse_cmiot_ini_no_commands() {
        let ini = r#"
[TabName]
0=Page0

[globalSetting]
runTimes=1
delay=500
"#;
        let err = parse_cmiot_ini(ini).unwrap_err();
        assert!(
            err.contains("未找到命令段"),
            "应报未找到命令段,实际: {}",
            err
        );
    }
}
