import { defaultScriptCommand, defaultScriptPage, presetScriptModules, type AutoConnectBinding, type LogLine, type PortEntry, type QuickCommandsModule, type ScriptPage, type Settings } from './types';
import { isQuickCommandsModule } from './dataProcessing';
import { computeCustomVars, defaultCustomTheme, isCustomDark, normalizeCustomTheme } from './customTheme';
import { LogRetentionBuffer, resolveLogLimits } from './logRetention';
export { DEFAULT_MAX_LOG_LINES, MIN_LOG_LINES, MAX_LOG_LINES_LIMIT,
  LOG_MIB, DEFAULT_MAX_LOG_BYTES, MIN_LOG_BYTES, MAX_LOG_BYTES_LIMIT } from './logRetention';

// ============ 连接状态 ============
export const connected = $state<{ value: boolean }>({ value: false });
export const currentPort = $state<{ value: string | null }>({ value: null });
export const currentConnId = $state<{ value: string | null }>({ value: null });
export const autoConnection = $state<{ binding: AutoConnectBinding | null; connecting: boolean; error: string }>({ binding: null, connecting: false, error: '' });
/** 当前串口下拉的选项(端口号 + 设备名)。设备名可空,前端 hover 提示。 */
export const availablePorts = $state<{ value: PortEntry[] }>({ value: [] });
/** agent 连了但还没 GUI 窗口接管的端口(window_label 仍是 mcp- 前缀)。
 *  供 main 窗口 + 号旁渲染快捷 chip:点击 = 开窗口并接管该连接。 */
export const mcpOnlyConnections = $state<{ value: { port: string; baud: number }[] }>({ value: [] });
/** 本窗口绑定的 port:副窗口(win-{port})从 label 反推得到;main 窗口为 null。
 *  所有 invoke 调用(send/disconnect/sequence 等)用它定位目标连接。 */
export const windowPort = $state<{ value: string | null }>({ value: null });

export const connectionParams = $state<{
  port: string;
  baudRate: number;
  dataBits: 'Five' | 'Six' | 'Seven' | 'Eight';
  parity: 'None' | 'Odd' | 'Even';
  stopBits: 1 | 2;
  flowControl: 'None' | 'Software' | 'Hardware';
}>({
  port: '',
  baudRate: 115200,
  dataBits: 'Eight',
  parity: 'None',
  stopBits: 1,
  flowControl: 'None',
});

// ============ 日志数据 ============
const retainedLogs = new LogRetentionBuffer(reactiveLogLine);

/** 行数/大小上限调小后立刻裁剪，不必等下一批数据到达。 */
export function trimLogLines() {
  const previousLength = logLines.length;
  if (retainedLogs.trim(resolveLogLimits(cachedSettings.value?.ui))) logVersion.value++;
  logActivity.evicted += previousLength - logLines.length;
}

/** 集合变动由 logVersion 一次通知，避免头部淘汰逐项触发深度响应式数组的更新。
 * 单条记录仍是响应式对象；所有集合写入统一经过下方的追加/插入/裁剪/清空函数。 */
export const logLines: LogLine[] = retainedLogs.lines;
export const paused = $state<{ value: boolean }>({ value: false });
export const displayMode = $state<{ value: 'ascii' | 'hex' }>({ value: 'ascii' });
/** 文本模式的编码方式：'ascii' | 'utf8' | 'gbk'，默认 ascii */
export const textEncoding = $state<{ value: 'ascii' | 'utf8' | 'gbk' }>({ value: 'ascii' });
export const showTimestamp = $state<{ value: boolean }>({ value: true });
/** 日志区最左侧行号(本次连接期间 index)开关 */
export const showLineIndex = $state<{ value: boolean }>({ value: false });
export const autoScroll = $state<{ value: boolean }>({ value: true });
export const logVersion = $state<{ value: number }>({ value: 0 });
export const logActivity = $state({ appended: 0, evicted: 0, cleared: 0 });
/** LogView 滚动容器的 DOM 引用，供 App.svelte 的回调函数使用 */
export const scrollContainerRef = $state<{ el: HTMLDivElement | null }>({ el: null });

