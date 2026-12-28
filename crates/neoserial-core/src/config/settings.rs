use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::Path;

use crate::config::command_group::CommandGroup;

pub use crate::util::codec::LineEnding;

const CONFIG_VERSION: u32 = 1;
const MIN_LOG_LINES: usize = 1000;
const MAX_LOG_LINES: usize = 10000;
const LOG_MIB: usize = 1024 * 1024;

fn default_log_buffer_max_bytes() -> usize {
    4 * LOG_MIB
}

fn deserialize_log_lines<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<usize, D::Error> {
    usize::deserialize(deserializer).map(|n| n.clamp(MIN_LOG_LINES, MAX_LOG_LINES))
}

fn deserialize_log_buffer_bytes<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<usize, D::Error> {
    usize::deserialize(deserializer).map(|n| n.clamp(LOG_MIB, 16 * LOG_MIB))
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodecTextEncoding {
    #[default]
    Utf8,
    Gbk,
    Utf16le,
    Utf16be,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum DisplayMode {
    Ascii,
    Hex,
}

/// 文本模式的编码方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum TextEncoding {
    Ascii,
    Utf8,
    Gbk,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmsDefaultEncoding {
    #[default]
    Auto,
    Gsm7,
    Ucs2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum DataBits {
    Five,
    Six,
    Seven,
    Eight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum Parity {
    None,
    Odd,
    Even,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum StopBits {
    One,
    Two,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum FlowControl {
    None,
    Software,
    Hardware,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WindowSettings {
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SerialDefaults {
    pub baud_rate: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub flow_control: FlowControl,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UiSettings {
    pub display_mode: DisplayMode,
    pub line_ending: LineEnding,
    pub auto_scroll: bool,
    #[serde(default)]
    pub pause_follow_on_scroll: bool,
    #[serde(deserialize_with = "deserialize_log_lines")]
    pub ring_buffer_capacity: usize,
    /// 界面缓存原始数据量上限，不包含浏览器对象与 DOM 的额外占用。
    #[serde(
        default = "default_log_buffer_max_bytes",
        deserialize_with = "deserialize_log_buffer_bytes"
    )]
    pub log_buffer_max_bytes: usize,
    pub show_timestamp: bool,
    /// 日志区最左侧行号(本次连接期间 index)开关,旧配置无此字段时默认 false
    #[serde(default)]
    pub show_line_index: bool,
    pub log_send: bool,
    /// 日志区字号（px），默认 14
    #[serde(default = "default_log_font_size")]
    pub log_font_size: u32,
    /// 日志区行高（无单位倍数），默认 1.6
    #[serde(default = "default_log_line_height")]
    pub log_line_height: f64,
    /// 方向标签样式："short"=Tx/Rx，"full"=发送/接收
    #[serde(default = "default_log_dir_label")]
    pub log_dir_label: String,
    /// 日志区英文字体族：'default' 或 CSS font-family 值，默认 'default'
    #[serde(default = "default_log_font_latin")]
    pub log_font_latin: String,
    /// 日志区中文字体族：'default'=跟随英文，或 CSS font-family 值
    #[serde(default = "default_log_font_cjk")]
    pub log_font_cjk: String,
    /// 快捷指令编辑区字号(px),作用于命令/延时输入框,默认 13
    #[serde(default = "default_qc_font_size")]
    pub qc_font_size: u32,
    /// 快捷指令编辑区输入框高度(px),默认 28
    #[serde(default = "default_qc_input_height")]
    pub qc_input_height: u32,
    /// 快捷指令编辑区行间距(px),表格单元格上下 padding,默认 4
    #[serde(default = "default_qc_row_gap")]
    pub qc_row_gap: u32,
    /// 快捷指令编辑区字体族:'default'=继承应用默认,或 CSS font-family 值
    #[serde(default = "default_qc_font_family")]
    pub qc_font_family: String,
    /// 文本模式的编码方式：Ascii/Utf8/Gbk，默认 Ascii
    #[serde(default = "default_text_encoding")]
    pub text_encoding: TextEncoding,
    /// 发送前把中文标点转半角(？→?、，→,),默认开。只作用于输入框与快捷指令这两条
    /// 人手输入的路,引号内的内容不动;MCP 不受影响(agent 发什么就是什么)。
    #[serde(default = "default_send_halfwidth_punct")]
    pub send_halfwidth_punct: bool,
    /// 后台运行(托盘常驻)。开:有托盘图标,关窗口连接不断、进入后台,关最后一个窗口
    /// 应用仍在;关(默认,经典串口工具体验):无托盘,关窗口断开该窗口自己连的
    /// (agent 的交还 agent),关最后一个窗口即退出。改后即时生效。
    #[serde(default = "default_background_mode")]
    pub background_mode: bool,
    #[serde(default)]
    pub show_log_tools: bool,
    #[serde(default = "default_show_main_panel")]
    pub show_file_log_panel: bool,
    /// 侧栏"指令查询"tab 是否显示(指令联想模块的展现项)。各模块独立,关掉只藏该 tab。
    #[serde(default = "default_show_suggest_tab")]
    pub show_suggest_tab: bool,
    /// 侧栏"MCP 日志"tab 是否显示(MCP 模块的展现项)。
    #[serde(default = "default_show_mcp_tab")]
    pub show_mcp_tab: bool,
    /// 侧栏"数据处理"tab 是否显示。关闭只隐藏入口，不删除帧构造器数据。
    #[serde(default = "default_show_data_tab")]
    pub show_data_tab: bool,
    /// 数据处理页签中隐藏的子工具。空 = 全部显示。
    #[serde(default)]
    pub hidden_data_tools: Vec<String>,
    #[serde(default)]
    pub codec_default_encoding: CodecTextEncoding,
    #[serde(default)]
    pub hidden_codec_operations: Vec<String>,
    #[serde(default)]
    pub sms_default_smsc: String,
    #[serde(default)]
    pub sms_default_encoding: SmsDefaultEncoding,
    #[serde(default)]
    pub sms_default_validity_period: Option<u8>,
    /// 帧构造器数据来源下拉中隐藏的自动填充模式。空 = 全部显示。
    #[serde(default)]
    pub hidden_data_fill_patterns: Vec<String>,
    /// 帧构造器校验算法下拉中隐藏的具体算法。空 = 全部显示。
    #[serde(default)]
    pub hidden_checksum_algorithms: Vec<String>,
    /// 帧构造器与编解码 Hex 输出是否去掉字节间空格（AA55 连续格式）。
    #[serde(default)]
    pub hex_compact: bool,
    /// 首次收进后台的系统通知是否已发过(只提示一次)。后端写,见 merge_backend_owned。
    #[serde(default)]
    pub tray_hint_shown: bool,
    /// 未知扩展字段无损保留（跨版本升级/共存兼容）。
    #[serde(
        flatten,
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

fn default_text_encoding() -> TextEncoding {
    TextEncoding::Ascii
}

fn default_send_halfwidth_punct() -> bool {
    true
}

fn default_show_suggest_tab() -> bool {
    true
}

fn default_show_main_panel() -> bool {
    true
}

fn default_show_mcp_tab() -> bool {
    false
}

fn default_show_data_tab() -> bool {
    true
}

/// 后台运行的默认值,单独收在这里便于一处改。默认关:新用户拿到的是和其他串口工具
/// 一致的体验(关窗即退、不占口),需要给 agent 当常驻服务的人在设置里打开。
pub fn default_background_mode() -> bool {
    false
}

fn default_log_font_size() -> u32 {
    14
}

fn default_log_line_height() -> f64 {
    1.6
}

fn default_log_dir_label() -> String {
    "short".into()
}

fn default_log_font_latin() -> String {
    "default".into()
}

fn default_log_font_cjk() -> String {
    "default".into()
}

fn default_qc_font_size() -> u32 {
    13
}

fn default_qc_input_height() -> u32 {
    28
}

fn default_qc_row_gap() -> u32 {
    4
}

fn default_qc_font_family() -> String {
    "default".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuickCommand {
    pub label: String,
    pub content: String,
    pub mode: DisplayMode,
    pub line_ending: LineEnding,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PresetSettings {
    /// 用户自定义的预设波特率，会追加到连接栏波特率下拉中。
    #[serde(default = "default_baud_rates")]
    pub baud_rates: Vec<u32>,
    /// 主题预设 key：preset-1..preset-4 或 custom，默认 preset-1
    #[serde(default = "default_theme")]
    pub theme: String,
    /// 兼容旧版自定义色板。切换预设时保留原值，避免覆盖已有配色。
    #[serde(default)]
    pub custom_theme: std::collections::BTreeMap<String, String>,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

fn default_baud_rates() -> Vec<u32> {
    vec![9600, 115200, 921600]
}

fn default_theme() -> String {
    "preset-1".into()
}

impl Default for PresetSettings {
    fn default() -> Self {
        PresetSettings {
            baud_rates: default_baud_rates(),
            theme: default_theme(),
            custom_theme: Default::default(),
            extra: Default::default(),
        }
    }
}

/// 两版共用 Agent 的固定地址。
pub const DEFAULT_MCP_PORT: u16 = 34594;

/// MCP 服务设置。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct McpSettings {
    /// 打开软件时是否自动启动 MCP server（默认 true）。
    /// 改后需重启软件生效（setup 时读一次决定是否起 server）。
    #[serde(default = "default_mcp_auto_start")]
    pub auto_start: bool,
    /// MCP server 首选监听端口。
    /// 端口被占用时只提示，不自动改用其他端口。
    /// 实际绑定端口见设置页(get_mcp_status)与 registry。
    /// 客户端的固定 URL 需与实际端口一致；端口变化后需更新客户端配置。
    #[serde(default = "default_mcp_port")]
    pub port: u16,
    /// 旧开发版曾把默认端口迁移到 34694，恢复后清除此标志。
    #[serde(default)]
    pub gpui_port_migrated: bool,
    /// 用户已在末窗提示中明确选择退出或托盘常驻。取消不算一次选择。
    #[serde(default)]
    pub background_prompt_answered: bool,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

fn default_mcp_auto_start() -> bool {
    true
}

fn default_mcp_port() -> u16 {
    DEFAULT_MCP_PORT
}

impl Default for McpSettings {
    fn default() -> Self {
        McpSettings {
            auto_start: default_mcp_auto_start(),
            port: default_mcp_port(),
            gpui_port_migrated: false,
            background_prompt_answered: false,
            extra: Default::default(),
        }
    }
}

/// 输入框指令联想设置:知识库手册索引接入 + 联想开关。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandIndexSettings {
    /// 知识库服务器地址,如 http://127.0.0.1:8200;空 = 未配置,联想只用发送历史。
    /// 空 = 用编译期注入的内置地址(见 builtin_base_url);两者都空才是"未配置"。
    /// 注入值只作运行时兜底、不写进这里,所以 settings.json 里不会出现内网地址,
    /// 设置页的地址框也是空的(显示"已内置")。取生效值走 effective_base_url()。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    // 注意:这里**没有** api_key 字段。Settings 会发给前端(devtools 可见)、发给 MCP 的
    // get_settings 工具(端点无鉴权)、整份写进 settings.json;key 存在这里等于三处明文。
    // 它改存 config/secret.rs(DPAPI 加密的独立文件),老配置里的 api_key 键由
    // config::migrate 搬走后被 serde 自动忽略(本结构没有 deny_unknown_fields)。
    /// 手册 id 排除名单:不在此列的手册都参与候选,新出现的手册默认参与
    #[serde(default)]
    pub disabled_doc_ids: Vec<i64>,
    /// 启动时后台刷新一次缓存(仅在地址与 key 都非空时)
    #[serde(default = "default_true")]
    pub auto_refresh: bool,
    /// 联想总开关
    #[serde(default = "default_true")]
    pub suggest_enabled: bool,
    /// 弹出门槛:输入(去首尾空格)至少这么多字符才给候选。默认 2
    #[serde(default = "default_suggest_min_chars")]
    pub suggest_min_chars: u32,
    /// 算门槛时忽略 AT / AT+ / AT& 前缀。默认开:模组指令几乎全以 AT+ 开头,
    /// 按原样算的话"AT""AT+"这两步就命中整本手册,而它们是打任何指令的必经之路。
    /// 关掉即回到"按输入的字符数算"。
    #[serde(default = "default_true")]
    pub suggest_ignore_at_prefix: bool,
    /// 手册候选上限。默认 20
    #[serde(default = "default_suggest_max_manual")]
    pub suggest_max_manual: u32,
    /// 历史候选上限(只管输入时的联想;空输入按 ↑ 翻历史不受此限)。默认 10
    #[serde(default = "default_suggest_max_history")]
    pub suggest_max_history: u32,
    /// 发送历史留存条数上限(send-history.json)。调小后多余的最旧记录在保存设置时就被裁掉。
    /// 注意与 suggest_max_history 的区别:那个管"联想里显示几条",这个管"总共留几条"。
    #[serde(default = "default_history_limit")]
    pub history_limit: u32,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

fn default_true() -> bool {
    true
}

fn default_suggest_min_chars() -> u32 {
    2
}

fn default_suggest_max_manual() -> u32 {
    20
}

fn default_suggest_max_history() -> u32 {
    10
}

/// 内置知识库地址:**构建时**设 NEOSERIAL_KB_BASE_URL 即编译进二进制,作为用户没填时的兜底。
/// 不设 = 空 = 未配置,联想只用发送历史。Key 那半边见 secret::builtin_api_key。
///
/// 这么绕一下是为了让 key 不进仓库:CI 从 GitHub Secrets 注入,本地开发写
/// src-tauri/.cargo/config.toml 的 [env](已 gitignore)。改了环境变量要重新编译才生效
/// (build.rs 里有 rerun-if-env-changed)。注意注入值随二进制分发、strings 可见,
/// 只适合内网只读接口这类场景。
///
/// 与旧版的区别:注入值不再作为 serde default 物化进 Settings。物化会把它写进每台机器的
/// settings.json、显示在设置页的输入框里——"留默认值但不显示出来"就落空了。
pub(crate) fn builtin_base_url() -> String {
    clean_injected(option_env!("NEOSERIAL_KB_BASE_URL"))
}

/// 注入值的清洗:去首尾空白,再剥掉外层引号。
/// TOML 的 [env] 段语法上必须带引号,而 CI secret 输入框、shell export 不要引号——
/// 两边写法不同,很容易把引号一起粘进来。带引号的地址会变成 `"http://h:8200"`,
/// 请求报个看不懂的连接错误;带引号的 Key 则是 401。这里直接剥掉。
pub(crate) fn clean_injected(raw: Option<&str>) -> String {
    raw.unwrap_or("")
        .trim()
        .trim_matches(&['"', '\''][..])
        .trim()
        .to_string()
}

fn default_history_limit() -> u32 {
    crate::config::send_history::SEND_HISTORY_DEFAULT_MAX as u32
}

impl CommandIndexSettings {
    /// 实际请求知识库时用的地址:用户填的优先,否则内置注入值,都没有则空(=未配置)。
    /// Key 那半边是 secret::effective_api_key()。
    pub fn effective_base_url(&self) -> String {
        let user = self.base_url.trim();
        if user.is_empty() {
            builtin_base_url()
        } else {
            user.to_string()
        }
    }

    /// 存量配置归一化:早先版本把注入的内置地址物化进了 settings.json。
    /// 与内置值相同就当"用户没配"清掉——行为等价(effective 还是它),
    /// 而且下次保存就从磁盘上消失,设置页也不再显示内网地址。
    pub(crate) fn normalize(&mut self) {
        let builtin = builtin_base_url();
        if !builtin.is_empty() && self.base_url.trim() == builtin {
            self.base_url.clear();
        }
        // 旧版明文 api_key 经 config::migrate 搬进 DPAPI 凭据文件，绝不作为未知字段留盘。
        self.extra.remove("api_key");
    }
}

impl Default for CommandIndexSettings {
    fn default() -> Self {
        CommandIndexSettings {
            base_url: String::new(),
            disabled_doc_ids: Vec::new(),
            auto_refresh: default_true(),
            suggest_enabled: default_true(),
            suggest_min_chars: default_suggest_min_chars(),
            suggest_ignore_at_prefix: default_true(),
            suggest_max_manual: default_suggest_max_manual(),
            suggest_max_history: default_suggest_max_history(),
            history_limit: default_history_limit(),
            extra: Default::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdaterSettings {
    pub auto_check: bool,
    pub source_url: String,
    pub(crate) applied_source_url: String,
    pub last_check_at: u64,
    pub checked_version: String,
    pub available_version: String,
    pub release_notes: String,
    pub ignored_version: String,
    pub snoozed_version: String,
    pub snooze_until: u64,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

impl Default for UpdaterSettings {
    fn default() -> Self {
        Self {
            auto_check: true,
            source_url: String::new(),
            applied_source_url: String::new(),
            last_check_at: 0,
            checked_version: String::new(),
            available_version: String::new(),
            release_notes: String::new(),
            ignored_version: String::new(),
            snoozed_version: String::new(),
            snooze_until: 0,
            extra: Default::default(),
        }
    }
}

impl UpdaterSettings {
    fn activate_saved_source(&mut self) -> bool {
        let source = crate::ui_logic::updater::normalize_custom_source(&self.source_url)
            .unwrap_or_else(|error| {
                log::warn!("自定义更新地址无效，使用默认更新源。{error}");
                String::new()
            });
        if self.applied_source_url == source {
            return false;
        }
        // 当前进程可以使用旧源直到退出，因此只在新进程启动时清除它的检查结果。
        self.applied_source_url = source;
        self.last_check_at = 0;
        self.checked_version.clear();
        self.available_version.clear();
        self.release_notes.clear();
        true
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub updater: UpdaterSettings,
    pub version: u32,
    pub window: WindowSettings,
    pub serial_defaults: SerialDefaults,
    pub last_port: String,
    pub ui: UiSettings,
    pub command_groups: Vec<CommandGroup>,
    pub error_keywords: Vec<String>,
    /// 预设项（预设波特率等）。旧配置缺该字段时取默认。
    #[serde(default)]
    pub presets: PresetSettings,
    /// MCP 服务设置。旧配置缺该字段时取默认（auto_start=true）。
    #[serde(default)]
    pub mcp: McpSettings,
    /// 指令联想设置。旧配置缺该字段时取默认(联想开、只用历史)。
    #[serde(default)]
    pub command_index: CommandIndexSettings,
    /// 顶层未知扩展字段无损保留（计划第 3.4 节）。
    #[serde(
        flatten,
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

impl Settings {
    pub fn default_settings() -> Self {
        Settings {
            updater: UpdaterSettings::default(),
            version: CONFIG_VERSION,
            window: WindowSettings {
                width: 1100,
                height: 720,
                x: 100,
                y: 80,
                extra: Default::default(),
            },
            serial_defaults: SerialDefaults {
                baud_rate: 115200,
                data_bits: DataBits::Eight,
                parity: Parity::None,
                stop_bits: StopBits::One,
                flow_control: FlowControl::None,
                extra: Default::default(),
            },
            last_port: String::new(),
            ui: UiSettings {
                display_mode: DisplayMode::Ascii,
                line_ending: LineEnding::Crlf,
                auto_scroll: true,
                pause_follow_on_scroll: false,
                ring_buffer_capacity: 5000,
                log_buffer_max_bytes: default_log_buffer_max_bytes(),
                show_timestamp: true,
                show_line_index: false,
                log_send: true,
                log_font_size: default_log_font_size(),
                log_line_height: default_log_line_height(),
                log_dir_label: default_log_dir_label(),
                log_font_latin: default_log_font_latin(),
                log_font_cjk: default_log_font_cjk(),
                qc_font_size: default_qc_font_size(),
                qc_input_height: default_qc_input_height(),
                qc_row_gap: default_qc_row_gap(),
                qc_font_family: default_qc_font_family(),
                text_encoding: default_text_encoding(),
                send_halfwidth_punct: default_send_halfwidth_punct(),
                background_mode: default_background_mode(),
                show_log_tools: false,
                show_file_log_panel: default_show_main_panel(),
                show_suggest_tab: default_show_suggest_tab(),
                show_mcp_tab: default_show_mcp_tab(),
                show_data_tab: default_show_data_tab(),
                hidden_data_tools: Vec::new(),
                codec_default_encoding: CodecTextEncoding::Utf8,
                hidden_codec_operations: Vec::new(),
                sms_default_smsc: String::new(),
                sms_default_encoding: SmsDefaultEncoding::Auto,
                sms_default_validity_period: None,
                hidden_data_fill_patterns: Vec::new(),
                hidden_checksum_algorithms: Vec::new(),
                hex_compact: false,
                tray_hint_shown: false,
                extra: Default::default(),
            },
            command_groups: vec![CommandGroup::default_group()],
            error_keywords: vec![
                "ERROR".into(),
                "FAIL".into(),
                "+CME ERROR".into(),
                "+CMS ERROR".into(),
            ],
            presets: PresetSettings::default(),
            mcp: McpSettings::default(),
            command_index: CommandIndexSettings::default(),
            extra: Default::default(),
        }
    }

    /// 从指定路径加载配置。文件不存在 → 默认；损坏 → 备份为 `.bad` + 默认。
    pub fn load_from(path: &Path) -> Self {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(_) => return Self::default_settings(),
        };
        // 先尝试新格式
        if let Ok(mut s) = serde_json::from_str::<Settings>(&text) {
            s.command_index.normalize();
            return s;
        }
        // 再尝试旧格式迁移（quick_commands → command_groups）
        if let Ok(legacy) = serde_json::from_str::<LegacySettings>(&text) {
            return legacy.migrate();
        }
        // 都失败：备份 + 默认
        let _ = fs::rename(path, path.with_extension("json.bad"));
        Self::default_settings()
    }

    /// 仅用于 GPUI 启动。在已确认的 GPUI 数据根内迁移，通用配置读取不改写端口。
    pub(crate) fn load_for_gpui(path: &Path) -> Self {
        let mut settings = Self::load_from(path);
        let mut changed = settings.updater.activate_saved_source();
        // 仅撤销此前开发版标记过的迁移。未标记的显式 34694 仍视为自定义端口。
        if settings.mcp.gpui_port_migrated {
            changed = true;
            settings.mcp.gpui_port_migrated = false;
            if settings.mcp.port == 34694 {
                settings.mcp.port = DEFAULT_MCP_PORT;
            }
        }
        if changed {
            if let Err(error) = settings.save_to(path) {
                log::warn!("保存启动设置失败，下次启动会重试。{error}");
            }
        }
        settings
    }

    /// 前端和 MCP 可能回写旧快照，保留后端持有的提示状态、端口迁移标记与扩展字段。
    pub fn merge_backend_owned(&mut self, current: &Settings) {
        self.ui.tray_hint_shown = current.ui.tray_hint_shown;
        self.mcp.gpui_port_migrated = current.mcp.gpui_port_migrated;
        self.mcp.background_prompt_answered = current.mcp.background_prompt_answered;
        self.updater
            .source_url
            .clone_from(&current.updater.source_url);
        self.updater
            .applied_source_url
            .clone_from(&current.updater.applied_source_url);
        for (k, v) in &current.extra {
            self.extra.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &current.window.extra {
            self.window
                .extra
                .entry(k.clone())
                .or_insert_with(|| v.clone());
        }
        for (k, v) in &current.serial_defaults.extra {
            self.serial_defaults
                .extra
                .entry(k.clone())
                .or_insert_with(|| v.clone());
        }
        for (k, v) in &current.ui.extra {
            self.ui.extra.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &current.presets.extra {
            self.presets
                .extra
                .entry(k.clone())
                .or_insert_with(|| v.clone());
        }
        for (k, v) in &current.mcp.extra {
            self.mcp.extra.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &current.command_index.extra {
            if k != "api_key" {
                self.command_index
                    .extra
                    .entry(k.clone())
                    .or_insert_with(|| v.clone());
            }
        }
        for (k, v) in &current.updater.extra {
            self.updater
                .extra
                .entry(k.clone())
                .or_insert_with(|| v.clone());
        }
        self.command_index.normalize();
    }

    /// 首次收进托盘的提示只发一次:未发过则置标记并返回 true(调用方负责落盘与发通知)。
    pub fn mark_tray_hint_shown(&mut self) -> bool {
        if self.ui.tray_hint_shown {
            return false;
        }
        self.ui.tray_hint_shown = true;
        true
    }

    /// 保存配置到指定路径。目录不存在会创建（先写 `.tmp` 再改名原子替换）。
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)
    }

    /// 局部更新:以本份(后端内存态)为底,把 `patch` 深合并进来并校验,返回新 Settings;
    /// 不改 self。patch 是 Settings 的任意子集:对象按键递归合并,数组与标量整体替换。
    /// 各窗口只回写自己改动的字段——原先前端整份回写,持旧快照的窗口一保存就把别处
    /// (另一窗口的设置页、agent)刚改的字段冲回旧值。
    /// 合并结果反序列化失败(类型不对、端口越界等)→ Err,内存与磁盘都不动。
    pub fn apply_patch(&self, patch: &serde_json::Value) -> Result<Settings, String> {
        if !patch.is_object() {
            return Err("设置补丁必须是对象".into());
        }
        let mut merged = serde_json::to_value(self).map_err(|e| e.to_string())?;
        deep_merge(&mut merged, patch);
        let mut next: Settings =
            serde_json::from_value(merged).map_err(|e| format!("设置值无效: {}", e))?;
        next.ui.sms_default_smsc = next.ui.sms_default_smsc.trim().to_string();
        if !next.ui.sms_default_smsc.is_empty() {
            let digits = next
                .ui
                .sms_default_smsc
                .strip_prefix('+')
                .unwrap_or(&next.ui.sms_default_smsc);
            if digits.is_empty() || digits.len() > 20 || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return Err("默认短信中心号码需为 1–20 位数字，可带 +，或留空使用模组设置".into());
            }
        }
        // 后端持有字段与版本号不由补丁改，并剥离任何明文 api_key
        next.merge_backend_owned(self);
        if let Some(source) = patch
            .pointer("/updater/source_url")
            .and_then(|url| url.as_str())
        {
            next.updater.source_url = crate::ui_logic::updater::normalize_custom_source(source)?;
        }
        next.version = self.version;
        Ok(next)
    }
}

/// JSON 深合并:两边都是对象则按键递归,否则用 patch 的值整体替换(数组也是整体替换,
/// 不做元素级合并——波特率列表、手册排除名单都是"整份提交"的语义)。
fn deep_merge(base: &mut serde_json::Value, patch: &serde_json::Value) {
    match (base, patch) {
        (serde_json::Value::Object(b), serde_json::Value::Object(p)) => {
            for (k, v) in p {
                match b.get_mut(k) {
                    Some(slot) if slot.is_object() && v.is_object() => deep_merge(slot, v),
                    _ => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, p) => *b = p.clone(),
    }
}

/// 旧版配置（quick_commands）。用于向后兼容迁移。
#[derive(Deserialize)]
struct LegacySettings {
    version: u32,
    window: WindowSettings,
    serial_defaults: SerialDefaults,
    last_port: String,
    ui: LegacyUi,
    quick_commands: Vec<QuickCommand>,
    error_keywords: Vec<String>,
    #[serde(flatten, default)]
    extra: std::collections::BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct LegacyUi {
    display_mode: DisplayMode,
    line_ending: LineEnding,
    auto_scroll: bool,
    ring_buffer_capacity: usize,
    #[serde(flatten, default)]
    extra: std::collections::BTreeMap<String, serde_json::Value>,
}

impl LegacySettings {
    fn migrate(self) -> Settings {
        let def = Settings::default_settings();
        Settings {
            version: self.version,
            window: self.window,
            serial_defaults: self.serial_defaults,
            last_port: self.last_port,
            ui: UiSettings {
                display_mode: self.ui.display_mode,
                line_ending: self.ui.line_ending,
                auto_scroll: self.ui.auto_scroll,
                pause_follow_on_scroll: false,
                ring_buffer_capacity: self
                    .ui
                    .ring_buffer_capacity
                    .clamp(MIN_LOG_LINES, MAX_LOG_LINES),
                log_buffer_max_bytes: def.ui.log_buffer_max_bytes,
                show_timestamp: def.ui.show_timestamp,
                show_line_index: false,
                log_send: def.ui.log_send,
                log_font_size: def.ui.log_font_size,
                log_line_height: def.ui.log_line_height,
                log_dir_label: def.ui.log_dir_label,
                log_font_latin: default_log_font_latin(),
                log_font_cjk: default_log_font_cjk(),
                qc_font_size: default_qc_font_size(),
                qc_input_height: default_qc_input_height(),
                qc_row_gap: default_qc_row_gap(),
                qc_font_family: default_qc_font_family(),
                text_encoding: default_text_encoding(),
                send_halfwidth_punct: default_send_halfwidth_punct(),
                background_mode: default_background_mode(),
                show_log_tools: false,
                show_file_log_panel: default_show_main_panel(),
                show_suggest_tab: default_show_suggest_tab(),
                show_mcp_tab: default_show_mcp_tab(),
                show_data_tab: default_show_data_tab(),
                hidden_data_tools: Vec::new(),
                codec_default_encoding: CodecTextEncoding::Utf8,
                hidden_codec_operations: Vec::new(),
                sms_default_smsc: String::new(),
                sms_default_encoding: SmsDefaultEncoding::Auto,
                sms_default_validity_period: None,
                hidden_data_fill_patterns: Vec::new(),
                hidden_checksum_algorithms: Vec::new(),
                hex_compact: false,
                tray_hint_shown: false,
                extra: self.ui.extra,
            },
            command_groups: vec![CommandGroup {
                name: "默认".into(),
                items: self
                    .quick_commands
                    .into_iter()
                    .map(|q| crate::config::command_group::CommandItem {
                        label: q.label,
                        content: q.content,
                        mode: q.mode,
                        line_ending: q.line_ending,
                        enabled: true,
                    })
                    .collect(),
            }],
            error_keywords: self.error_keywords,
            presets: PresetSettings::default(),
            mcp: def.mcp.clone(),
            updater: UpdaterSettings::default(),
            command_index: CommandIndexSettings::default(),
            extra: self.extra,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_has_version() {
        let s = Settings::default_settings();
        assert_eq!(s.version, 1);
        assert_eq!(s.serial_defaults.baud_rate, 115200);
        assert_eq!(s.ui.ring_buffer_capacity, 5000);
    }

    #[test]
    fn test_updater_settings_compatibility_and_persistence() {
        let mut old = serde_json::to_value(Settings::default_settings()).unwrap();
        old.as_object_mut().unwrap().remove("updater");
        let restored: Settings = serde_json::from_value(old).unwrap();
        assert!(restored.updater.auto_check);
        let changed = restored
            .apply_patch(&serde_json::json!({ "updater": {
                "auto_check": false, "last_check_at": 12345,
                "checked_version": "0.3.7", "available_version": "0.3.8",
                "ignored_version": "0.3.8", "snoozed_version": "0.3.8",
                "snooze_until": 604800000
            }}))
            .unwrap();
        let reloaded: Settings =
            serde_json::from_str(&serde_json::to_string(&changed).unwrap()).unwrap();
        assert!(!reloaded.updater.auto_check);
        assert_eq!(reloaded.updater.ignored_version, "0.3.8");
        assert_eq!(reloaded.updater.snooze_until, 604800000);
        let partial = reloaded
            .apply_patch(&serde_json::json!({ "updater": { "auto_check": true } }))
            .unwrap();
        assert!(partial.updater.auto_check);
        assert_eq!(partial.updater.available_version, "0.3.8");
        assert_eq!(
            partial.ui.ring_buffer_capacity,
            restored.ui.ring_buffer_capacity
        );
    }

    #[test]
    fn custom_update_source_takes_effect_on_startup_and_invalidates_the_old_check() {
        use crate::ui_logic::updater::UpdateChannelConfig;

        let dir = std::env::temp_dir().join(format!("neo-update-source-{}", std::process::id()));
        let path = dir.join("settings.json");
        let base = Settings::default_settings();
        let source = "http://updates.example/neoserial/latest-gpui.json";
        let saved = base
            .apply_patch(&serde_json::json!({ "updater": {
                "source_url": format!(" {source} "),
                "last_check_at": 123,
                "checked_version": "0.4.0",
                "available_version": "0.4.1",
                "release_notes": "Old source",
                "auto_check": false,
            }}))
            .unwrap();
        assert_eq!(saved.updater.last_check_at, 123);
        let defaults = UpdateChannelConfig::default_gpui();
        let mut running = defaults.clone();
        running.use_saved_source(&saved.updater);
        assert_eq!(running.endpoints, defaults.endpoints);
        saved.save_to(&path).unwrap();

        let active = Settings::load_for_gpui(&path);
        assert_eq!(active.updater.last_check_at, 0);
        assert!(active.updater.checked_version.is_empty());
        assert!(active.updater.available_version.is_empty());
        assert!(active.updater.release_notes.is_empty());
        assert!(!active.updater.auto_check);
        assert_eq!(serde_json::json!(&active.updater)["source_url"], source);
        running.use_saved_source(&active.updater);
        assert_eq!(running.endpoints[0], source);
        assert_eq!(running.endpoints[1], defaults.endpoints[1]);
        assert_eq!(running.endpoints[2], defaults.endpoints[0]);
        assert_eq!(running.pubkey, defaults.pubkey);
        assert_eq!(running.custom_http_source.as_deref(), Some(source));
        let mut isolated = UpdateChannelConfig::for_local_test("http://127.0.0.1/feed", "test");
        isolated.use_saved_source(&active.updater);
        assert_eq!(isolated.endpoints, ["http://127.0.0.1/feed"]);
        assert!(isolated.custom_http_source.is_none());

        let mut stale = base;
        stale.merge_backend_owned(&active);
        assert_eq!(stale.updater.source_url, source);
        assert_eq!(stale.updater.applied_source_url, source);

        let mut cached = active;
        cached.updater.last_check_at = 456;
        cached.save_to(&path).unwrap();
        assert_eq!(Settings::load_for_gpui(&path).updater.last_check_at, 456);

        let cleared = cached
            .apply_patch(&serde_json::json!({"updater":{"source_url":"  "}}))
            .unwrap();
        cleared.save_to(&path).unwrap();
        let restored = Settings::load_for_gpui(&path);
        assert_eq!(restored.updater.last_check_at, 0);
        assert_eq!(serde_json::json!(&restored.updater)["source_url"], "");
        let mut running = defaults.clone();
        running.use_saved_source(&restored.updater);
        assert_eq!(running.endpoints, defaults.endpoints);
        assert!(running.custom_http_source.is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn custom_update_source_rejects_invalid_and_classic_addresses() {
        let base = Settings::default_settings();
        for source in [
            "http://updates.example/latest-gpui.json",
            "https://updates.example/latest-gpui.json",
        ] {
            let next = base
                .apply_patch(&serde_json::json!({ "updater": { "source_url": source } }))
                .unwrap();
            assert_eq!(next.updater.source_url, source);
        }
        for source in [
            "latest-gpui.json",
            "ftp://updates.example/latest-gpui.json",
            "http://user:password@updates.example/latest-gpui.json",
            "https://user:password@updates.example/latest-gpui.json",
            "http://updates.example/latest.json",
            "https://updates.example/latest.json",
        ] {
            assert!(base
                .apply_patch(&serde_json::json!({ "updater": { "source_url": source } }))
                .is_err());
        }
    }

    #[test]
    fn test_log_retention_defaults_and_old_capacity() {
        let mut old = serde_json::to_value(Settings::default_settings()).unwrap();
        old["ui"]
            .as_object_mut()
            .unwrap()
            .remove("log_buffer_max_bytes");
        old["ui"]["ring_buffer_capacity"] = serde_json::json!(100000);
        let restored: Settings = serde_json::from_value(old).unwrap();
        assert_eq!(restored.ui.ring_buffer_capacity, 10000);
        let saved = serde_json::to_value(restored).unwrap();
        assert_eq!(saved["ui"]["log_buffer_max_bytes"], 4 * 1024 * 1024);
    }

    #[test]
    fn test_log_retention_patch_ranges_and_persistence() {
        let base = Settings::default_settings();
        let next = base
            .apply_patch(&serde_json::json!({"ui": {
                "ring_buffer_capacity": 100000,
                "log_buffer_max_bytes": 100 * 1024 * 1024,
            }}))
            .unwrap();
        let saved = serde_json::to_value(&next).unwrap();
        assert_eq!(saved["ui"]["ring_buffer_capacity"], 10000);
        assert_eq!(saved["ui"]["log_buffer_max_bytes"], 16 * 1024 * 1024);
        let low = next
            .apply_patch(&serde_json::json!({"ui": {
                "ring_buffer_capacity": 0, "log_buffer_max_bytes": 0,
            }}))
            .unwrap();
        let serialized = serde_json::to_value(low).unwrap();
        assert_eq!(serialized["ui"]["ring_buffer_capacity"], 1000);
        assert_eq!(serialized["ui"]["log_buffer_max_bytes"], 1024 * 1024);
        for invalid in [
            serde_json::Value::Null,
            serde_json::json!("4 MiB"),
            serde_json::json!(-1),
        ] {
            assert!(base
                .apply_patch(&serde_json::json!({"ui":{"log_buffer_max_bytes":invalid}}))
                .is_err());
        }
    }

    #[test]
    fn test_default_quick_commands() {
        let s = Settings::default_settings();
        assert!(!s.command_groups.is_empty());
        assert_eq!(s.command_groups[0].items[0].label, "AT");
    }

    #[test]
    fn test_serde_roundtrip() {
        let s = Settings::default_settings();
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.version, s.version);
        assert_eq!(back.serial_defaults.baud_rate, s.serial_defaults.baud_rate);
        assert_eq!(back.command_groups.len(), s.command_groups.len());
    }

    #[test]
    fn test_display_mode_serde() {
        let json = serde_json::to_string(&DisplayMode::Hex).unwrap();
        assert_eq!(json, "\"Hex\"");
    }

    #[test]
    fn test_line_ending_in_settings() {
        let s = Settings::default_settings();
        assert_eq!(s.ui.line_ending, LineEnding::Crlf);
    }

    #[test]
    fn test_load_missing_file_returns_default() {
        // 用 temp 目录隔离，不碰真实 APPDATA
        let dir =
            std::env::temp_dir().join(format!("neoserial_test_{}_missing", std::process::id()));
        let path = dir.join("settings.json");
        // 不创建文件 → load_from 应返回 default
        let loaded = Settings::load_from(&path);
        let def = Settings::default_settings();
        assert_eq!(loaded.version, def.version);
        assert_eq!(
            loaded.serial_defaults.baud_rate,
            def.serial_defaults.baud_rate
        );
        assert_eq!(loaded.command_groups.len(), def.command_groups.len());
    }

    #[test]
    fn test_load_corrupt_file_backed_up_and_default() {
        let dir =
            std::env::temp_dir().join(format!("neoserial_test_{}_corrupt", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        // 写一个损坏的 JSON
        std::fs::write(&path, b"{invalid json").unwrap();

        let loaded = Settings::load_from(&path);
        let def = Settings::default_settings();
        assert_eq!(loaded.version, def.version);
        assert_eq!(
            loaded.serial_defaults.baud_rate,
            def.serial_defaults.baud_rate
        );

        // 原文件应被重命名为 settings.json.bad
        assert!(!path.exists(), "原损坏文件应已被重命名");
        let bad_path = path.with_extension("json.bad");
        assert!(bad_path.exists(), "损坏文件应被备份为 .bad");
        // .bad 内容应与原损坏内容一致
        let bad_content = std::fs::read_to_string(&bad_path).unwrap();
        assert_eq!(bad_content, "{invalid json");

        // 清理
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_save_then_load_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("neoserial_test_{}_roundtrip", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        // 构造自定义 settings（非默认值，确保 roundtrip 真实有效）
        let mut original = Settings::default_settings();
        original.last_port = "COM7".into();
        original.serial_defaults.baud_rate = 9600;
        original.serial_defaults.data_bits = DataBits::Seven;
        original.serial_defaults.parity = Parity::Even;
        original.ui.display_mode = DisplayMode::Hex;
        original.ui.auto_scroll = false;
        original.ui.pause_follow_on_scroll = true;
        original.ui.line_ending = LineEnding::Lf;
        original.error_keywords = vec!["MYERR".into()];

        original.save_to(&path).expect("save should succeed");

        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.last_port, "COM7");
        assert_eq!(loaded.serial_defaults.baud_rate, 9600);
        assert_eq!(loaded.serial_defaults.data_bits, DataBits::Seven);
        assert_eq!(loaded.serial_defaults.parity, Parity::Even);
        assert_eq!(loaded.ui.display_mode, DisplayMode::Hex);
        assert!(!loaded.ui.auto_scroll);
        assert!(loaded.ui.pause_follow_on_scroll);
        assert_eq!(loaded.ui.line_ending, LineEnding::Lf);
        assert_eq!(loaded.error_keywords, vec!["MYERR".to_string()]);

        // 清理
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_default_has_display_switches() {
        let s = Settings::default_settings();
        assert!(s.ui.show_timestamp);
        assert!(s.ui.log_send);
    }

    #[test]
    fn test_pause_follow_on_scroll_defaults_and_old_settings() {
        let mut serialized = serde_json::to_value(Settings::default_settings()).unwrap();
        assert_eq!(serialized["ui"]["pause_follow_on_scroll"], false);
        serialized["ui"]
            .as_object_mut()
            .unwrap()
            .remove("pause_follow_on_scroll");
        let restored: Settings = serde_json::from_value(serialized).unwrap();
        assert!(!restored.ui.pause_follow_on_scroll);
    }

    #[test]
    fn test_pause_follow_on_scroll_patches_and_roundtrip() {
        let mut settings = Settings::default_settings();
        for enabled in [true, false] {
            settings = settings
                .apply_patch(&serde_json::json!({
                    "ui": { "pause_follow_on_scroll": enabled }
                }))
                .unwrap();
            settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
            assert_eq!(settings.ui.pause_follow_on_scroll, enabled);
            assert!(settings.ui.auto_scroll);
            assert!(settings.ui.log_send);
        }
    }

    #[test]
    fn test_main_panel_visibility_defaults_and_old_settings() {
        let mut serialized = serde_json::to_value(Settings::default_settings()).unwrap();
        assert_eq!(serialized["ui"]["show_log_tools"], false);
        assert_eq!(serialized["ui"]["show_file_log_panel"], true);
        let ui = serialized["ui"].as_object_mut().unwrap();
        ui.remove("show_log_tools");
        ui.remove("show_file_log_panel");
        let restored: Settings = serde_json::from_value(serialized).unwrap();
        let roundtrip = serde_json::to_value(restored).unwrap();
        assert_eq!(roundtrip["ui"]["show_log_tools"], false);
        assert_eq!(roundtrip["ui"]["show_file_log_panel"], true);
    }

    #[test]
    fn test_main_panel_visibility_patches_and_roundtrip() {
        let base = Settings::default_settings();
        for (show_tools, show_files) in [(false, true), (true, false), (false, false), (true, true)]
        {
            let next = base
                .apply_patch(&serde_json::json!({ "ui": {
                "show_log_tools": show_tools,
                "show_file_log_panel": show_files,
            } }))
                .unwrap();
            let restored: Settings =
                serde_json::from_str(&serde_json::to_string(&next).unwrap()).unwrap();
            let serialized = serde_json::to_value(restored).unwrap();
            assert_eq!(serialized["ui"]["show_log_tools"], show_tools);
            assert_eq!(serialized["ui"]["show_file_log_panel"], show_files);
            assert_eq!(serialized["ui"]["show_timestamp"], base.ui.show_timestamp);
            assert_eq!(serialized["mcp"]["auto_start"], base.mcp.auto_start);
        }
    }

    /// 后台运行默认值收在 default_background_mode() 一处;首次收后台提示尚未显示。
    #[test]
    fn test_default_background_mode_follows_constant() {
        let s = Settings::default_settings();
        assert_eq!(s.ui.background_mode, default_background_mode());
        assert!(!s.ui.tray_hint_shown);
    }

    /// 旧配置没有 background_mode 键 → 取默认常量,而不是 bool 的 false。
    #[test]
    fn test_missing_background_mode_takes_default() {
        let mut v = serde_json::to_value(Settings::default_settings()).unwrap();
        v["ui"].as_object_mut().unwrap().remove("background_mode");
        let s: Settings = serde_json::from_value(v).unwrap();
        assert_eq!(s.ui.background_mode, default_background_mode());
    }

    #[test]
    fn test_missing_show_data_tab_takes_default() {
        let mut v = serde_json::to_value(Settings::default_settings()).unwrap();
        v["ui"].as_object_mut().unwrap().remove("show_data_tab");
        let s: Settings = serde_json::from_value(v).unwrap();
        assert!(s.ui.show_data_tab);
    }

    #[test]
    fn test_data_tool_visibility_defaults_and_roundtrip() {
        let mut old = serde_json::to_value(Settings::default_settings()).unwrap();
        old["ui"]
            .as_object_mut()
            .unwrap()
            .remove("hidden_data_tools");
        let restored: Settings = serde_json::from_value(old).unwrap();
        let serialized = serde_json::to_value(&restored).unwrap();
        assert_eq!(serialized["ui"]["hidden_data_tools"], serde_json::json!([]));
        let next = restored
            .apply_patch(&serde_json::json!({
                "ui": { "hidden_data_tools": ["codec", "frame_builder"] }
            }))
            .unwrap();
        let serialized = serde_json::to_value(next).unwrap();
        assert_eq!(
            serialized["ui"]["hidden_data_tools"],
            serde_json::json!(["codec", "frame_builder"])
        );
    }

    #[test]
    fn test_sms_defaults_compatibility_patch_and_clear() {
        let mut old = serde_json::to_value(Settings::default_settings()).unwrap();
        for key in [
            "sms_default_smsc",
            "sms_default_encoding",
            "sms_default_validity_period",
        ] {
            old["ui"].as_object_mut().unwrap().remove(key);
        }
        let restored: Settings = serde_json::from_value(old).unwrap();
        let json = serde_json::to_value(&restored).unwrap();
        assert_eq!(json["ui"]["sms_default_smsc"], "");
        assert_eq!(json["ui"]["sms_default_encoding"], "auto");
        assert!(json["ui"]["sms_default_validity_period"].is_null());
        let next = restored.apply_patch(&serde_json::json!({"ui": {
            "sms_default_smsc": " +8613800210500 ", "sms_default_encoding": "ucs2", "sms_default_validity_period": 170
        }})).unwrap();
        let roundtrip: Settings =
            serde_json::from_value(serde_json::to_value(&next).unwrap()).unwrap();
        let json = serde_json::to_value(&roundtrip).unwrap();
        assert_eq!(json["ui"]["sms_default_smsc"], "+8613800210500");
        assert_eq!(json["ui"]["sms_default_encoding"], "ucs2");
        assert_eq!(json["ui"]["sms_default_validity_period"], 170);
        let cleared = roundtrip.apply_patch(&serde_json::json!({"ui": {"sms_default_smsc":"", "sms_default_validity_period":null}})).unwrap();
        let json = serde_json::to_value(cleared).unwrap();
        assert_eq!(json["ui"]["sms_default_smsc"], "");
        assert_eq!(json["ui"]["sms_default_encoding"], "ucs2");
        assert!(json["ui"]["sms_default_validity_period"].is_null());
    }

    #[test]
    fn test_codec_defaults_compatibility_and_patch() {
        let mut old = serde_json::to_value(Settings::default_settings()).unwrap();
        for key in ["codec_default_encoding", "hidden_codec_operations"] {
            old["ui"].as_object_mut().unwrap().remove(key);
        }
        let restored: Settings = serde_json::from_value(old).unwrap();
        let json = serde_json::to_value(&restored).unwrap();
        assert_eq!(json["ui"]["codec_default_encoding"], "utf8");
        assert_eq!(json["ui"]["hidden_codec_operations"], serde_json::json!([]));
        for encoding in ["utf8", "gbk", "utf16le", "utf16be"] {
            let next = restored
                .apply_patch(&serde_json::json!({"ui": {
                    "codec_default_encoding": encoding,
                    "hidden_codec_operations": ["base64_encode", "base64_decode"]
                }}))
                .unwrap();
            let roundtrip: Settings =
                serde_json::from_str(&serde_json::to_string(&next).unwrap()).unwrap();
            let json = serde_json::to_value(roundtrip).unwrap();
            assert_eq!(json["ui"]["codec_default_encoding"], encoding);
            assert_eq!(
                json["ui"]["hidden_codec_operations"],
                serde_json::json!(["base64_encode", "base64_decode"])
            );
        }
        assert!(restored
            .apply_patch(&serde_json::json!({"ui":{"codec_default_encoding":"unknown"}}))
            .is_err());
        assert!(restored
            .apply_patch(&serde_json::json!({"ui":{"codec_default_encoding":null}}))
            .is_err());
    }

    #[test]
    fn test_hex_compact_default_and_patch() {
        let mut old = serde_json::to_value(Settings::default_settings()).unwrap();
        old["ui"].as_object_mut().unwrap().remove("hex_compact");
        let restored: Settings = serde_json::from_value(old).unwrap();
        assert!(!restored.ui.hex_compact);
        let enabled = restored
            .apply_patch(&serde_json::json!({"ui": {"hex_compact": true}}))
            .unwrap();
        let reloaded: Settings =
            serde_json::from_str(&serde_json::to_string(&enabled).unwrap()).unwrap();
        assert!(reloaded.ui.hex_compact);
        let disabled = reloaded
            .apply_patch(&serde_json::json!({"ui": {"hex_compact": false}}))
            .unwrap();
        assert!(!disabled.ui.hex_compact);
    }

    #[test]
    fn test_sms_defaults_reject_invalid_values() {
        let base = Settings::default_settings();
        for patch in [
            serde_json::json!({"sms_default_smsc":"+"}),
            serde_json::json!({"sms_default_smsc":"abc"}),
            serde_json::json!({"sms_default_smsc":"123456789012345678901"}),
            serde_json::json!({"sms_default_encoding":"utf8"}),
            serde_json::json!({"sms_default_validity_period":256}),
            serde_json::json!({"sms_default_validity_period":-1}),
            serde_json::json!({"sms_default_validity_period":1.5}),
        ] {
            assert!(base.apply_patch(&serde_json::json!({"ui":patch})).is_err());
        }
    }

    #[test]
    fn test_apply_patch_updates_show_data_tab() {
        let base = Settings::default_settings();
        let next = base
            .apply_patch(&serde_json::json!({ "ui": { "show_data_tab": false } }))
            .unwrap();
        assert!(!next.ui.show_data_tab);
    }

    #[test]
    fn test_missing_hidden_data_processing_options_take_empty_default() {
        let mut v = serde_json::to_value(Settings::default_settings()).unwrap();
        let ui = v["ui"].as_object_mut().unwrap();
        ui.remove("hidden_data_fill_patterns");
        ui.remove("hidden_checksum_algorithms");
        let s: Settings = serde_json::from_value(v).unwrap();
        assert!(s.ui.hidden_data_fill_patterns.is_empty());
        assert!(s.ui.hidden_checksum_algorithms.is_empty());
    }

    #[test]
    fn test_apply_patch_updates_hidden_data_processing_options() {
        let base = Settings::default_settings();
        let next = base
            .apply_patch(&serde_json::json!({
                "ui": {
                    "hidden_data_fill_patterns": ["random_bytes"],
                    "hidden_checksum_algorithms": ["crc32"]
                }
            }))
            .unwrap();
        assert_eq!(next.ui.hidden_data_fill_patterns, vec!["random_bytes"]);
        assert_eq!(next.ui.hidden_checksum_algorithms, vec!["crc32"]);
    }

    /// 旧配置没有 qc 密度键 → 各取默认(13/28/4/default),不是 u32 默认的 0。
    #[test]
    fn test_missing_qc_density_takes_default() {
        let mut v = serde_json::to_value(Settings::default_settings()).unwrap();
        let ui = v["ui"].as_object_mut().unwrap();
        ui.remove("qc_font_size");
        ui.remove("qc_input_height");
        ui.remove("qc_row_gap");
        ui.remove("qc_font_family");
        let s: Settings = serde_json::from_value(v).unwrap();
        assert_eq!(s.ui.qc_font_size, 13);
        assert_eq!(s.ui.qc_input_height, 28);
        assert_eq!(s.ui.qc_row_gap, 4);
        assert_eq!(s.ui.qc_font_family, "default");
    }

    /// mark_tray_hint_shown:首次返回 true(该提示),之后一直 false,且标记落在字段上。
    #[test]
    fn test_mark_tray_hint_shown_only_first_time() {
        let mut s = Settings::default_settings();
        assert!(s.mark_tray_hint_shown(), "首次应提示");
        assert!(s.ui.tray_hint_shown);
        assert!(!s.mark_tray_hint_shown(), "第二次不再提示");
    }

    /// 前端/MCP 整份回写带的是旧快照(tray_hint_shown=false),不能把后端已置 true 的标记冲掉。
    #[test]
    fn test_merge_backend_owned_keeps_tray_hint_shown() {
        let mut current = Settings::default_settings();
        current.ui.tray_hint_shown = true;
        let mut incoming = Settings::default_settings();
        incoming.ui.tray_hint_shown = false;
        incoming.ui.background_mode = !default_background_mode();
        incoming.merge_backend_owned(&current);
        assert!(incoming.ui.tray_hint_shown, "后端持有字段以内存态为准");
        assert_ne!(
            incoming.ui.background_mode,
            default_background_mode(),
            "用户可改字段照回写值"
        );
    }

    /// apply_patch:只改补丁里给的键,嵌套对象递归合并,其余字段(含同一段里没提到的键)原样保留。
    #[test]
    fn test_apply_patch_merges_nested_and_keeps_rest() {
        let mut base = Settings::default_settings();
        base.ui.background_mode = true;
        base.ui.log_font_size = 16;
        base.presets.theme = "preset-3".into();
        base.command_index.base_url = "http://h:8200".into();
        let next = base
            .apply_patch(
                &serde_json::json!({ "ui": { "show_timestamp": false, "qc_font_size": 15 } }),
            )
            .unwrap();
        assert!(!next.ui.show_timestamp);
        assert_eq!(next.ui.qc_font_size, 15);
        assert!(next.ui.background_mode, "同段未提到的键不能被冲掉");
        assert_eq!(next.ui.log_font_size, 16);
        assert_eq!(next.presets.theme, "preset-3");
        assert_eq!(
            next.command_index.base_url, "http://h:8200",
            "skip_serializing_if 的字段也要能穿过补丁往返"
        );
    }

    /// 前端/agent 若还按老 schema 传 command_index.api_key:静默忽略(本结构没有 deny_unknown_fields),
    /// 既不报错也不落盘,同段其他键照常生效。key 只能走 secret::set_user_key。
    #[test]
    fn test_apply_patch_ignores_legacy_api_key() {
        let base = Settings::default_settings();
        let next = base
            .apply_patch(&serde_json::json!({
                "command_index": { "api_key": "kb_leak", "suggest_min_chars": 4 }
            }))
            .unwrap();
        assert_eq!(next.command_index.suggest_min_chars, 4);
        let text = serde_json::to_string(&next).unwrap();
        assert!(!text.contains("api_key"), "序列化产物里不该有 api_key 字段");
        assert!(!text.contains("kb_leak"), "补丁里的 key 不该被保留");
    }

    /// 存量配置里物化的内置地址在加载时归一化掉:effective 值不变,但不再落盘、不再显示。
    #[test]
    fn test_normalize_clears_base_url_equal_to_builtin() {
        let mut ci = CommandIndexSettings {
            base_url: "http://user:9000".into(),
            ..Default::default()
        };
        ci.normalize();
        assert_eq!(ci.base_url, "http://user:9000", "用户自己填的不动");
        assert_eq!(ci.effective_base_url(), "http://user:9000");

        let builtin = builtin_base_url();
        if builtin.is_empty() {
            // 没注入内置值时:空地址就是未配置
            let mut empty = CommandIndexSettings::default();
            empty.normalize();
            assert!(empty.effective_base_url().is_empty());
        } else {
            let mut same = CommandIndexSettings {
                base_url: builtin.clone(),
                ..Default::default()
            };
            same.normalize();
            assert!(same.base_url.is_empty(), "与内置值相同 → 清空");
            assert_eq!(same.effective_base_url(), builtin, "生效值仍是内置值");
        }
    }

    /// 数组整体替换(不做元素合并);非法值(端口越界、类型不对)整份拒绝,底稿不动。
    #[test]
    fn test_apply_patch_arrays_replace_and_invalid_rejected() {
        let base = Settings::default_settings();
        let next = base
            .apply_patch(&serde_json::json!({ "presets": { "baud_rates": [9600, 460800] } }))
            .unwrap();
        assert_eq!(next.presets.baud_rates, vec![9600, 460800]);

        assert!(base
            .apply_patch(&serde_json::json!({ "mcp": { "port": 70000 } }))
            .is_err());
        assert!(base
            .apply_patch(&serde_json::json!({ "mcp": { "port": null } }))
            .is_err());
        assert!(base
            .apply_patch(&serde_json::json!({ "ui": { "log_font_size": "14" } }))
            .is_err());
        assert!(
            base.apply_patch(&serde_json::json!([1, 2])).is_err(),
            "补丁须是对象"
        );
    }

    /// 后端持有字段(tray_hint_shown)与 version 不由补丁改。
    #[test]
    fn test_apply_patch_keeps_backend_owned_and_version() {
        let mut base = Settings::default_settings();
        base.ui.tray_hint_shown = true;
        let next = base
            .apply_patch(&serde_json::json!({ "version": 99, "ui": { "tray_hint_shown": false } }))
            .unwrap();
        assert!(next.ui.tray_hint_shown);
        assert_eq!(next.version, CONFIG_VERSION);
    }

    /// save_to 落盘后不留临时文件,且内容可读回。
    #[test]
    fn test_save_to_is_atomic_no_tmp_left() {
        let dir =
            std::env::temp_dir().join(format!("neoserial_test_{}_atomic", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        let mut s = Settings::default_settings();
        s.last_port = "COM9".into();
        s.save_to(&path).unwrap();
        // 再存一次覆盖已有文件(rename 需替换已存在的目标)
        s.last_port = "COM10".into();
        s.save_to(&path).unwrap();
        assert!(!path.with_extension("json.tmp").exists());
        assert_eq!(Settings::load_from(&path).last_port, "COM10");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 旧开发版写过 ui.minimize_to_tray / close_prompted / close_exits_app,
    /// 读到这些多余键应忽略而非解析失败。
    #[test]
    fn test_load_ignores_removed_tray_fields() {
        let mut v = serde_json::to_value(Settings::default_settings()).unwrap();
        let ui = v["ui"].as_object_mut().unwrap();
        ui.insert("minimize_to_tray".into(), serde_json::Value::Bool(false));
        ui.insert("close_prompted".into(), serde_json::Value::Bool(true));
        ui.insert("close_exits_app".into(), serde_json::Value::Bool(true));
        let s: Settings = serde_json::from_value(v).expect("多余的旧键应被忽略");
        assert_eq!(s.ui.background_mode, default_background_mode());
        assert!(!s.ui.tray_hint_shown);
    }

    #[test]
    fn test_default_has_command_groups() {
        let s = Settings::default_settings();
        assert_eq!(s.command_groups.len(), 1);
        assert_eq!(s.command_groups[0].name, "默认");
        assert!(!s.command_groups[0].items.is_empty());
    }

    #[test]
    fn test_migrate_legacy_quick_commands() {
        let dir =
            std::env::temp_dir().join(format!("neoserial_test_{}_legacy", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        // 旧格式：含 quick_commands，无 command_groups
        let legacy = r#"{
            "version": 1,
            "window": {"width": 1100, "height": 720, "x": 100, "y": 80},
            "serial_defaults": {"baud_rate": 115200, "data_bits": "Eight", "parity": "None", "stop_bits": "One", "flow_control": "None"},
            "last_port": "",
            "ui": {"display_mode": "Ascii", "line_ending": "Crlf", "auto_scroll": true, "ring_buffer_capacity": 5000},
            "quick_commands": [{"label": "AT", "content": "AT", "mode": "Ascii", "line_ending": "Crlf"}],
            "error_keywords": ["ERROR"]
        }"#;
        std::fs::write(&path, legacy).unwrap();

        let loaded = Settings::load_from(&path);
        // 旧 quick_commands 应迁移为 command_groups
        assert!(!loaded.ui.pause_follow_on_scroll);
        assert_eq!(loaded.command_groups.len(), 1);
        assert_eq!(loaded.command_groups[0].items.len(), 1);
        assert_eq!(loaded.command_groups[0].items[0].label, "AT");
        // 开关字段缺失应取默认
        assert!(loaded.ui.show_timestamp);
        assert!(loaded.ui.log_send);
        assert!(!loaded.ui.show_log_tools);
        assert!(loaded.ui.show_file_log_panel);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 注入值带引号(TOML 与 secret 输入框写法不同,容易一起粘进来)应被剥掉。
    #[test]
    fn test_clean_injected_strips_quotes_and_space() {
        assert_eq!(clean_injected(Some(" http://h:8200 ")), "http://h:8200");
        assert_eq!(clean_injected(Some("\"http://h:8200\"")), "http://h:8200");
        assert_eq!(clean_injected(Some("'kb_abc'")), "kb_abc");
        assert_eq!(clean_injected(None), "");
        assert_eq!(clean_injected(Some("  ")), "");
    }

    /// 旧配置没有 command_index 段 → 整段取默认(auto_refresh/suggest_enabled 为 true,不是 bool 默认的 false)。
    #[test]
    fn test_missing_command_index_takes_default() {
        let mut v = serde_json::to_value(Settings::default_settings()).unwrap();
        v.as_object_mut().unwrap().remove("command_index");
        let s: Settings = serde_json::from_value(v).unwrap();
        assert!(s.command_index.auto_refresh);
        assert!(s.command_index.suggest_enabled);
        // 地址默认为空(内置注入值只在 effective_base_url 里兜底,不物化进配置)
        assert!(s.command_index.base_url.is_empty());
        assert_eq!(s.command_index.effective_base_url(), builtin_base_url());
        assert!(s.command_index.disabled_doc_ids.is_empty());
    }

    /// 空地址不写进 JSON:settings.json 里干净,也不会把内网地址物化到用户文件里。
    #[test]
    fn test_empty_base_url_is_not_serialized() {
        let s = Settings::default_settings();
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.contains("base_url"), "地址为空时该键整个省掉");
        // 省掉的键反序列化回来仍是空,往返稳定
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert!(back.command_index.base_url.is_empty());
    }

    /// 段里只写了部分键 → 缺的键各取默认。
    #[test]
    fn test_command_index_partial_keys_take_default() {
        let mut v = serde_json::to_value(Settings::default_settings()).unwrap();
        v["command_index"] =
            serde_json::json!({ "base_url": "http://h:8200/", "disabled_doc_ids": [3] });
        let s: Settings = serde_json::from_value(v).unwrap();
        assert_eq!(s.command_index.base_url, "http://h:8200/");
        assert_eq!(s.command_index.disabled_doc_ids, vec![3]);
        assert!(s.command_index.auto_refresh, "缺 auto_refresh 键应为 true");
        assert!(s.command_index.suggest_enabled);
    }

    /// 旧配置没有联想行为四项 → 取默认(2 / 忽略 AT 前缀 / 20 / 10),不是数值默认的 0。
    #[test]
    fn test_missing_suggest_behavior_takes_default() {
        let mut v = serde_json::to_value(Settings::default_settings()).unwrap();
        let ci = v["command_index"].as_object_mut().unwrap();
        ci.remove("suggest_min_chars");
        ci.remove("suggest_ignore_at_prefix");
        ci.remove("suggest_max_manual");
        ci.remove("suggest_max_history");
        ci.remove("history_limit");
        let s: Settings = serde_json::from_value(v).unwrap();
        assert_eq!(s.command_index.suggest_min_chars, 2);
        assert!(s.command_index.suggest_ignore_at_prefix);
        assert_eq!(s.command_index.suggest_max_manual, 20);
        assert_eq!(s.command_index.suggest_max_history, 10);
        assert_eq!(s.command_index.history_limit, 200);
    }
}