function reactiveLogLine(line: LogLine): LogLine {
  const record = $state(line);
  return record;
}

export function appendLogLine(line: LogLine) {
  appendLogLines([line]);
}

/** 批量追加(后端 rx-lines 按批到达)。语义与逐行 appendLogLine 一致:
 * 暂停时丢弃、超过保留行数裁剪;logVersion 每批只 +1,
 * LogView 的 $derived/$effect 每批只重算一次(Svelte 响应式开销 ↓)。 */
export function appendLogLines(batch: LogLine[]) {
  if (paused.value || batch.length === 0) return;
  const previousLength = logLines.length;
  retainedLogs.append(batch, resolveLogLimits(cachedSettings.value?.ui));
  logActivity.appended += batch.length;
  logActivity.evicted += previousLength + batch.length - logLines.length;
  logVersion.value++;
}

/** 在指定位置插入一批历史行(挂上已有连接时回填,见 App.svelte backfillHistory)。
 *  不受 paused 影响——回填的是用户主动打开的连接的既有内容,不是新到的实时数据。 */
export function insertLogLines(at: number, batch: LogLine[]) {
  if (batch.length === 0) return;
  const previousLength = logLines.length;
  retainedLogs.insert(at, batch, resolveLogLimits(cachedSettings.value?.ui));
  logActivity.evicted += previousLength + batch.length - logLines.length;
  logVersion.value++;
}

export function clearLogLines() {
  if (logLines.length === 0) return;
  retainedLogs.clear();
  logActivity.cleared++;
  logVersion.value++;
}

// ============ 统计 ============
export const txBytes = $state<{ value: number }>({ value: 0 });
export const rxBytes = $state<{ value: number }>({ value: 0 });

// ============ 预设项（设置弹窗维护，持久化到 settings.json） ============
/** 预设波特率：连接栏下拉用，默认 9600/115200/921600，用户可在设置中增删 */
export const presetBaudRates = $state<{ value: number[] }>({ value: [9600, 115200, 921600] });

/** 主题预设：4 套完整色板 + 自定义，默认 preset-1（暖米白 + 青绿） */
export type ThemeKey = 'preset-1' | 'preset-2' | 'preset-3' | 'preset-4';
export const themeMeta: { key: ThemeKey; label: string; bg: string; accent: string }[] = [
  { key: 'preset-1', label: '暖白青', bg: '#F4F1E9', accent: '#0F6E56' },
  { key: 'preset-2', label: '雾灰松', bg: '#EFEFEC', accent: '#3A5A50' },
  { key: 'preset-3', label: '深海夜航', bg: '#1B2430', accent: '#1D9E75' },
  { key: 'preset-4', label: '暖砂陶', bg: '#F2E9DD', accent: '#B4653F' },
];
/** 当前主题 key：preset-1..preset-4 或 'custom' */
export const theme = $state<{ value: string }>({ value: 'preset-1' });

/** 自定义主题色板（14 个基础色 + 圆角），持久化到 settings.presets.custom_theme */
export const customTheme = $state<{ value: Record<string, string> }>({ value: defaultCustomTheme() });

// applyTheme 上次写入 <html> 的内联变量名。内联优先级高于样式表，
// 切回预设主题时必须清干净，否则残留的自定义色会覆盖预设色板。
let appliedCustomVars: string[] = [];

/** 应用主题到 <html>：设置 data-theme 属性切换预设色板；
 *  'custom' 时额外把推导出的完整变量表写为内联样式（覆盖 :root 默认值）。 */
export function applyTheme(value: string, custom?: Record<string, string>) {
  if (typeof document === 'undefined') return;
  const el = document.documentElement;
  el.setAttribute('data-theme', value);
  for (const name of appliedCustomVars) el.style.removeProperty(name);
  appliedCustomVars = [];
  el.classList.remove('custom-dark');
  if (value === 'custom') {
    const c = custom ?? customTheme.value;
    const vars = computeCustomVars(c);
    for (const [k, v] of Object.entries(vars)) el.style.setProperty(k, v);
    appliedCustomVars = Object.keys(vars);
    // 深色自定义主题：与 preset-3 一致，由 CSS 规则禁用纸张噪点纹理
    if (isCustomDark(c)) el.classList.add('custom-dark');
  }
}

// ============ 文件日志 ============
export const loggingPath = $state<{ value: string | null }>({ value: null });
/** 是否正在记录中（与 loggingPath 解耦：停止后路径保留，此值为 false） */
export const loggingActive = $state<{ value: boolean }>({ value: false });

// ============ 日志区字体（设置中调节，持久化） ============
export const logFontSize = $state<{ value: number }>({ value: 14 });
export const logLineHeight = $state<{ value: number }>({ value: 1.6 });
/** 方向标签样式：'short'=Tx/Rx，'full'=发送/接收 */
export const logDirLabelStyle = $state<{ value: 'short' | 'full' }>({ value: 'short' });
/** 日志区英文字体族。'default' = 用默认 monospace 栈 */
export const logFontLatin = $state<{ value: string }>({ value: 'default' });
/** 日志区中文字体族。'default' = 不单独指定，沿用英文字体栈回退 */
export const logFontCJK = $state<{ value: string }>({ value: 'default' });

/** 英文字体预设：等宽字体，用于 ASCII/HEX 字节对齐 */
export const logFontLatinPresets: { key: string; label: string; value: string }[] = [
  { key: 'default', label: '默认', value: 'default' },
  { key: 'consolas', label: 'Consolas', value: 'Consolas' },
  { key: 'cascadia', label: 'Cascadia Code', value: '"Cascadia Code"' },
  { key: 'jetbrains', label: 'JetBrains Mono', value: '"JetBrains Mono"' },
  { key: 'courier', label: 'Courier New', value: '"Courier New"' },
];
/** 中文字体预设：渲染中文内容，不影响英文/HEX 对齐 */
export const logFontCJKPresets: { key: string; label: string; value: string }[] = [
  { key: 'default', label: '跟随英文', value: 'default' },
  { key: 'yahei', label: '微软雅黑', value: '"Microsoft YaHei", "微软雅黑"' },
  { key: 'dengxian', label: '等线', value: '"DengXian", "等线"' },
  { key: 'simsun', label: '宋体', value: 'SimSun, "宋体"' },
  { key: 'kaiti', label: '楷体', value: 'KaiTi, "楷体"' },
  { key: 'sarasa', label: '更纱黑体', value: '"Sarasa Mono SC", "Sarasa Gothic SC"' },
];

/** 把英文/中文字体值拼成 CSS font-family 回退栈。
 *  - latin='default' 时用内置等宽字体列表
 *  - cjk='default' 时不追加中文回退（沿用 latin 栈的中文能力）
 *  - monospace 始终作为最终兜底放最末尾：通用关键字会"吃掉"任何字符，
 *    若放在 cjk 前面会导致中文字体回退被截断（英文选默认时中文改了不生效） */
function buildFontStack(latin: string, cjk: string): string {
  const parts: string[] = [];
  if (latin && latin !== 'default') {
    parts.push(latin);
  } else {
    parts.push('"SF Mono"', '"JetBrains Mono"', '"Cascadia Code"', 'Consolas', '"Courier New"');
  }
  if (cjk && cjk !== 'default') {
    parts.push(cjk);
  }
  parts.push('monospace');
  return parts.join(', ');
}

/** 应用日志区字体到 <html>：字号/行高/字体族，CSS 变量覆盖即生效。
 *  latin/cjk 为 'default' 或缺省时取默认值，中文不单独指定则跟随英文栈。 */
export function applyLogFont(size: number, lineH: number, latin?: string, cjk?: string) {
  if (typeof document === 'undefined') return;
  const el = document.documentElement;
  el.style.setProperty('--log-font-size', `${size}px`);
  el.style.setProperty('--log-line-height', String(lineH));
  // 始终写入完整栈：default 时也用默认栈覆盖，保证取消/切换时回到干净状态
  const stack = buildFontStack(latin ?? 'default', cjk ?? 'default');
  el.style.setProperty('--log-font-family', stack);
}
export const logSendContent = $state<{ value: boolean }>({ value: true });

// ============ 手动发送 ============
export const sendText = $state<{ value: string }>({ value: '' });
export const lineEnding = $state<{ value: 'None' | 'Cr' | 'Lf' | 'Crlf' }>({ value: 'Crlf' });
export const hexSend = $state<{ value: boolean }>({ value: false });

// ============ 文件发送 ============
export const fileSendPath = $state<{ value: string | null }>({ value: null });
export const fileSendProgress = $state<{ value: number }>({ value: 0 });

// ============ 工具栏 ============

/** 跨组件打开设置页的触发器：写入 section 名称(如 'general')，
 *  TitleBar 的 $effect 监听到后调 settingsDialog.show(section, extModule) 并清空。
 *  extModule 可选:打开扩展页时直接进对应子页(侧栏面板右上角齿轮用,跟着当前 tab 走)。
 *  anchor 可选:页内要展开哪一节(设置页的节默认收起,跳过来若不展开就等于什么也没发生)。
 *  供 ConnectionBar 波特率下拉的"添加…"等场景使用。 */
export const settingsRequest = $state<{
  section: string | null;
  extModule: 'suggest' | 'mcp' | 'quick' | 'data' | null;
  anchor: 'baud' | null;
}>({ section: null, extModule: null, anchor: null });

// ============ 脚本序列面板 ============
export const scriptPanelOpen = $state<{ value: boolean }>({ value: true });
export const mcpLogRequest = $state({ pending: false });
export const scriptPanelWidth = $state<{ value: number }>({ value: 500 });

/** 右栏模块列表（Page 之上的分组层）。预置功能，代码写死，用户不可增删。 */
export const scriptModules = $state(presetScriptModules());
export const activeScriptModule = $state<{ value: number }>({ value: 0 });
export const activeScriptPage = $state<{ value: number }>({ value: 0 });
/** 当前窗口的数据处理子页签；切换顶层页面、卸载面板后仍保留，不随序列配置同步到其他窗口。 */
export const activeDataTool = $state<{ value: string }>({ value: 'frame_builder' });
export const scriptRunning = $state<{ value: boolean }>({ value: false });
export const scriptRunCount = $state<{ value: number }>({ value: 1 });
export const scriptLoopInterval = $state<{ value: number }>({ value: 500 });
export const scriptCurrentRow = $state<{ value: number }>({ value: -1 });

/** 序列运行实时状态：由后端 sequence-progress / sequence-done 事件驱动，
 *  供底部"执行状态区 + 进度条"展示。所有字段在一次运行生命周期内有效。 */
export const scriptRunState = $state<{
  /** 当前轮次，从 1 开始 */
  round: number;
  /** 本次运行累计已发送条数（每发一条 +1） */
  sent: number;
  /** 本次运行总发送条数 = 勾选行数 × 轮数，运行开始时算定 */
  total: number;
  /** 运行起始时间戳(ms)，用于显示用时；非运行中为 0 */
  startedAt: number;
  /** 结束态文案展示用：'done' | 'aborted' | ''（空闲） */
  finished: '' | 'done' | 'aborted';
}>({ round: 1, sent: 0, total: 0, startedAt: 0, finished: '' });

/** 当前激活模块的 pages（便捷访问，源数据在 scriptModules[activeScriptModule].pages）。
 *  守卫是 boolean 而非类型谓词(它是结构判断,拿不到联合类型),所以这里显式断言;
 *  每个元素本身就是 QuickCommandsModule,断言安全。data_processing 没有 pages,返回 []。 */
export function currentModulePages(): ScriptPage[] {
  const m = scriptModules[activeScriptModule.value];
  return m && isQuickCommandsModule(m) ? (m as QuickCommandsModule).pages : [];
}

export function toggleScriptPanel() {
  scriptPanelOpen.value = !scriptPanelOpen.value;
}

// ============ 指令查询(Script 面板顶部 tab 之一,独立模糊搜索浏览,不跟随输入框) ============
/** "点示例行填入输入框"的跨组件触发:CommandDetail 调 requestSuggestFill(text),
 *  SendSuggest 监听 nonce 变化走自己的 accept(填输入框 + 设 dismissedFor 防弹层重开 + 焦点回输入框)。
 *  用 nonce 而非 text:连点同一示例也要触发;且 effect 读 nonce 不读 text,避免回写造成的环。 */
export const suggestFillRequest = $state<{ nonce: number; text: string }>({ nonce: 0, text: '' });
export function requestSuggestFill(text: string) {
  suggestFillRequest.nonce++;
  suggestFillRequest.text = text;
}

// ============ 设置缓存（用于断开时回写） ============
export const cachedSettings = $state<{ value: Settings | null }>({ value: null });

/** 把加载到的 Settings 回填到各响应式 store,并把主题/日志字体套到 <html>。
 *  启动预取(startup.ts)在挂载前调,首帧就按用户配置画。
 *  主题编辑器窗口不走这里:它自己加载设置并强制切到 custom 主题。 */
export function applySettings(s: Settings) {
  applySharedSettings(s);
  // 三个影响后端全局行为的开关(文件日志格式是全局的):启动时直接回填;之后别的窗口改了
  // 由 App.svelte 按"是否与本窗口上次回写的值不同"决定要不要跟(见 syncGlobalToggles)。
  showTimestamp.value = s.ui.show_timestamp;
  showLineIndex.value = s.ui.show_line_index ?? false;
  logSendContent.value = s.ui.log_send;
  // 以下是"本窗口自己的"项:端口/波特率下拉、HEX 显示、回车换行。只在启动时回填一次,
  // 之后各窗口各自维护、各自回写为下次启动的默认值——别的窗口改了不同步过来
  // (A 窗口切到 HEX 显示,B 窗口看的是另一个模组,不该跟着变)。
  connectionParams.port = s.last_port || connectionParams.port;
  connectionParams.baudRate = s.serial_defaults.baud_rate;
  connectionParams.dataBits = s.serial_defaults.data_bits;
  connectionParams.parity = s.serial_defaults.parity;
  // settings 里是后端枚举的 PascalCase 字串("One"/"Two"),connect 命令要数字(1/2)
  connectionParams.stopBits = s.serial_defaults.stop_bits === 'Two' ? 2 : 1;
  connectionParams.flowControl = s.serial_defaults.flow_control;
  lineEnding.value = s.ui.line_ending;
  autoScroll.value = s.ui.auto_scroll;
  displayMode.value = s.ui.display_mode === 'Hex' ? 'hex' : 'ascii';
}

/** 回填所有窗口共享的设置项:主题、日志字体、编码、方向标签、预设波特率(都是设置页/主题
 *  编辑器改的,哪个窗口改都该一起变)。启动时经 applySettings 调;别的窗口/主题编辑器/agent
 *  保存后(settings-changed)也调它,让本窗口跟上——原先只刷 cachedSettings 不刷 store,
 *  A 改了主题 B 不变,B 再一保存就把 A 的改动冲回去。 */
export function applySharedSettings(s: Settings) {
  cachedSettings.value = s;
  textEncoding.value = (s.ui?.text_encoding || 'Ascii') === 'Utf8' ? 'utf8' : (s.ui?.text_encoding || 'Ascii') === 'Gbk' ? 'gbk' : 'ascii';
  // 日志区字体：兜底默认 14px / 1.6
  const fs = s.ui?.log_font_size ?? 14;
  const lh = s.ui?.log_line_height ?? 1.6;
  const fLatin = s.ui?.log_font_latin ?? 'default';
  const fCjk = s.ui?.log_font_cjk ?? 'default';
  logFontSize.value = fs;
  logLineHeight.value = lh;
  logFontLatin.value = fLatin;
  logFontCJK.value = fCjk;
  applyLogFont(fs, lh, fLatin, fCjk);
  logDirLabelStyle.value = (s.ui?.log_dir_label === 'full') ? 'full' : 'short';
  // 预设波特率：兜底为默认三项
  presetBaudRates.value =
    s.presets?.baud_rates?.length ? s.presets.baud_rates : [9600, 115200, 921600];
  // 自定义主题色板：缺失/非法字段回退默认底稿（旧配置无此字段也安全）
  customTheme.value = normalizeCustomTheme(s.presets?.custom_theme);
  // 主题：兜底为 preset-1，并应用到 <html>
  const tk = s.presets?.theme || 'preset-1';
  theme.value = tk;
  applyTheme(tk, customTheme.value);
  // 缓存上限调小就立刻裁到位，别的窗口/agent 改的也一样。
  trimLogLines();
  hexCompact.value = Boolean(s.ui?.hex_compact);
}

// ===== 模块级操作（仅切换；模块为预置功能，用户不可增删） =====
export function switchScriptModule(index: number) {
  if (index < 0 || index >= scriptModules.length) return;
  activeScriptModule.value = index;
  activeScriptPage.value = 0;
}

// ===== 页签级操作（作用于当前模块） =====
export function addScriptPage() {
  const pages = currentModulePages();
  pages.push(defaultScriptPage(`Page${pages.length}`));
}

export function removeScriptPage(index: number) {
  const pages = currentModulePages();
  if (pages.length <= 1) return;
  pages.splice(index, 1);
  if (activeScriptPage.value >= pages.length) {
    activeScriptPage.value = pages.length - 1;
  }
}

// ===== 命令行级操作（作用于当前模块的当前页） =====
/** 新增空命令行，指定参照行时插到其下方，默认追加到当前页末尾。 */
export function addScriptRow(afterIndex?: number) {
  const page = currentModulePages()[activeScriptPage.value];
  if (!page || (afterIndex !== undefined && !page.commands[afterIndex])) return;
  const index = afterIndex === undefined ? page.commands.length : afterIndex + 1;
  page.commands.splice(index, 0, defaultScriptCommand(index + 1));
}

/** 删除指定行（至少保留 1 行） */
export function removeScriptRow(rowIndex: number) {
  const page = currentModulePages()[activeScriptPage.value];
  if (!page || page.commands.length <= 1) return;
  page.commands.splice(rowIndex, 1);
}

/** 交换两行顺序（越界自动忽略） */
export function moveScriptRow(from: number, to: number) {
  const page = currentModulePages()[activeScriptPage.value];
  if (!page) return;
  if (to < 0 || to >= page.commands.length || from === to) return;
  const tmp = page.commands[from];
  page.commands[from] = page.commands[to];
  page.commands[to] = tmp;
}

/** 拖拽排序：把 from 行移到 to 位置（插入式，先删后插） */
export function reorderScriptRow(from: number, to: number) {
  const page = currentModulePages()[activeScriptPage.value];
  if (!page) return;
  if (from < 0 || from >= page.commands.length) return;
  if (to < 0 || to >= page.commands.length || from === to) return;
  const [item] = page.commands.splice(from, 1);
  page.commands.splice(to, 0, item);
}

// 本次运行的 MCP 状态与下次启动偏好分开记录。
export const mcpLive = $state({ running: false });
/** 帧构造器与编解码 Hex 输出格式：false = AA 55（带空格），true = AA55（连续无空格）；持久化到 ui.hex_compact。 */
export const hexCompact = $state<{ value: boolean }>({ value: false });
