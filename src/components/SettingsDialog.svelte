<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { emit } from '@tauri-apps/api/event';
  import { getVersion } from '@tauri-apps/api/app';
  import { X } from 'lucide-svelte';
  import { presetBaudRates, cachedSettings, theme, themeMeta, customTheme, applyTheme, applySharedSettings, logFontSize, logLineHeight, applyLogFont, logDirLabelStyle, textEncoding, logFontLatin, logFontLatinPresets, logFontCJK, logFontCJKPresets, DEFAULT_MAX_LOG_LINES, MIN_LOG_LINES, MAX_LOG_LINES_LIMIT } from '$lib/stores';
  import { defaultCustomTheme } from '$lib/customTheme';
  import { LOG_MIB, DEFAULT_MAX_LOG_BYTES, MIN_LOG_BYTES, MAX_LOG_BYTES_LIMIT, resolveLogLimits } from '$lib/logRetention';
  import InterfaceSwitch from './InterfaceSwitch.svelte';
  import { getSettings, showSettingsWindow, onSettingsChanged, patchSettings, openUrl, openThemeEditor, exitApp, commandIndexRefresh, commandIndexRefreshDoc, commandIndexTestConnection, sendHistoryClear, kbCredentialStatus, kbSetApiKey, dataDirs, openDataDir, takePendingSettings, onSettingsOpenRequest, type SettingsOpenRequest, type KbCredentialStatus, type DataDirs } from '$lib/tauri';
  import { commandIndex, ensureCommandIndexLoaded, initCommandIndex } from '$lib/commandIndex';
  import { defaultSuggestLimits } from '$lib/suggest';
  import { DATA_SOURCE_OPTIONS, CHECKSUM_OPTIONS, DATA_TOOL_OPTIONS } from '$lib/dataProcessing';
  import { CODEC_ENCODINGS, CODEC_OPERATIONS, codecDefaultEncoding, codecEncodingLabel, isFixedCodecOperation, type CodecEncoding } from '$lib/codec';
  import { SMS_ENCODING_OPTIONS, SMS_VALIDITY_OPTIONS, smsDefaultsFromSettings, type SmsDefaults } from '$lib/sms';
  import { Github, Eye, EyeOff, Plug, Loader2, RefreshCw, ChevronDown, ChevronRight } from 'lucide-svelte';
  import UpdaterCard from '$components/UpdaterCard.svelte';
  import FrontendDiagnostics from '$components/FrontendDiagnostics.svelte';
  import McpSetup from '$components/McpSetup.svelte';
  import Collapsible from '$components/ui/Collapsible.svelte';
  import SettingsGroup from '$components/ui/SettingsGroup.svelte';
  import SettingsHelp from '$components/ui/SettingsHelp.svelte';
  import type { ManualDocument, Settings, SettingsPatch } from '$lib/types';
  import { completeSettingsOpen } from '$lib/tauri';
  import { withSettingsTimeout } from '$lib/settingsTimeout';
  import { recordFrontend } from '$lib/frontendDiagnostics';
  import { afterDiagnosticLayout, diagnosticDomSnapshot } from '$lib/frontendDomDiagnostics';
  // 应用图标：从 src/assets 引入，Vite 自动处理打包（src-tauri/icons 在 watch ignored 中，无法直接 import）
  import appIcon from '$assets/icon.png';

  let { standalone = false }: { standalone?: boolean } = $props();
  let open = $state(false);
  const appWindow = getCurrentWindow();
  let mounted = false;
  let requestEpoch = 0;
  let hidingTask: Promise<void> | null = null;
  let openingTask: Promise<void> = Promise.resolve();
  let openingError = $state('');
  let loading = $state(false);
  let retryPendingRequest = false;
  let lastRequest: SettingsOpenRequest = { section: 'about', ext_module: null, anchor: null };
  let diagnosticRoot = $state<HTMLDivElement>();
  function traceSettings(stage: string, request = lastRequest, extra: Record<string, unknown> = {}) {
    recordFrontend('settings.frontend', {
      stage, request_id: request.request_id ?? null, section: request.section,
      epoch: requestEpoch, mounted, open, loading, ...extra,
    }, 'info', true);
  }
  function probeSettings(request: SettingsOpenRequest, epoch: number) {
    afterDiagnosticLayout((via, elapsed_ms) => traceSettings('dom_probe', request, {
      via, elapsed_ms, superseded: epoch !== requestEpoch, visibility: document.visibilityState,
      focused: document.hasFocus(), root: diagnosticDomSnapshot(diagnosticRoot),
    }));
  }

  function emitPreview() {
    if (!standalone) return;
    emit('settings-preview', {
      theme: editTheme,
      custom: { ...editCustom },
      log_font_size: editFontSize,
      log_line_height: editLineHeight,
      log_font_latin: editFontLatin,
      log_font_cjk: editFontCJK,
      log_dir_label: editDirLabel,
      text_encoding: editTextEncoding,
    });
  }

  async function closeWindow() {
    if (!standalone) {
      open = false;
      return;
    }
    if (hidingTask) return hidingTask;
    const closingRequest = lastRequest;
    traceSettings('hide_started', closingRequest);
    requestEpoch++;
    loading = false;
    hidingTask = (async () => {
      await withSettingsTimeout(appWindow.hide(), '隐藏设置窗口', 2000);
      traceSettings('native_hide_returned', closingRequest);
      open = false;
      openingError = '';
      editKbApiKey = '';
      editKbBaseUrl = '';
      showApiKey = false;
      if (exitArmTimer) { clearTimeout(exitArmTimer); exitArmTimer = null; }
    })().catch((error) => {
      traceSettings('hide_failed', closingRequest, { error });
      console.error('隐藏设置窗口失败:', error);
      if (open) saveError = `关闭设置窗口失败:${error}`;
      else openingError = `关闭设置窗口失败:${error}`;
    }).finally(() => { hidingTask = null; });
    return hidingTask;
  }

  // 左侧导航：当前激活的设置项
  type Section = 'about' | 'general' | 'logs' | 'appearance' | 'extensions';
  let activeSection = $state<Section>('about');
  const sections: { key: Section; label: string }[] = [
    { key: 'about', label: '关于' },
    { key: 'general', label: '通用' },
    { key: 'logs', label: '日志' },
    { key: 'appearance', label: '外观' },
    { key: 'extensions', label: '扩展' },
  ];
  // 应用版本号（打开关于页时懒加载）
  let version = $state<{ value: string }>({ value: '' });
  let editUpdateSourceUrl = $state('');

  // 主题编辑副本（打开时从 store 拷贝，取消不应用；选中即时预览）
  let editTheme = $state<string>('preset-1');
  // 自定义主题色板编辑副本（14 色 + 圆角），改动即时预览，保存才落 store
  let editCustom = $state<Record<string, string>>(defaultCustomTheme());
  // 日志字体编辑副本
  let editFontSize = $state(14);
  let editLineHeight = $state(1.6);
  let editDirLabel = $state<'short' | 'full'>('short');
  // 字体族编辑副本：'default' 或 CSS font-family 值（英文/中文分别设置）
  let editFontLatin = $state<string>('default');
  let editFontCJK = $state<string>('default');
  // 文本模式编码编辑副本（ASCII/UTF-8/GBK）
  let editTextEncoding = $state<'ascii' | 'utf8' | 'gbk'>('ascii');
  // 发送前把中文标点转半角(?/,/: 等)。后端做转换,前端只管这个开关
  let editSendHalfwidthPunct = $state(true);
  // 打开前的原值（取消时恢复，因部分预览直接改了 store）
  let origDirLabel: 'short' | 'full' = 'short';
  let origTextEncoding: 'ascii' | 'utf8' | 'gbk' = 'ascii';
  let origFontLatin: string = 'default';
  let origFontCJK: string = 'default';

  // 内置默认波特率：不可删除，只能在此基础上增删用户自定义项
  const DEFAULT_BAUD_RATES = [9600, 115200, 921600];
  const isDefault = (n: number) => DEFAULT_BAUD_RATES.includes(n);

  // 预设波特率编辑副本（打开时从 store 拷贝，取消不污染 store）
  let editBaudRates = $state<number[]>([]);
  let newBaud = $state('');
  /** 波特率输入框:从连接栏"添加…"跳进来时展开该节并聚焦到这里。
   *  用 $state 声明:bind:this 会写它,普通 let 会被 svelte-check 报 non_reactive_update */
  let baudInputEl = $state<HTMLInputElement | undefined>(undefined);
  // 错误关键词编辑副本(Rx 行含任一关键词即标红,大小写无关)。以前只能手改 settings.json
  let editErrorKeywords = $state<string[]>([]);
  let newKeyword = $state('');
  // 日志区保留行数(ui.ring_buffer_capacity)。这个键以前没有消费方,现在接上了
  let editRingBuffer = $state(DEFAULT_MAX_LOG_LINES);
  let editLogBufferBytes = $state(DEFAULT_MAX_LOG_BYTES);
  let editPauseFollowOnScroll = $state(false);
  // "退出 NeoSerial" 的二次确认:这一下会断开所有连接并停 MCP,不该一击即中
  let exitArmed = $state(false);
  let exitArmTimer: ReturnType<typeof setTimeout> | null = null;
  // MCP 自动启动编辑副本（从 cachedSettings 拷贝；改后重启生效）
  let editMcpAutoStart = $state(true);
  // MCP 首选端口编辑副本（默认 34594；改后需更新客户端连接地址）
  let editMcpPort = $state(34594);
  // "后台运行"编辑副本（从 cachedSettings 拷贝;兜底值与后端 default_background_mode 一致=关）
  let editBackgroundMode = $state(false);
  let editShowLogTools = $state(false);
  let editShowFileLogPanel = $state(true);
  // 各模块的侧栏 tab 显隐(每模块独立设置项)。默认开(保现状)
  let editShowSuggestTab = $state(true);
  let editShowMcpTab = $state(true);
  let editShowDataTab = $state(true);
  let editHiddenDataTools = $state<string[]>([]);
  let editCodecDefaultEncoding = $state<CodecEncoding>('utf8');
  let editHiddenCodecOperations = $state<string[]>([]);
  let editSmsDefaultSmsc = $state('');
  let editSmsDefaultEncoding = $state<SmsDefaults['encoding']>('auto');
  let editSmsDefaultValidity = $state('none');
  let editHiddenDataFillPatterns = $state<string[]>([]);
  let editHiddenChecksumAlgorithms = $state<string[]>([]);
  // 快捷指令编辑区密度编辑副本(字号 + 输入框高度 + 行间距 + 字体族)
  let editQcFontSize = $state(13);
  let editQcInputHeight = $state(28);
  let editQcRowGap = $state(4);
  let editQcFontFamily = $state<string>('default');
  // 扩展页子导航:null=模块列表,其余值进入对应模块设置子页
  let extModule = $state<'suggest' | 'mcp' | 'quick' | 'data' | null>(null);
  // 指令联想子页要列手册、报条数,而联想关着的窗口启动时没载索引——进这一页时现载
  $effect(() => {
    if (!open || extModule !== 'suggest') return;
    const cleanup = standalone ? initCommandIndex() : undefined;
    ensureCommandIndexLoaded(standalone);
    let active = true;
    kbCredentialStatus().then((value) => { if (active) kbCred = value; }).catch(() => {});
    return () => { active = false; cleanup?.(); };
  });

  $effect(() => {
    if (!open || activeSection !== 'general' || !openDirs) return;
    let active = true;
    dataDirs().then((value) => { if (active) dirs = value; }).catch(() => {});
    return () => { active = false; };
  });
  // 指令联想编辑副本(从 cachedSettings.command_index 拷贝;保存后立即生效,不需重启)
  let editSuggestEnabled = $state(true);
  let editKbBaseUrl = $state('');
  let editKbApiKey = $state('');
  let editKbAutoRefresh = $state(true);
  let editDisabledDocIds = $state<number[]>([]);
  // 联想行为:弹出门槛(是否忽略 AT 前缀 + 最少字符数)与两类候选各自的上限
  let editSuggestMinChars = $state(defaultSuggestLimits.minChars);
  let editSuggestIgnoreAtPrefix = $state(defaultSuggestLimits.ignoreAtPrefix);
  let editSuggestMaxManual = $state(defaultSuggestLimits.maxManual);
  let editSuggestMaxHistory = $state(defaultSuggestLimits.maxHistory);
  // 发送历史留存条数上限(与 suggest 的"联想里显示几条"不同,这个管总共留几条)。
  // 兜底值与后端 send_history::SEND_HISTORY_DEFAULT_MAX 一致
  const DEFAULT_HISTORY_LIMIT = 200;
  let editHistoryLimit = $state(DEFAULT_HISTORY_LIMIT);
  let showApiKey = $state(false);
  let indexRefreshing = $state(false);
  // 正在单本刷新的手册 id(null=没有)。后端 REFRESHING 只允许一个写入者,所以一次只转一行
  let indexRefreshingDocId = $state<number | null>(null);
  // 连通性测试中(地址行按钮);与刷新独立,测试结果也写进 indexRefreshMsg 复用状态行展示
  let indexTesting = $state(false);
  /** 每本手册在本地缓存里实际有多少条指令。手册列表报的 cmd_count 是服务器侧的数,
   *  单本刷新之后会出现"服务器说 13 条、本地一条没缓存"的行,显示本地数才看得出该刷哪本。
   *  documents 可能几十本、commands 上千条,算一次 Map 而不是每行 filter 一遍。 */
  const cachedCmdCounts = $derived.by(() => {
    const m = new Map<number, number>();
    for (const c of commandIndex.commands) m.set(c.document_id, (m.get(c.document_id) ?? 0) + 1);
    return m;
  });
  // 刷新结果:ok 全部成功 / warn 部分手册失败沿用旧缓存 / error 整体失败
  let indexRefreshMsg = $state<{ kind: 'ok' | 'warn' | 'error'; text: string } | null>(null);
  let historyCleared = $state(false);
  // 知识库凭据状态(只有布尔与枚举,拿不到 Key 本身)与数据目录:开窗时拉一次
  let kbCred = $state<KbCredentialStatus>({ builtin_base_url: false, builtin_api_key: false, user_key: 'unset' });
  let dirs = $state<DataDirs | null>(null);
  let keyCleared = $state(false);
  // 已存在 settings.json 里的地址。设置页不显示它,只用来判断"配没配"与要不要给清除按钮
  const storedBase = $derived((cachedSettings.value?.command_index?.base_url ?? '').trim());
  // 这次编辑之后地址会变成什么:填了就是填的,没填则沿用已存的(空输入框 = 不改)
  const editedBase = $derived(editKbBaseUrl.trim() || storedBase);
  // "有生效的地址/Key":这次编辑后有值、或已存过凭据、或二进制里有内置值。
  // 内置值不显示也不下发,所以能不能刷新只能靠后端给的这几个布尔判断。
  const hasBase = $derived(editedBase.length > 0 || kbCred.builtin_base_url);
  const hasKey = $derived(
    editKbApiKey.trim().length > 0 || kbCred.user_key === 'set' || kbCred.builtin_api_key,
  );
  const canRefreshIndex = $derived(hasBase && hasKey && !indexRefreshing);
  // 编辑副本的结构化快照:脏检测(与上次加载/应用时的快照比)和构建补丁(只提交变了的字段)共用。
  // 只比编辑副本本身,不依赖 cachedSettings 的字段完整性(避免后端版本差异导致 JSON 永远不等、应用按钮常亮)。
  type EditValues = {
    updateSourceUrl: string;
    fontSize: number; lineHeight: number; dirLabel: 'short' | 'full'; fontLatin: string; fontCJK: string;
    textEncoding: 'ascii' | 'utf8' | 'gbk';
    sendHalfwidthPunct: boolean;
    pauseFollowOnScroll: boolean;
    backgroundMode: boolean; showSuggestTab: boolean; showMcpTab: boolean; showDataTab: boolean;
    showLogTools: boolean; showFileLogPanel: boolean;
    hiddenDataTools: string[]; hiddenDataFillPatterns: string[]; hiddenChecksumAlgorithms: string[];
    codecDefaultEncoding: CodecEncoding; hiddenCodecOperations: string[];
    smsDefaultSmsc: string; smsDefaultEncoding: SmsDefaults['encoding']; smsDefaultValidityPeriod: number | null;
    qcFontSize: number; qcInputHeight: number; qcRowGap: number; qcFontFamily: string;
    baudRates: number[]; errorKeywords: string[]; ringBuffer: number; logBufferBytes: number; theme: string; custom: Record<string, string>;
    mcpAutoStart: boolean; mcpPort: number;
    kbBaseUrl: string; disabledDocIds: number[]; kbAutoRefresh: boolean; suggestEnabled: boolean;
    suggestMinChars: number; suggestIgnoreAtPrefix: boolean; suggestMaxManual: number; suggestMaxHistory: number;
    historyLimit: number;
  };
  function currentEdits(): EditValues {
    // 波特率:内置默认 3 项保留 + 用户自定义(去重、排序)
    const userAdded = editBaudRates.filter((b) => !isDefault(b));
    const baudRates = [...new Set([...DEFAULT_BAUD_RATES, ...userAdded])].sort((a, b) => a - b);
    return {
      updateSourceUrl: editUpdateSourceUrl.trim(),
      fontSize: editFontSize, lineHeight: editLineHeight, dirLabel: editDirLabel, fontLatin: editFontLatin, fontCJK: editFontCJK,
      textEncoding: editTextEncoding,
      sendHalfwidthPunct: editSendHalfwidthPunct,
      pauseFollowOnScroll: editPauseFollowOnScroll,
      backgroundMode: editBackgroundMode, showSuggestTab: editShowSuggestTab, showMcpTab: editShowMcpTab,
      showDataTab: editShowDataTab,
      showLogTools: editShowLogTools, showFileLogPanel: editShowFileLogPanel,
      hiddenDataTools: [...editHiddenDataTools],
      codecDefaultEncoding: editCodecDefaultEncoding,
      hiddenCodecOperations: [...editHiddenCodecOperations],
      smsDefaultSmsc: editSmsDefaultSmsc.trim(),
      smsDefaultEncoding: editSmsDefaultEncoding,
      smsDefaultValidityPeriod: editSmsDefaultValidity === 'none' ? null : Number(editSmsDefaultValidity),
      hiddenDataFillPatterns: [...editHiddenDataFillPatterns],
      hiddenChecksumAlgorithms: [...editHiddenChecksumAlgorithms],
      qcFontSize: editQcFontSize, qcInputHeight: editQcInputHeight, qcRowGap: editQcRowGap, qcFontFamily: editQcFontFamily,
      baudRates, errorKeywords: [...editErrorKeywords], ringBuffer: editRingBuffer, logBufferBytes: editLogBufferBytes,
      theme: editTheme, custom: { ...editCustom },
      mcpAutoStart: editMcpAutoStart, mcpPort: editMcpPort,
      kbBaseUrl: editedBase, disabledDocIds: [...editDisabledDocIds],
      kbAutoRefresh: editKbAutoRefresh, suggestEnabled: editSuggestEnabled,
      suggestMinChars: editSuggestMinChars, suggestIgnoreAtPrefix: editSuggestIgnoreAtPrefix,
      suggestMaxManual: editSuggestMaxManual, suggestMaxHistory: editSuggestMaxHistory,
      historyLimit: editHistoryLimit,
    };
  }
  // 与另一版同步时只刷新尚未编辑的字段。已输入的地址和凭据始终留给用户确认。
  function refreshSharedDraft(settings: Settings) {
    const base = lastAppliedEdits;
    if (!base || saving) return;
    const local = currentEdits();
    const ci = settings.command_index;
    const untouched = (key: keyof EditValues) => JSON.stringify(local[key]) === JSON.stringify(base[key]);
    const updated: (keyof EditValues)[] = [];
    function sync(key: keyof EditValues, apply: () => void) {
      if (!untouched(key)) return;
      apply();
      updated.push(key);
    }
    sync('baudRates', () => { editBaudRates = [...settings.presets.baud_rates]; });
    sync('errorKeywords', () => { editErrorKeywords = [...new Set(settings.error_keywords.map(k => k.trim()).filter(Boolean))]; });
    sync('kbAutoRefresh', () => { editKbAutoRefresh = ci.auto_refresh ?? true; });
    sync('disabledDocIds', () => { editDisabledDocIds = [...(ci.disabled_doc_ids ?? [])]; });
    sync('suggestEnabled', () => { editSuggestEnabled = ci.suggest_enabled ?? true; });
    sync('suggestMinChars', () => { editSuggestMinChars = ci.suggest_min_chars ?? defaultSuggestLimits.minChars; });
    sync('suggestIgnoreAtPrefix', () => { editSuggestIgnoreAtPrefix = ci.suggest_ignore_at_prefix ?? defaultSuggestLimits.ignoreAtPrefix; });
    sync('suggestMaxManual', () => { editSuggestMaxManual = ci.suggest_max_manual ?? defaultSuggestLimits.maxManual; });
    sync('suggestMaxHistory', () => { editSuggestMaxHistory = ci.suggest_max_history ?? defaultSuggestLimits.maxHistory; });
    sync('historyLimit', () => { editHistoryLimit = ci.history_limit ?? DEFAULT_HISTORY_LIMIT; });
    const refreshed = currentEdits();
    for (const key of updated) Object.assign(base, { [key]: refreshed[key] });
    if (!editKbBaseUrl.trim()) base.kbBaseUrl = (ci.base_url ?? '').trim();
  }

  function editsSnapshot(): string {
    return JSON.stringify(currentEdits());
  }
  // 上次加载/应用时的编辑值:脏检测基准,也是补丁的比对基准
  let lastAppliedEdits = $state<EditValues | null>(null);
  // Key 不在 EditValues 里(不进补丁、不下发),脏检测单独把"输入框里有待保存的新 Key"算进来
  const hasUnsavedChanges = $derived(
    (lastAppliedEdits !== null && editsSnapshot() !== JSON.stringify(lastAppliedEdits)) ||
      editKbApiKey.trim().length > 0,
  );
  // 保存失败的原因(值无效、写盘失败),显示在按钮栏;下次应用/保存或重开对话框时清掉
  let saveError = $state<string | null>(null);
  // 只串行化保存，不锁编辑控件；等待 IPC 时产生的新改动仍是未保存草稿。
  let saving = $state(false);

  export function show(
    section: Section = 'about',
    extMod: 'suggest' | 'mcp' | 'quick' | 'data' | null = null,
    anchor: 'baud' | null = null,
  ) {
    editUpdateSourceUrl = cachedSettings.value?.updater?.source_url ?? '';
    editBaudRates = [...presetBaudRates.value];
    editTheme = theme.value;
    editCustom = { ...customTheme.value };
    editFontSize = logFontSize.value;
    editLineHeight = logLineHeight.value;
    editDirLabel = logDirLabelStyle.value;
    origDirLabel = logDirLabelStyle.value;
    editFontLatin = logFontLatin.value;
    editFontCJK = logFontCJK.value;
    origFontLatin = logFontLatin.value;
    origFontCJK = logFontCJK.value;
    editTextEncoding = textEncoding.value;
    editSendHalfwidthPunct = cachedSettings.value?.ui?.send_halfwidth_punct ?? true;
    origTextEncoding = textEncoding.value;
    newBaud = '';
    editMcpAutoStart = cachedSettings.value?.mcp?.auto_start ?? true;
    editMcpPort = cachedSettings.value?.mcp?.port ?? 34594;
    editBackgroundMode = cachedSettings.value?.ui?.background_mode ?? false;
    editShowLogTools = cachedSettings.value?.ui?.show_log_tools ?? false;
    editShowFileLogPanel = cachedSettings.value?.ui?.show_file_log_panel ?? true;
    editShowSuggestTab = cachedSettings.value?.ui?.show_suggest_tab ?? true;
    editShowMcpTab = cachedSettings.value?.ui?.show_mcp_tab ?? false;
    editShowDataTab = cachedSettings.value?.ui?.show_data_tab ?? true;
    editHiddenDataTools = [...(cachedSettings.value?.ui?.hidden_data_tools ?? [])];
    editCodecDefaultEncoding = codecDefaultEncoding(cachedSettings.value?.ui);
    const optionalOperations = new Set<string>(CODEC_OPERATIONS.filter(option => !isFixedCodecOperation(option.value)).map(option => option.value));
    editHiddenCodecOperations = (cachedSettings.value?.ui?.hidden_codec_operations ?? []).filter(value => optionalOperations.has(value));
    const smsDefaults = smsDefaultsFromSettings(cachedSettings.value?.ui);
    editSmsDefaultSmsc = smsDefaults.smsc;
    editSmsDefaultEncoding = smsDefaults.encoding;
    editSmsDefaultValidity = smsDefaults.validity_period === null ? 'none' : String(smsDefaults.validity_period);
    const dataFillValues = new Set<string>(DATA_SOURCE_OPTIONS.filter((option) => option.value !== 'content').map((option) => option.value));
    const checksumValues = new Set<string>(CHECKSUM_OPTIONS.filter((option) => option.value !== 'none').map((option) => option.value));
    editHiddenDataFillPatterns = (cachedSettings.value?.ui?.hidden_data_fill_patterns ?? []).filter((value) => dataFillValues.has(value));
    editHiddenChecksumAlgorithms = (cachedSettings.value?.ui?.hidden_checksum_algorithms ?? []).filter((value) => checksumValues.has(value));
    editQcFontSize = cachedSettings.value?.ui?.qc_font_size ?? 13;
    editQcInputHeight = cachedSettings.value?.ui?.qc_input_height ?? 28;
    editQcRowGap = cachedSettings.value?.ui?.qc_row_gap ?? 4;
    editQcFontFamily = cachedSettings.value?.ui?.qc_font_family ?? 'default';
    // 去空白项 + 去重:列表按关键词本身做 key,手改配置文件塞进重复项会让 {#each} 报错
    editErrorKeywords = [...new Set((cachedSettings.value?.error_keywords ?? []).map((k) => k.trim()).filter(Boolean))];
    newKeyword = '';
    const logLimits = resolveLogLimits(cachedSettings.value?.ui);
    editRingBuffer = logLimits.lines;
    editLogBufferBytes = logLimits.bytes;
    editPauseFollowOnScroll = cachedSettings.value?.ui?.pause_follow_on_scroll ?? false;
    exitArmed = false;
    if (exitArmTimer) { clearTimeout(exitArmTimer); exitArmTimer = null; }
    const ci = cachedSettings.value?.command_index;
    editSuggestEnabled = ci?.suggest_enabled ?? true;
    // 地址与 Key 一样从空开始,填了才是"要改成这个"。地址仍明文存在 settings.json 里
    // (那份暴露面权衡后接受了),但设置页不显示它——内置注入的那个不下发前端,已存的也不回填。
    // 状态只由占位文字表达("已保存"/"已内置")。空框 = 不改:要换填新值,要彻底去掉改配置文件
    // (只为这个在行里加一个"清除"按钮不值得——两行输入框会因此错开)。
    editKbBaseUrl = '';
    editKbApiKey = '';
    editKbAutoRefresh = ci?.auto_refresh ?? true;
    editDisabledDocIds = [...(ci?.disabled_doc_ids ?? [])];
    editSuggestMinChars = ci?.suggest_min_chars ?? defaultSuggestLimits.minChars;
    editSuggestIgnoreAtPrefix = ci?.suggest_ignore_at_prefix ?? defaultSuggestLimits.ignoreAtPrefix;
    editSuggestMaxManual = ci?.suggest_max_manual ?? defaultSuggestLimits.maxManual;
    editSuggestMaxHistory = ci?.suggest_max_history ?? defaultSuggestLimits.maxHistory;
    editHistoryLimit = ci?.history_limit ?? DEFAULT_HISTORY_LIMIT;
    showApiKey = false;
    indexRefreshMsg = null;
    historyCleared = false;
    keyCleared = false;
    saveError = null;
    // 所有设置分组每次开窗默认收起，不持久化展开状态。
    // 例外:带 anchor 跳进来的那一节要展开——连接栏"添加…"跳过来却是收起的
    // 等于什么也没发生。
    openBaud = anchor === 'baud';
    openApp = false;
    openSend = false;
    openLogEncoding = false;
    openLogBuffer = false;
    openErrorKeywords = false;
    openMainPanels = false;
    openDirs = false;
    openKb = false;
    openManuals = false;
    openBehavior = false;
    openHistory = false;
    openDataFillOptions = false;
    openSmsDefaults = false;
    openChecksumOptions = false;
    openCodecDefaults = false;
    openCodecOperations = false;
    expandedGroups = [];
    // 记录"加载态快照",作为脏检测与补丁的基准:之后编辑副本变 ≠ 此快照 = 有未应用改动
    lastAppliedEdits = currentEdits();
    activeSection = section;
    // 外部触发可带子模块:指令查询面板的齿轮按钮 → 直接进指令联想子页
    extModule = extMod;
    open = true;
    // 展开的那一节渲染出来之后再聚焦,省得用户还要自己点输入框
    if (anchor === 'baud') {
      tick().then(() => {
        baudInputEl?.focus();
        baudInputEl?.select();
      });
    }
    // 进入关于页时懒加载版本号（仅首次拉取，失败兜底）
    if (section === 'about' && !version.value) {
      getVersion()
        .then((v) => (version.value = v))
        .catch(() => (version.value = '0.3.14'));
    }
  }

  function showRequest(request: { section: string; ext_module: string | null; anchor: string | null }) {
    show(
      request.section as Section,
      request.ext_module as 'suggest' | 'mcp' | 'quick' | 'data' | null,
      request.anchor as 'baud' | null,
    );
  }

  async function prepareRequest(request: SettingsOpenRequest) {
    const epoch = ++requestEpoch;
    lastRequest = request;
    openingError = '';
    loading = !open;
    traceSettings('prepare_started', request);
    let failure: string | null = null;
    try {
      if (!open) {
        traceSettings('loading_settings', request);
        const settings = await withSettingsTimeout(getSettings(), '读取设置');
        traceSettings('settings_loaded', request, { superseded: !mounted || epoch !== requestEpoch });
        if (!mounted || epoch !== requestEpoch) return;
        applySharedSettings(settings);
        showRequest(request);
      } else if (!saving) {
        activeSection = request.section as Section;
        extModule = request.ext_module;
        if (request.anchor === 'baud') openBaud = true;
      }
      loading = false;
      await tick();
      traceSettings('dom_committed', request, { superseded: !mounted || epoch !== requestEpoch, root: diagnosticDomSnapshot(diagnosticRoot) });
      if (!mounted || epoch !== requestEpoch) return;
      await withSettingsTimeout(showSettingsWindow(), '显示设置窗口', 2000);
      traceSettings('native_show_returned', request);
      probeSettings(request, epoch);
    } catch (error) {
      traceSettings('prepare_failed', request, { error });
      failure = `打开设置失败:${error}`;
      if (!mounted || epoch !== requestEpoch) return;
      if (open) saveError = `打开设置失败:${error}`;
      else openingError = `读取设置失败:${error}`;
      await tick();
      await withSettingsTimeout(showSettingsWindow(), '显示设置窗口', 2000)
        .then(() => { traceSettings('error_page_show_returned', request); probeSettings(request, epoch); })
        .catch((showError) => console.error('显示设置窗口失败:', showError));
    } finally {
      if (epoch === requestEpoch) loading = false;
      const cancelled = !mounted || epoch !== requestEpoch;
      traceSettings('acknowledging', request, { cancelled, failure });
      await completeSettingsOpen(request.request_id, cancelled ? null : failure, cancelled)
        .then(() => traceSettings('acknowledged', request, { cancelled, failure }))
        .catch((completionError) => console.error('确认设置窗口打开结果失败:', completionError));
    }
  }

  function openPendingRequest(initial = false, request?: SettingsOpenRequest) {
    traceSettings('request_queued', request ?? lastRequest, { initial, notified: Boolean(request) });
    openingTask = openingTask.catch((error) => console.error('上次打开设置失败:', error))
      .then(() => consumePendingRequest(initial, request))
      .catch((error) => console.error('处理设置打开请求失败:', error));
    return openingTask;
  }

  function retryOpen() {
    return retryPendingRequest ? openPendingRequest(true) : prepareRequest(lastRequest);
  }

  async function consumePendingRequest(initial: boolean, notifiedRequest?: SettingsOpenRequest) {
    retryPendingRequest = false;
    try {
      await withSettingsTimeout(hidingTask ?? Promise.resolve(), '等待设置窗口关闭');
      const request = notifiedRequest ?? await withSettingsTimeout(takePendingSettings(), '读取设置打开请求');
      traceSettings('request_consumed', request ?? lastRequest, { initial, has_request: Boolean(request) });
      if (!mounted) return;
      if (request || (initial && !open && !openingError)) await prepareRequest(request ?? lastRequest);
    } catch (error) {
      console.error('读取设置打开请求失败:', error);
      if (!mounted) return;
      retryPendingRequest = initial && !notifiedRequest;
      lastRequest = notifiedRequest ?? lastRequest;
      openingError = `打开设置失败:${error}`;
      await tick();
      await withSettingsTimeout(showSettingsWindow(), '显示设置窗口', 2000)
        .catch((showError) => console.error('显示设置窗口失败:', showError));
      await completeSettingsOpen(lastRequest.request_id, openingError)
        .catch((completionError) => console.error('确认设置窗口打开结果失败:', completionError));
    }
  }

  onMount(() => {
    if (!standalone) return;
    mounted = true;
    traceSettings('mounted');
    const unlistenClose = appWindow.onCloseRequested((event) => {
      event.preventDefault();
      handleCancel();
    });
    const unlistenRequest = onSettingsOpenRequest((request) => { void openPendingRequest(false, request); });
    unlistenRequest.then(() => { traceSettings('listener_ready'); return openPendingRequest(true); }).catch((error) => console.error('初始化设置窗口失败:', error));
    const unlistenSettings = onSettingsChanged(() => {
      if (!open) return;
      void kbCredentialStatus().then(status => { kbCred = status; }).catch(() => {});
      const epoch = requestEpoch;
      getSettings().then((settings) => {
        if (mounted && open && epoch === requestEpoch) {
          refreshSharedDraft(settings);
          applySharedSettings(settings);
        }
      }).catch((error) => console.error('刷新设置失败:', error));
    });
    return () => {
      traceSettings('unmounted');
      mounted = false;
      requestEpoch++;
      for (const listener of [unlistenRequest, unlistenClose, unlistenSettings]) {
        listener.then((unlisten) => unlisten()).catch(() => {});
      }
    };
  });

  // 选中主题：即时预览（应用到 <html>），但不落盘；取消则恢复原值
  function selectTheme(value: string) {
    editTheme = value;
    applyTheme(value, editCustom);
    emitPreview();
  }

  // 打开独立主题编辑器窗口（单例，已存在则聚焦）
  async function openThemeEditorWindow() {
    if (saving) return;
    saveError = null;
    try {
      // 必须先等目标窗口创建/聚焦成功，再隐藏设置页。
      // 主题编辑器自行读取已保存色板；打开失败时保留本页草稿与取消基准。
      await openThemeEditor();
      await closeWindow();
    } catch (e) {
      console.error('打开主题编辑器失败:', e);
      saveError = `打开主题编辑器失败:${e}`;
    }
  }

  // 字号/行高：即时预览（带上当前英文/中文字体）
  function changeFontSize(v: number) {
    editFontSize = v;
    applyLogFont(v, editLineHeight, editFontLatin, editFontCJK);
    emitPreview();
  }
  function changeLineHeight(v: number) {
    editLineHeight = v;
    applyLogFont(editFontSize, v, editFontLatin, editFontCJK);
    emitPreview();
  }
  // 方向标签样式：即时预览
  function changeDirLabel(v: 'short' | 'full') {
    editDirLabel = v;
    logDirLabelStyle.value = v;
    emitPreview();
  }
  // 英文字体：选预设即时预览
  function selectFontLatin(value: string) {
    editFontLatin = value;
    applyLogFont(editFontSize, editLineHeight, value, editFontCJK);
    emitPreview();
  }
  // 中文字体：选预设即时预览
  function selectFontCJK(value: string) {
    editFontCJK = value;
    applyLogFont(editFontSize, editLineHeight, editFontLatin, value);
    emitPreview();
  }

  function selectTextEncoding(value: 'ascii' | 'utf8' | 'gbk') {
    editTextEncoding = value;
    emitPreview();
  }

  function addBaud() {
    const n = Number(newBaud);
    // 后端是 u32 列表,小数/非数字保存时整份被拒,这里就挡掉
    if (!Number.isInteger(n) || n <= 0) return;
    if (editBaudRates.includes(n)) {
      newBaud = '';
      return;
    }
    editBaudRates = [...editBaudRates, n].sort((a, b) => a - b);
    newBaud = '';
  }

  /** 添加错误关键词。去空白、忽略重复(大小写无关,因为匹配本身就不分大小写)。 */
  function addKeyword() {
    const k = newKeyword.trim();
    if (!k) return;
    if (editErrorKeywords.some((x) => x.toLowerCase() === k.toLowerCase())) {
      newKeyword = '';
      return;
    }
    editErrorKeywords = [...editErrorKeywords, k];
    newKeyword = '';
  }

  function removeKeyword(k: string) {
    editErrorKeywords = editErrorKeywords.filter((x) => x !== k);
  }

  /** 退出前的二次确认:第一下只是"上膛",3 秒内再点才真退出。
   *  这一下会断开所有连接、停掉 MCP(agent 正在用也一样),不该一击即中;
   *  用两段式按钮而不是弹窗——设置页本身已经是对话框,再叠一层弹窗更重。 */
  function handleExitClick() {
    if (!exitArmed) {
      exitArmed = true;
      if (exitArmTimer) clearTimeout(exitArmTimer);
      exitArmTimer = setTimeout(() => (exitArmed = false), 3000);
      return;
    }
    if (exitArmTimer) { clearTimeout(exitArmTimer); exitArmTimer = null; }
    exitApp();
  }

  function removeBaud(n: number) {
    // 内置默认波特率不可删除
    if (isDefault(n)) return;
    editBaudRates = editBaudRates.filter((b) => b !== n);
  }

  /** 只把"相对上次加载/应用变了"的编辑项装进补丁。整份提交会把别处(另一窗口、agent、
   *  主题编辑器)在本对话框打开期间改过的字段用这里的旧副本冲回去;只交差异就互不干扰。 */
  function buildPatch(cur: EditValues): SettingsPatch {
    const base = lastAppliedEdits;
    const changed = (k: keyof EditValues) => !base || JSON.stringify(cur[k]) !== JSON.stringify(base[k]);
    const patch: SettingsPatch = {};
    if (changed('updateSourceUrl')) patch.updater = { source_url: cur.updateSourceUrl };
    const ui: NonNullable<SettingsPatch['ui']> = {};
    if (changed('fontSize')) ui.log_font_size = cur.fontSize;
    if (changed('lineHeight')) ui.log_line_height = cur.lineHeight;
    if (changed('dirLabel')) ui.log_dir_label = cur.dirLabel;
    if (changed('fontLatin')) ui.log_font_latin = cur.fontLatin;
    if (changed('fontCJK')) ui.log_font_cjk = cur.fontCJK;
    if (changed('textEncoding')) ui.text_encoding = cur.textEncoding === 'utf8' ? 'Utf8' : cur.textEncoding === 'gbk' ? 'Gbk' : 'Ascii';
    if (changed('sendHalfwidthPunct')) ui.send_halfwidth_punct = cur.sendHalfwidthPunct;
    if (changed('backgroundMode')) ui.background_mode = cur.backgroundMode;
    if (changed('showLogTools')) ui.show_log_tools = cur.showLogTools;
    if (changed('showFileLogPanel')) ui.show_file_log_panel = cur.showFileLogPanel;
    if (changed('showSuggestTab')) ui.show_suggest_tab = cur.showSuggestTab;
    if (changed('showMcpTab')) ui.show_mcp_tab = cur.showMcpTab;
    if (changed('showDataTab')) ui.show_data_tab = cur.showDataTab;
    if (changed('hiddenDataTools')) ui.hidden_data_tools = cur.hiddenDataTools;
    if (changed('codecDefaultEncoding')) ui.codec_default_encoding = cur.codecDefaultEncoding;
    if (changed('hiddenCodecOperations')) ui.hidden_codec_operations = cur.hiddenCodecOperations;
    if (changed('smsDefaultSmsc')) ui.sms_default_smsc = cur.smsDefaultSmsc;
    if (changed('smsDefaultEncoding')) ui.sms_default_encoding = cur.smsDefaultEncoding;
    if (changed('smsDefaultValidityPeriod')) ui.sms_default_validity_period = cur.smsDefaultValidityPeriod;
    if (changed('hiddenDataFillPatterns')) ui.hidden_data_fill_patterns = cur.hiddenDataFillPatterns;
    if (changed('hiddenChecksumAlgorithms')) ui.hidden_checksum_algorithms = cur.hiddenChecksumAlgorithms;
    if (changed('qcFontSize')) ui.qc_font_size = cur.qcFontSize;
    if (changed('qcInputHeight')) ui.qc_input_height = cur.qcInputHeight;
    if (changed('qcRowGap')) ui.qc_row_gap = cur.qcRowGap;
    if (changed('qcFontFamily')) ui.qc_font_family = cur.qcFontFamily;
    if (changed('ringBuffer')) ui.ring_buffer_capacity = cur.ringBuffer;
    if (changed('logBufferBytes')) ui.log_buffer_max_bytes = cur.logBufferBytes;
    if (changed('pauseFollowOnScroll')) ui.pause_follow_on_scroll = cur.pauseFollowOnScroll;
    if (Object.keys(ui).length) patch.ui = ui;
    if (changed('errorKeywords')) patch.error_keywords = cur.errorKeywords;
    const presets: NonNullable<SettingsPatch['presets']> = {};
    if (changed('baudRates')) presets.baud_rates = cur.baudRates;
    if (changed('theme')) presets.theme = cur.theme;
    if (changed('custom')) presets.custom_theme = cur.custom;
    if (Object.keys(presets).length) patch.presets = presets;
    const mcp: NonNullable<SettingsPatch['mcp']> = {};
    if (changed('mcpAutoStart')) mcp.auto_start = cur.mcpAutoStart;
    if (changed('mcpPort')) mcp.port = cur.mcpPort;
    if (Object.keys(mcp).length) patch.mcp = mcp;
    const ci: NonNullable<SettingsPatch['command_index']> = {};
    if (changed('kbBaseUrl')) ci.base_url = cur.kbBaseUrl;
    // api_key 不在这里:它不是 Settings 的字段,由 applyEdits 单独调 kbSetApiKey 存进
    // DPAPI 凭据文件(见 config/secret.rs)
    if (changed('disabledDocIds')) ci.disabled_doc_ids = cur.disabledDocIds;
    if (changed('kbAutoRefresh')) ci.auto_refresh = cur.kbAutoRefresh;
    if (changed('suggestEnabled')) ci.suggest_enabled = cur.suggestEnabled;
    if (changed('suggestMinChars')) ci.suggest_min_chars = cur.suggestMinChars;
    if (changed('suggestIgnoreAtPrefix')) ci.suggest_ignore_at_prefix = cur.suggestIgnoreAtPrefix;
    if (changed('suggestMaxManual')) ci.suggest_max_manual = cur.suggestMaxManual;
    if (changed('suggestMaxHistory')) ci.suggest_max_history = cur.suggestMaxHistory;
    if (changed('historyLimit')) ci.history_limit = cur.historyLimit;
    if (Object.keys(ci).length) patch.command_index = ci;
    return patch;
  }

  /** 应用:落盘 + 同步预览 store + 更新 cachedSettings,但不关窗。供"应用"按钮和"保存"共用。
   *  返回是否成功:失败(端口留空/越界、写盘出错)时 store 不动、原因显示在按钮栏,"保存"不关窗——
   *  原先失败只进 console,对话框照常关掉、界面按新值显示,重启后全部回到旧值。 */
  async function applyEdits(): Promise<boolean> {
    if (saving) return false;
    saveError = null;
    if (!CODEC_ENCODINGS.some(option => option.value === editCodecDefaultEncoding)) {
      saveError = '请选择有效的编解码默认文本编码';
      return false;
    }
    if (editSmsDefaultSmsc.trim() && !/^\+?\d{1,20}$/u.test(editSmsDefaultSmsc.trim())) {
      saveError = '默认短信中心号码需为 1–20 位数字，可带 +，或留空使用模组设置';
      return false;
    }
    if (!SMS_ENCODING_OPTIONS.some(option => option.value === editSmsDefaultEncoding) ||
      (editSmsDefaultValidity !== 'none' && (!Number.isInteger(Number(editSmsDefaultValidity)) || Number(editSmsDefaultValidity) < 0 || Number(editSmsDefaultValidity) > 255))) {
      saveError = '请选择有效的短信默认编码和有效期';
      return false;
    }
    // 数字输入框清空会绑成 null,越界的端口后端也会拒;先在这里给出能看懂的原因
    if (!Number.isInteger(editMcpPort) || editMcpPort < 1024 || editMcpPort > 65535) {
      saveError = 'MCP 端口须为 1024–65535 的整数';
      return false;
    }
    // 在第一次 await（包括凭据保存）之前固定整份提交。之后仍允许编辑，
    // 但补丁、保存成功的基准只能认这份快照，不能把后来输入的值一起当作已落盘。
    const submitted = currentEdits();
    const submittedKeyInput = editKbApiKey;
    const submittedBaseInput = editKbBaseUrl;
    const patch = buildPatch(submitted);
    saving = true;
    try {
      // Key 独立保存、不进入 Settings。若等待期间又输入了新 Key，保留新输入。
      const newKey = submittedKeyInput.trim();
      if (newKey) {
        try {
          await kbSetApiKey(newKey, submitted.kbBaseUrl);
        } catch (e) {
          console.error('保存知识库 Key 失败:', e);
          saveError = `保存 API Key 失败:${e}`;
          return false;
        }
        if (editKbApiKey === submittedKeyInput) {
          editKbApiKey = '';
          showApiKey = false;
        }
        keyCleared = false;
        kbCred = { ...kbCred, user_key: 'set' };
      }
      if (Object.keys(patch).length > 0) {
        let next: Settings;
        try {
          next = await patchSettings(patch);
        } catch (e) {
          console.error('保存设置失败:', e);
          saveError = `保存失败:${e}`;
          return false;
        }
        // store 和取消时的恢复值只采用后端实际保存的结果，而不是仍可继续编辑的副本。
        applySharedSettings(next);
        origDirLabel = logDirLabelStyle.value;
        origFontLatin = logFontLatin.value;
        origFontCJK = logFontCJK.value;
        origTextEncoding = textEncoding.value;
        // 已提交的地址不回显，但不能清掉等待期间输入的另一个地址。
        if (editKbBaseUrl === submittedBaseInput) editKbBaseUrl = '';
      }
      lastAppliedEdits = submitted;
      if (hasUnsavedChanges) {
        // 保存结果可能刷新了界面；新的草稿继续预览，但不写进已保存的 store/基准。
        applyTheme(editTheme, editCustom);
        applyLogFont(editFontSize, editLineHeight, editFontLatin, editFontCJK);
        emitPreview();
      }
      return true;
    } finally {
      saving = false;
    }
  }

  /** 应用:保存但不关窗,便于继续调其他设置项。 */
  async function handleApply() {
    await applyEdits();
  }

  /** 保存成功且没有后来输入的草稿才关窗；否则保留窗口，允许继续应用/保存。 */
  async function handleSave() {
    if (await applyEdits() && !hasUnsavedChanges) await closeWindow();
  }

  // 刷新指令库:用编辑框里的地址/Key(不必先保存)。缓存更新后后端广播,commandIndex store 自己重载。
  // 后端是增量的:updated_at 与条数都没变的手册直接沿用缓存,所以文案带上"重拉了几本"。
  async function handleRefreshIndex() {
    if (!canRefreshIndex) return;
    indexRefreshing = true;
    indexRefreshMsg = null;
    try {
      const r = await commandIndexRefresh(editKbBaseUrl, editKbApiKey);
      const detail = r.refreshed === 0
        ? '各手册均无更新'
        : `重拉 ${r.refreshed} 本${r.skipped ? `,${r.skipped} 本无更新` : ''}`;
      indexRefreshMsg = r.failed.length
        ? { kind: 'warn', text: `${r.failed.length} 本手册更新失败,沿用旧缓存:${r.failed.join('、')}` }
        : { kind: 'ok', text: `已更新 · ${detail} · 共 ${r.doc_count} 本手册 ${r.cmd_count} 条指令` };
    } catch (e) {
      indexRefreshMsg = { kind: 'error', text: `刷新失败:${e}` };
    } finally {
      indexRefreshing = false;
    }
  }

  /** 手册行末尾的"刷新这一本":只拉这本,其余沿用缓存。与全量刷新共用后端那把标志,
   *  所以一次只能刷一本(其余行的按钮期间禁用)。 */
  async function handleRefreshDoc(id: number) {
    if (!canRefreshIndex || indexRefreshingDocId !== null || indexRefreshing) return;
    indexRefreshingDocId = id;
    indexRefreshMsg = null;
    try {
      const r = await commandIndexRefreshDoc(editKbBaseUrl, editKbApiKey, id);
      indexRefreshMsg = r.cmd_status === 'done'
        ? { kind: 'ok', text: `已更新《${r.title}》· ${r.cmd_count} 条指令` }
        : {
            kind: 'warn',
            text: `《${r.title}》${r.cmd_status === 'running' ? '知识库仍在提取指令,稍后再刷' : r.cmd_status === 'failed' ? '知识库提取失败,没有可用指令' : '知识库尚未提取指令'}`,
          };
    } catch (e) {
      indexRefreshMsg = { kind: 'error', text: `刷新失败:${e}` };
    } finally {
      indexRefreshingDocId = null;
    }
  }

  /** 地址行"测试"按钮:轻量探活(只请求手册列表接口),结果写进状态行复用展示,不落盘。 */
  async function handleTestConnection() {
    if (!canRefreshIndex || indexTesting) return;
    indexTesting = true;
    indexRefreshMsg = null;
    try {
      const msg = await commandIndexTestConnection(editKbBaseUrl, editKbApiKey);
      indexRefreshMsg = { kind: 'ok', text: msg };
    } catch (e) {
      indexRefreshMsg = { kind: 'error', text: `连通失败:${e}` };
    } finally {
      indexTesting = false;
    }
  }

  // 勾选 = 不在排除名单
  function toggleDoc(id: number, checked: boolean) {
    editDisabledDocIds = checked ? editDisabledDocIds.filter((d) => d !== id) : [...editDisabledDocIds, id];
  }

  // 数据处理选项的 checkbox 表示“显示”，落盘则只记录隐藏项；固定兜底项不进入隐藏数组。
  function setDataToolVisible(value: string, visible: boolean) {
    editHiddenDataTools = visible
      ? editHiddenDataTools.filter((item) => item !== value)
      : [...new Set([...editHiddenDataTools, value])];
  }

  function setCodecOperationVisible(value: string, visible: boolean) {
    if (isFixedCodecOperation(value)) return;
    editHiddenCodecOperations = visible
      ? editHiddenCodecOperations.filter(item => item !== value)
      : [...new Set([...editHiddenCodecOperations, value])];
  }

  function setDataFillPatternVisible(value: string, visible: boolean) {
    if (value === 'content') return;
    editHiddenDataFillPatterns = visible
      ? editHiddenDataFillPatterns.filter((item) => item !== value)
      : [...new Set([...editHiddenDataFillPatterns, value])];
  }

  function setChecksumAlgorithmVisible(value: string, visible: boolean) {
    if (value === 'none') return;
    editHiddenChecksumAlgorithms = visible
      ? editHiddenChecksumAlgorithms.filter((item) => item !== value)
      : [...new Set([...editHiddenChecksumAlgorithms, value])];
  }

  // ===== 手册列表按知识库分组折叠 =====
  // 分组名来自手册列表接口的 group_names(管理员在知识库 Web 端归的组)。一本手册可属多个分组,
  // 则在每个分组下各出现一次——勾选绑的是 doc id,两处联动。排除名单存的始终是 doc id,
  // 分组只是批量勾选的入口:管理员那边调整分组时,已有的排除名单不会跟着漂移。
  const UNGROUPED = '未分组';
  /** null = 没有任何手册带分组(含旧缓存无此字段)→ 按原来的平铺渲染,不显示分组头。 */
  const docGroups = $derived.by((): { name: string; docs: ManualDocument[] }[] | null => {
    const docs = commandIndex.documents;
    if (!docs.some((d) => d.group_names.length)) return null;
    const map = new Map<string, ManualDocument[]>();
    for (const d of docs) {
      for (const name of d.group_names.length ? d.group_names : [UNGROUPED]) {
        const arr = map.get(name);
        if (arr) arr.push(d);
        else map.set(name, [d]);
      }
    }
    // 分组顺序按首次出现(即手册列表顺序,与"同名指令主记录取排前面那本"同一个依据),未分组垫底
    const groups = [...map].map(([name, ds]) => ({ name, docs: ds }));
    return [...groups.filter((g) => g.name !== UNGROUPED), ...groups.filter((g) => g.name === UNGROUPED)];
  });

  // ===== 指令联想子页的分节折叠 =====
  // 子页有 4 节(手册/知识库/联想行为/发送历史),铺开约 800px 而内容区只有 400px。
  // 默认全部收起，头部显示当前值摘要；未配置知识库也不自动展开。
  // 展开状态只在本次开着设置页期间有效,每次 show() 重置(纯视图状态,不进 settings.json)。
  let openManuals = $state(false);
  // 通用页各节的折叠状态:全铺开约 1100px,而内容区只有 360px
  let openBaud = $state(false);
  let openSend = $state(false);
  let openLogEncoding = $state(false);
  let openLogBuffer = $state(false);
  let openErrorKeywords = $state(false);
  let openMainPanels = $state(false);
  let openApp = $state(false);
  let openDirs = $state(false);
  let openKb = $state(false);
  let openBehavior = $state(false);
  let openHistory = $state(false);
  let openDataFillOptions = $state(false);
  let openCodecDefaults = $state(false);
  let openCodecOperations = $state(false);
  const codecOperationsSummary = $derived(
    '显示 ' + CODEC_OPERATIONS.filter(option => isFixedCodecOperation(option.value) || !editHiddenCodecOperations.includes(option.value)).length + ' / ' + CODEC_OPERATIONS.length + ' 项',
  );
  let openSmsDefaults = $state(false);
  let openChecksumOptions = $state(false);

  /** 收起时看得见当前值:全部预设波特率(过长由折叠头自己截断) */
  const baudSummary = $derived(editBaudRates.join(' · ') || '无');
  const sendSummary = $derived(editSendHalfwidthPunct ? '中文标点转半角' : '原样发送');
  /** 关闭的详细说明收进感叹号:一两句讲清"做什么、不管哪里" */
  const sendPunctHelp = $derived.by(() => editSendHalfwidthPunct
    ? '把中文标点(？，：（）等)转成半角再发,引号内的不动。只影响输入框与快捷指令,MCP 和 HEX 模式不受影响。'
    : '原样透传,中文标点按 UTF-8 多字节发出去,模组通常回 ERROR。只影响输入框与快捷指令。');
  const mainPanelsSummary = $derived(
    editShowLogTools
      ? (editShowFileLogPanel ? '全部显示' : '仅筛选工具')
      : (editShowFileLogPanel ? '仅文件与日志' : '全部隐藏'),
  );
  /** 收起时看得见当前值:关窗到底会不会断连接 */
  const appSummary = $derived(editBackgroundMode ? '托盘常驻' : '关窗即退出');
  /** 收起时看得见当前值:数据落在系统标准位置还是被挪走了 */
  const dirsSummary = $derived(
    dirs === null
      ? ''
      : dirs.mode === 'portable'
        ? '便携模式'
        : dirs.mode === 'custom'
          ? '自定义目录'
          : '系统标准位置',
  );
  /** 日志页「内容」组三行收起时的当前值(「显示」组常驻不折叠,不需要摘要) */
  const logEncodingSummary = $derived.by(() => {
    const enc = editTextEncoding === 'utf8' ? 'UTF-8' : editTextEncoding === 'gbk' ? 'GBK' : 'ASCII';
    return editPauseFollowOnScroll ? `${enc} · 上滚暂停` : enc;
  });
  const logBufferSummary = $derived.by(() => `${editRingBuffer.toLocaleString()} 行 · ${editLogBufferBytes / LOG_MIB} MiB`);
  const errorKeywordsSummary = $derived.by(() => (editErrorKeywords.length ? `${editErrorKeywords.length} 个` : '未设置'));

  const kbSummary = $derived.by(() => {
    if (!hasBase || !hasKey) return '未配置';
    // 地址不进摘要:设置页里本来就不显示它,折叠头再印一遍等于没藏
    return editedBase ? '已配置' : '已内置';
  });
  const manualSummary = $derived.by(() => {
    const ready = commandIndex.documents.filter((d) => d.cmd_status === 'done');
    const on = ready.filter((d) => !editDisabledDocIds.includes(d.id)).length;
    return `已选 ${on}/${ready.length}`;
  });
  const behaviorSummary = $derived(
    `${editSuggestIgnoreAtPrefix ? '忽略 AT+ · ' : ''}≥${editSuggestMinChars} 字符 · 手册 ${editSuggestMaxManual} / 历史 ${editSuggestMaxHistory}`,
  );
  const historySummary = $derived(`已记录 ${commandIndex.history.length} 条 · 上限 ${editHistoryLimit}`);
  const dataFillOptionsSummary = $derived(
    `已显示 ${DATA_SOURCE_OPTIONS.length - editHiddenDataFillPatterns.length}/${DATA_SOURCE_OPTIONS.length}`,
  );
  const checksumOptionsSummary = $derived(
    `已显示 ${CHECKSUM_OPTIONS.length - editHiddenChecksumAlgorithms.length}/${CHECKSUM_OPTIONS.length}`,
  );

  // 仅记录本次手动展开的手册分组；后续加载的新分组也默认收起，不落盘。
  let expandedGroups = $state<string[]>([]);
  function toggleGroupCollapsed(name: string) {
    expandedGroups = expandedGroups.includes(name)
      ? expandedGroups.filter((n) => n !== name)
      : [...expandedGroups, name];
  }

  /** 分组头勾选框的三态依据:该组里可勾选(cmd_status=done)的有几本、已勾了几本。
   *  提取中/失败的手册本来就点不动,不计入分母。 */
  function groupCheck(docs: ManualDocument[]): { ready: number; checked: number } {
    const ready = docs.filter((d) => d.cmd_status === 'done');
    return { ready: ready.length, checked: ready.filter((d) => !editDisabledDocIds.includes(d.id)).length };
  }

  /** 分组头勾选:全选该组 / 全不选,只动 cmd_status=done 的那些。 */
  function toggleGroup(docs: ManualDocument[], checked: boolean) {
    const ids = docs.filter((d) => d.cmd_status === 'done').map((d) => d.id);
    editDisabledDocIds = checked
      ? editDisabledDocIds.filter((id) => !ids.includes(id))
      : [...new Set([...editDisabledDocIds, ...ids])];
  }

  async function handleClearHistory() {
    try {
      await sendHistoryClear();
      historyCleared = true;
      setTimeout(() => (historyCleared = false), 1500);
    } catch (e) {
      console.error('清空发送历史失败:', e);
    }
  }

  /** 删掉用户自己填的 Key,回到内置值(没内置就是回到未配置)。
   *  与"清空发送历史"一样即时生效:Key 不在设置补丁里,没有"应用"可等。 */
  async function handleClearApiKey() {
    try {
      await kbSetApiKey('');
      editKbApiKey = '';
      showApiKey = false;
      keyCleared = true;
      kbCred = { ...kbCred, user_key: 'unset' };
      setTimeout(() => (keyCleared = false), 1500);
    } catch (e) {
      console.error('清除知识库 Key 失败:', e);
      saveError = `清除 API Key 失败:${e}`;
    }
  }

  /** 地址输入框的占位文字:它永远是空的(已存的值不回填),状态与该填什么样子全靠这里表达。
   *  示例带"例"字是必要的:紧跟在"已内置"后面的一个裸 URL 会被读成"内置的就是这个地址"。 */
  const baseUrlPlaceholder = $derived.by(() => {
    const example = '例 http://127.0.0.1:8200';
    if (storedBase) return `已保存 · ${example}`;
    if (kbCred.builtin_base_url) return `已内置 · ${example}`;
    return example;
  });

  /** Key 输入框的占位文字:它永远是空的(读不回已存的值),状态全靠这里表达 */
  const apiKeyPlaceholder = $derived(
    kbCred.user_key === 'set'
      ? '已保存(填新值可替换)'
      : kbCred.user_key === 'undecryptable'
        ? '请重新填写'
        : kbCred.builtin_api_key
          ? '已内置(留空即用)'
          : 'kb_…',
  );

  /** "上次更新 09-03 10:22" 用的短时间;解析不了就原样显示 */
  function formatFetchedAt(iso: string | null): string {
    if (!iso) return '';
    const d = new Date(iso);
    if (isNaN(d.getTime())) return iso;
    const p = (n: number) => String(n).padStart(2, '0');
    return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
  }

  async function handleMinimize() {
    await appWindow.minimize();
  }

  async function handleToggleMaximize() {
    await appWindow.toggleMaximize();
  }

  async function handleCancel() {
    if (saving) return; // 保存尚未结束时不允许关闭，避免误以为取消了写入。
    // 取消：恢复打开前的主题与字体（撤销预览，含自定义色板改动）
    applyTheme(theme.value, customTheme.value);
    applyLogFont(logFontSize.value, logLineHeight.value, logFontLatin.value, logFontCJK.value);
    logDirLabelStyle.value = origDirLabel;
    logFontLatin.value = origFontLatin;
    logFontCJK.value = origFontCJK;
    textEncoding.value = origTextEncoding;
    if (standalone) {
      await emit('settings-preview', null);
    }
    await closeWindow();
  }
</script>

<svelte:window on:keydown={(e) => {
  // Esc 关闭设置弹窗（弹窗不再支持点遮罩关闭）
  if (e.key === 'Escape' && (open || openingError)) handleCancel();
}} />

{#if openingError}
  <div bind:this={diagnosticRoot} data-diagnostic-control="settings-error-page" class="h-screen flex flex-col" style="background: var(--background); color: var(--foreground);">
    <div data-tauri-drag-region class="h-8 px-3 flex items-center border-b border-[var(--border)]">设置</div>
    <div class="flex-1 flex flex-col items-center justify-center gap-4 p-6">
      <p role="alert" class="text-[13px] break-all">{openingError}</p>
      <div class="flex gap-2">
        <button class="btn btn-primary" onclick={retryOpen}>重试</button>
        <button class="btn btn-ghost" onclick={handleCancel}>关闭</button>
      </div>
    </div>
  </div>
{:else if loading}
  <div bind:this={diagnosticRoot} data-diagnostic-control="settings-loading-page" class="h-screen flex flex-col" style="background: var(--background); color: var(--foreground);">
    <div data-tauri-drag-region class="h-8 px-3 flex items-center border-b border-[var(--border)]">设置</div>
    <div class="flex-1 flex flex-col items-center justify-center gap-4 p-6">
      <div role="status" class="flex items-center gap-2 text-[13px]"><Loader2 size={16} class="animate-spin" />正在读取设置…</div>
      <button class="btn btn-ghost" onclick={handleCancel}>关闭</button>
    </div>
  </div>
{:else if open}
  <div
    bind:this={diagnosticRoot}
    data-diagnostic-control="settings-page"
    class={standalone ? 'settings-window flex h-screen w-screen overflow-hidden' : 'settings-window fixed inset-0 z-[100] flex items-center justify-center'}
    style={standalone ? 'background: var(--background);' : 'background: var(--overlay-mask);'}
  >
    <div
      data-diagnostic-region="settings"
      class={standalone ? 'h-full w-full border flex flex-col' : 'rounded-lg shadow-xl w-[600px] border flex flex-col'}
      style="background: var(--background-elevated); border-color: var(--border);"
      onclick={(e) => e.stopPropagation()}
    >
      <!-- 标题 + 关闭按钮 -->
      <div class="flex items-center h-8 shrink-0 border-b border-[var(--border)]">
        {#if standalone}
          <div data-tauri-drag-region class="flex h-full flex-1 items-center px-3 text-[13px] font-medium text-[var(--muted-foreground)] select-none">设置</div>
          <button class="flex h-full w-10 items-center justify-center text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] cursor-pointer" onclick={handleMinimize} title="最小化">−</button>
          <button class="flex h-full w-10 items-center justify-center text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] cursor-pointer" onclick={handleToggleMaximize} title="最大化/还原">
            <svg width="11" height="11" viewBox="0 0 12 12" fill="none"><rect x="1.5" y="1.5" width="9" height="9" stroke="currentColor" stroke-width="1" fill="none" rx="1" /></svg>
          </button>
          <button class="flex h-full w-10 items-center justify-center text-[var(--muted-foreground)] hover:bg-[var(--error)] hover:text-white cursor-pointer" onclick={handleCancel} title="关闭 (Esc)"><X size={14} /></button>
        {:else}
          <div class="flex-1 px-5 text-[15px] font-semibold text-[var(--foreground)]">设置</div>
          <button
            class="flex items-center justify-center w-6 h-6 mr-3 rounded text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)] cursor-pointer transition-colors"
            onclick={handleCancel}
            title="关闭 (Esc)"
          ><X size={15} /></button>
        {/if}
      </div>

      <!-- 左右分栏：左导航 + 右内容（固定高度，内容多时右栏独立滚动） -->
      <div class={standalone ? 'flex flex-1 min-h-0' : 'flex'} style={standalone ? undefined : 'height: 400px;'}>
        <!-- 左侧导航:窄一些、行高一些。五个一级项在 500 高的窗口里仍占不满侧栏,
             所以把高度给足,点击区域更大,视觉也不至于挤在顶部 -->
        <nav class="w-[96px] flex-shrink-0 border-r border-[var(--border)] py-2">
          {#each sections as s}
            <button
              data-diagnostic-action={`settings-${s.key}`}
              class="block w-full text-center px-2 py-3.5 text-[13px] transition-colors {activeSection === s.key
                ? 'bg-[var(--overlay-hover)] text-[var(--primary)] font-medium border-l-2 border-[var(--primary)]'
                : 'text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)] border-l-2 border-transparent'}"
              onclick={() => {
                activeSection = s.key;
                // 点左侧导航一律回到该页的顶层:扩展页停在上次进过的子页(指令联想/MCP…)时,
                // 再点"扩展"应该回到模块列表,而不是原地不动
                extModule = null;
              }}
            >{s.label}</button>
          {/each}
        </nav>

        <!-- 右侧内容区（独立滚动） -->
        <div class="flex-1 overflow-y-auto px-6 py-5 [scrollbar-gutter:stable]">
          {#if activeSection === 'about'}
            <div class="mx-auto flex w-full max-w-[520px] flex-col gap-3" data-about-page>
              <header class="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 px-1 pb-1">
                <div class="flex items-center gap-3">
                  <img src={appIcon} alt="" class="h-10 w-10 shrink-0 rounded-lg" />
                  <div>
                    <h1 class="text-[16px] font-semibold leading-5">NeoSerial</h1>
                    <p class="mt-0.5 text-xs text-[var(--muted-foreground)]">当前使用经典版 Tauri</p>
                  </div>
                </div>
                <button
                  class="flex items-center gap-1.5 rounded px-2 py-1.5 text-xs text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)]"
                  onclick={() => openUrl('https://github.com/Alzeros/NeoSerial')}
                  title="在浏览器打开 GitHub 源码"
                >
                  <Github size={13} />
                  GitHub 源码
                </button>
              </header>
              <InterfaceSwitch dirty={saving || hasUnsavedChanges} />
              <UpdaterCard version={version.value} bind:sourceUrl={editUpdateSourceUrl} />
              <FrontendDiagnostics />
            </div>
          {:else if activeSection === 'general'}
            <!-- 两组:串口与发送 / 应用。日志相关的设置已独立成一级页。
                 组名在框外,框里一行一节,默认全收起,收起的行右侧显示当前值。
                 680×500 下全收起约 220px,内容区可用约 375px,一屏放得下。 -->
            <div>
              <SettingsGroup label="串口与发送">
              <Collapsible title="预设波特率" help="添加后可在连接栏波特率下拉中选择。内置三项不可删除。" summary={baudSummary} bind:open={openBaud}>

                <div class="flex flex-wrap gap-2 mb-3 min-h-[28px]">
                  {#each editBaudRates as b}
                    <span
                      class="inline-flex items-center gap-1 rounded-md border px-2 py-1 text-[13px]"
                      style="border-color: var(--border); background: var(--border-subtle); color: var(--foreground);"
                    >
                      {b}
                      <!-- 内置项直接不给 × :原先渲染成 30% 透明的禁用叉,看着像坏了还引人去点 -->
                      {#if !isDefault(b)}
                        <button
                          class="leading-none text-[var(--muted-foreground)] hover:text-[var(--error)] cursor-pointer"
                          title="移除"
                          onclick={() => removeBaud(b)}
                        >×</button>
                      {/if}
                    </span>
                  {:else}
                    <span class="text-[12px] text-[var(--muted-foreground)] italic">暂无预设</span>
                  {/each}
                </div>

                <div class="flex items-center gap-2">
                  <input
                    bind:this={baudInputEl}
                    type="number"
                    class="flex-1 min-w-0 rounded border border-[var(--border)] bg-[var(--background-input)] px-2 py-1.5 text-[13px] focus-visible:outline-none focus-visible:border-[var(--primary)]"
                    bind:value={newBaud}
                    placeholder="输入波特率，如 4800"
                    onkeydown={(e) => { if (e.key === 'Enter') addBaud(); }}
                  />
                  <button class="btn btn-secondary shrink-0 whitespace-nowrap" style="padding: 6px 14px;" onclick={addBaud}>添加</button>
                </div>
              </Collapsible>
              <!-- 独立成节而不是并进日志页:日志页全是显示/留存层的事,
                   这里改的是真正发到线上的字节,混进去容易被误以为也只影响显示。 -->
              <Collapsible title="发送处理" summary={sendSummary} bind:open={openSend}>
                <!-- 常驻只留开关;完整规则和当前效果都在感叹号里(随开关状态切换),
                     与「后台与退出」的托盘常驻同一处理 -->
                <div class="flex items-center gap-1">
                  <label class="switch switch-row">
                    <input type="checkbox" bind:checked={editSendHalfwidthPunct} />
                    <span class="switch-track"></span>
                    <span class="switch-label">中文标点转半角</span>
                  </label>
                  <SettingsHelp icon="alert" label="中文标点转半角" text={sendPunctHelp} />
                </div>
              </Collapsible>
              </SettingsGroup>
              <SettingsGroup label="应用">
              <Collapsible title="主界面功能区" summary={mainPanelsSummary} bind:open={openMainPanels}>
                <div class="flex items-center gap-1">
                  <label class="switch switch-row">
                    <input data-settings-show-log-tools type="checkbox" bind:checked={editShowLogTools} />
                    <span class="switch-track"></span>
                    <span class="switch-label">显示日志筛选工具</span>
                  </label>
                  <SettingsHelp label="日志筛选工具" text="关闭后隐藏整个筛选工具区和标题栏，释放日志显示空间，同时清除筛选条件并退出记录选择。不影响日志接收、搜索、暂停或跟随。" />
                </div>
                <div class="flex items-center gap-1 mt-2">
                  <label class="switch switch-row">
                    <input data-settings-show-file-log-panel type="checkbox" bind:checked={editShowFileLogPanel} />
                    <span class="switch-track"></span>
                    <span class="switch-label">显示文件发送 / 日志保存区</span>
                  </label>
                  <SettingsHelp label="文件发送 / 日志保存区" text="关闭后隐藏整个文件发送、日志保存区域及折叠标题栏。仅控制界面显示，不会停止已开始的文件发送或日志存盘，也不影响 MCP 对应功能；需要操作时可重新开启。" />
                </div>
              </Collapsible>
              <Collapsible title="后台与退出" summary={appSummary} bind:open={openApp}>
                <!-- 开关用 switch-row(标签在左、开关贴右),与扩展三个子页一致。
                     完整后果都在感叹号里(随开关状态切换),底下不再重复一行说明 -->
                <div class="flex items-center gap-1">
                  <label class="switch switch-row">
                    <input type="checkbox" bind:checked={editBackgroundMode} />
                    <span class="switch-track"></span>
                    <span class="switch-label">托盘常驻</span>
                  </label>
                  <SettingsHelp icon="alert" label="托盘常驻" text={editBackgroundMode
                    ? '关窗不断开连接:后台继续收发、存日志、跑序列;关掉所有窗口应用留在托盘,MCP 照常。托盘右键可重开窗口或退出。'
                    : '关窗断开本窗口建立的连接(agent 建立的交还 agent);关掉最后一个窗口即退出应用并停 MCP(agent 仍连着会先确认)。'} />
                </div>

                <!-- 只留一排:标签 + 问号 + 退出按钮;后果说明进问号,不再占第二行。
                     二次确认的提示要即时反馈,所以确认态时才在下面临时显示一行红字。 -->
                <div class="mt-3 pt-3 flex items-center gap-1" style="border-top: 1px solid var(--border-subtle);">
                  <span class="text-[13px] text-[var(--foreground)]">退出 NeoSerial</span>
                  <SettingsHelp icon="alert" label="退出 NeoSerial" text="断开所有连接并停止 MCP(agent 正连着也会断)。需要再点一次确认,3 秒内不点则取消。" />
                  <button
                    class="btn shrink-0 whitespace-nowrap ml-auto {exitArmed ? 'btn-danger-solid' : 'btn-secondary btn-clear-hover'}"
                    style="padding: 2px 10px; font-size: 12px;"
                    onclick={handleExitClick}
                  >{exitArmed ? '确认退出?' : '退出'}</button>
                </div>
                {#if exitArmed}
                  <div class="mt-1 text-[12px] leading-relaxed" style="color: var(--error);">再点一次立即退出;3 秒内不点则取消。</div>
                {/if}
              </Collapsible>

              <!-- 独立目录及跨版本共享目录都由后端解析。 -->
              <Collapsible title="数据目录" summary={dirsSummary} bind:open={openDirs}
                helpIcon="alert"
                help={'共享目录中的 backup 保存迁移备份，conflicts 保存冲突副本。\n经典版可通过 NEOSERIAL_DATA_DIR 或程序旁的 neoserial.portable 更改私有目录。自定义目录需另设 NEOSERIAL_SHARED_DIR 才启用共享。'}>
                {#if dirs}
                  <!-- 路径可复制，打开时只传目录类型。 -->
                  {#snippet dirRow(label: string, what: string, path: string, cache: boolean | 'shared')}
                    <div class="flex items-center gap-3 text-[12px]">
                      <span class="w-8 shrink-0 cursor-help" style="color: var(--muted-foreground);" title={what}>{label}</span>
                      <span class="flex-1 min-w-0 select-text break-all" style="font-family: var(--font-mono);">{path}</span>
                      <button
                        type="button"
                        class="btn btn-secondary shrink-0"
                        style="padding: 2px 10px; font-size: 12px; color: var(--primary);"
                        title="在资源管理器里打开"
                        onclick={() => openDataDir(cache).catch((e) => console.error('打开目录失败:', e))}
                      >打开</button>
                    </div>
                  {/snippet}
                  {@render dirRow('配置', '当前版本的设置和旧数据', dirs.config, false)}
                  {#if dirs.shared}
                    <div class="mt-1.5">
                      {@render dirRow('共享', '指令、模板、历史、通用偏好和加密凭据。backup 保存迁移备份，conflicts 保存冲突副本。', dirs.shared, 'shared')}
                    </div>
                  {/if}
                  <div class="mt-1.5">
                    {@render dirRow('缓存', '指令库缓存、默认日志目录', dirs.local, true)}
                  </div>
                {:else}
                  <div class="text-[12px]" style="color: var(--muted-foreground);">读取中…</div>
                {/if}
              </Collapsible>
              </SettingsGroup>
            </div>
          {:else if activeSection === 'logs'}
            <!-- 日志:一级模块。主窗口有日志工具栏、筛选与存盘,MCP 也有独立日志 tab,
                 编码、留存、关键词与显示格式都属于日志,不再拆在通用与外观两页。 -->
            <div>
              <SettingsGroup label="内容">
              <Collapsible title="编码与跟随" summary={logEncodingSummary} bind:open={openLogEncoding}>
                <div class="flex items-center gap-3">
                  <span class="flex items-center gap-1 shrink-0 text-[13px] text-[var(--foreground)]">文本编码<SettingsHelp label="文本编码" text="HEX显示关闭时的文本模式解码方式。" /></span>
                  <div class="flex gap-2">
                    {#each [
                      { v: 'ascii', l: 'ASCII' },
                      { v: 'utf8', l: 'UTF-8' },
                      { v: 'gbk', l: 'GBK' },
                    ] as enc}
                      <button
                        class="px-3 py-1 rounded-md border text-[13px] transition-colors {editTextEncoding === enc.v
                          ? 'border-[var(--primary)] bg-[var(--primary)] text-[var(--primary-foreground)]'
                          : 'border-[var(--border)] text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] cursor-pointer'}"
                        onclick={() => selectTextEncoding(enc.v as 'ascii' | 'utf8' | 'gbk')}
                      >{enc.l}</button>
                    {/each}
                  </div>
                </div>
                <div class="flex items-center gap-1 mt-3">
                  <label class="switch switch-row">
                    <input data-settings-pause-follow-on-scroll type="checkbox" bind:checked={editPauseFollowOnScroll} />
                    <span class="switch-track"></span>
                    <span class="switch-label">上滚时暂停跟随</span>
                  </label>
                  <SettingsHelp label="上滚时暂停跟随" text="开启后，上滚会停止跟随，需手动恢复。关闭时，新日志仍自动滚到底部。不影响暂停显示。" />
                </div>
              </Collapsible>
              <Collapsible title="缓存上限" help="按原始数据字节计量，实际内存占用会更高；单条内容超过大小上限时会显示省略提示；文件存盘不受此限。" summary={logBufferSummary} bind:open={openLogBuffer}>
                <div class="flex items-center gap-3 mb-4">
                  <span class="w-16 text-[13px] text-[var(--foreground)]">保留行数</span>
                  <input
                    type="range"
                    aria-label="日志保留行数"
                    min={MIN_LOG_LINES}
                    max={MAX_LOG_LINES_LIMIT}
                    step="1000"
                    class="flex-1 accent-[var(--primary)]"
                    value={editRingBuffer}
                    oninput={(e) => (editRingBuffer = Number((e.target as HTMLInputElement).value))}
                  />
                  <span class="w-16 text-right text-[13px] text-[var(--muted-foreground)] tnum">{editRingBuffer.toLocaleString()}</span>
                </div>
                <div class="flex items-center gap-3">
                  <span class="w-16 text-[13px] text-[var(--foreground)]">数据大小</span>
                  <input
                    type="range"
                    aria-label="日志缓存数据大小"
                    min={MIN_LOG_BYTES / LOG_MIB}
                    max={MAX_LOG_BYTES_LIMIT / LOG_MIB}
                    step="1"
                    class="flex-1 accent-[var(--primary)]"
                    value={editLogBufferBytes / LOG_MIB}
                    oninput={(e) => (editLogBufferBytes = Number((e.target as HTMLInputElement).value) * LOG_MIB)}
                  />
                  <span class="w-16 text-right text-[13px] text-[var(--muted-foreground)] tnum">{editLogBufferBytes / LOG_MIB} MiB</span>
                </div>
                <div class="text-[12px] text-[var(--muted-foreground)] mt-2">达到任一上限就从最旧记录淘汰，调小立即生效。</div>
              </Collapsible>
              <!-- 错误关键词:Rx 行命中即标红。以前只能手改 settings.json -->
              <Collapsible title="错误关键词" help="接收行含其中任一词就整行标红(大小写无关,自己发的内容不参与)。改完即时生效,不必重连。" summary={errorKeywordsSummary} bind:open={openErrorKeywords}>
                <div class="flex flex-wrap gap-2 mb-3 min-h-[28px]">
                  {#each editErrorKeywords as k (k)}
                    <span
                      class="inline-flex items-center gap-1 rounded-md border px-2 py-1 text-[13px]"
                      style="border-color: var(--border); background: var(--border-subtle); color: var(--foreground);"
                    >
                      {k}
                      <button
                        class="leading-none text-[var(--muted-foreground)] hover:text-[var(--error)] cursor-pointer"
                        title="移除"
                        onclick={() => removeKeyword(k)}
                      >×</button>
                    </span>
                  {:else}
                    <span class="text-[12px] text-[var(--muted-foreground)] italic">暂无关键词(不标红任何行)</span>
                  {/each}
                </div>

                <div class="flex items-center gap-2">
                  <input
                    type="text"
                    class="flex-1 min-w-0 rounded border border-[var(--border)] bg-[var(--background-input)] px-2 py-1.5 text-[13px] focus-visible:outline-none focus-visible:border-[var(--primary)]"
                    bind:value={newKeyword}
                    placeholder="输入关键词,如 +CME ERROR"
                    spellcheck="false"
                    onkeydown={(e) => { if (e.key === 'Enter') addKeyword(); }}
                  />
                  <button class="btn btn-secondary shrink-0 whitespace-nowrap" style="padding: 6px 14px;" onclick={addKeyword}>添加</button>
                </div>
              </Collapsible>
              </SettingsGroup>
            </div>
            <!-- 日志显示:只管日志长什么样,改动即时预览到主窗口;「取消」靠
                 origFontLatin / origFontCJK / origDirLabel 回滚。内容不多,不折叠 -->
            <SettingsGroup label="显示" help="英文字体用于 ASCII/HEX 对齐（等宽），中文字体渲染中文内容，两者自动拼成回退栈，即时预览。" variant="padded">
              <!-- 两行共用一个网格:标签列取「英文字体」与「字号 13px」中较宽的那个,
                   下拉框和滑杆都从同一列开始、同为 130px,上下严格对齐。
                   中间那列用 1fr 吸收剩余宽度,把第二组推到右内边距处。
                   左右各留 8px 内缩:文字的字形边缘比下方的预览框更靠里一点,
                   视觉上才不会显得贴着框边(下方是面、这里是字,同样边距字看着更挤)。 -->
              <div class="grid items-center gap-x-2 gap-y-3 mb-4 px-2" style="grid-template-columns: 64px 130px 1fr max-content 130px;">
                <span class="text-[13px] text-[var(--foreground)]">英文字体</span>
                <select
                  class="w-[130px] text-center [text-align-last:center] pl-2"
                  value={editFontLatin}
                  onchange={(e) => selectFontLatin((e.target as HTMLSelectElement).value)}
                >
                  {#each logFontLatinPresets as p}
                    <option value={p.value}>{p.label}</option>
                  {/each}
                </select>
                <span></span>
                <span class="text-[13px] text-[var(--foreground)]">中文字体</span>
                <select
                  class="w-[130px] text-center [text-align-last:center] pl-2"
                  value={editFontCJK}
                  onchange={(e) => selectFontCJK((e.target as HTMLSelectElement).value)}
                >
                  {#each logFontCJKPresets as p}
                    <option value={p.value}>{p.label}</option>
                  {/each}
                </select>

                <span class="flex items-center gap-1 whitespace-nowrap text-[13px] text-[var(--foreground)]">字号<span class="text-[var(--muted-foreground)] tnum">{editFontSize}px</span></span>
                <input
                  type="range" min="10" max="22" step="1"
                  class="w-[130px] accent-[var(--primary)]"
                  value={editFontSize}
                  oninput={(e) => changeFontSize(Number((e.target as HTMLInputElement).value))}
                />
                <span></span>
                <span class="flex items-center gap-1 whitespace-nowrap text-[13px] text-[var(--foreground)]">行高<span class="text-[var(--muted-foreground)] tnum">{editLineHeight.toFixed(1)}</span></span>
                <input
                  type="range" min="1.0" max="3.0" step="0.1"
                  class="w-[130px] accent-[var(--primary)]"
                  value={editLineHeight}
                  oninput={(e) => changeLineHeight(Number((e.target as HTMLInputElement).value))}
                />
              </div>

              <!-- 方向标签:标签列宽与上面网格一致(64px + 8px 间距),
                   Tx / Rx 按钮与上方的下拉框、滑杆左边缘对齐 -->
              <div class="flex items-center gap-2 mb-4 px-2">
                <span class="w-16 shrink-0 text-[13px] text-[var(--foreground)]">方向标签</span>
                <div class="flex gap-2">
                  <button
                    class="px-3 py-1 rounded-md border text-[13px] transition-colors {editDirLabel === 'short'
                      ? 'border-[var(--primary)] bg-[var(--primary)] text-[var(--primary-foreground)]'
                      : 'border-[var(--border)] text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] cursor-pointer'}"
                    onclick={() => changeDirLabel('short')}
                  >Tx / Rx</button>
                  <button
                    class="px-3 py-1 rounded-md border text-[13px] transition-colors {editDirLabel === 'full'
                      ? 'border-[var(--primary)] bg-[var(--primary)] text-[var(--primary-foreground)]'
                      : 'border-[var(--border)] text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] cursor-pointer'}"
                    onclick={() => changeDirLabel('full')}
                  >发送 / 接收</button>
                </div>
              </div>

              <!-- 预览:按主窗口日志区的实际排版还原——方向徽章(dir-badge,按 tx/rx 着色)
                   + 等宽时间戳 + 右侧竖线分隔 + 正文;字体/字号/行高实时联动。 -->
              <div class="mt-4 p-3 rounded border" style="border-color: var(--border); background: var(--background-data);">
                <div style="font-family: var(--log-font-family); font-size: {editFontSize}px; line-height: {editLineHeight};">
                  {#each [
                    { dir: 'tx', ts: '10:39:47.362', text: 'AT' },
                    { dir: 'rx', ts: '10:39:47.484', text: 'OK' },
                    { dir: 'tx', ts: '10:39:47.545', text: 'AT+CSQ' },
                    { dir: 'rx', ts: '10:39:47.612', text: '模块就绪' },
                  ] as sample (sample.ts)}
                    <div class="flex px-1 py-px">
                      <div class="flex items-baseline gap-2 shrink-0 pr-2 mr-2 border-r border-[var(--border)]">
                        <span class="dir-badge" data-dir={sample.dir}>{editDirLabel === 'full' ? (sample.dir === 'tx' ? '发送' : '接收') : (sample.dir === 'tx' ? 'Tx' : 'Rx')}</span>
                        <span class="tabular-nums" style="color: var(--muted-foreground);">{sample.ts}</span>
                      </div>
                      <span class="break-all whitespace-pre-wrap">{sample.text}</span>
                    </div>
                  {/each}
                </div>
              </div>
            </SettingsGroup>
          {:else if activeSection === 'appearance'}
            <!-- 外观：只有主题。主题卡片自带边框,这一组只有组名不画框(bare)。
                 三列紧凑行卡:色块 32px、名称与色值两行,卡片高度和其它设置的
                 行高接近,不再是一块块大色板;选中自定义时「编辑配色」补第 6 格。 -->
            <SettingsGroup label="主题" help="选择应用的整体配色方案，点击即时预览。" variant="bare">
            <div class="grid grid-cols-3 gap-3">
              {#each themeMeta as t}
                <button
                  class="flex items-center gap-2.5 rounded-lg border-2 px-2.5 py-2 text-left transition-all cursor-pointer {editTheme === t.key
                    ? 'border-[var(--primary)]'
                    : 'border-[var(--border)] hover:border-[var(--border-strong)]'}"
                  onclick={() => selectTheme(t.key)}
                >
                  <!-- 预览色块：背景色 + 强调色圆点;浅色主题与页面同底,靠边框区分 -->
                  <div class="relative h-8 w-8 shrink-0 rounded-md border" style="background: {t.bg}; border-color: var(--border);">
                    <div class="absolute bottom-0.5 right-0.5 h-2 w-2 rounded-full" style="background: {t.accent};"></div>
                  </div>
                  <div class="flex min-w-0 flex-col">
                    <span class="truncate text-[13px] font-medium text-[var(--foreground)]">{t.label}</span>
                    <span class="text-[11px] text-[var(--muted-foreground)]">{t.accent}</span>
                  </div>
                </button>
              {/each}
              <!-- 自定义主题卡片：预览色块跟随当前编辑中的色板 -->
              <button
                class="flex items-center gap-2.5 rounded-lg border-2 px-2.5 py-2 text-left transition-all cursor-pointer {editTheme === 'custom'
                  ? 'border-[var(--primary)]'
                  : 'border-[var(--border)] hover:border-[var(--border-strong)]'}"
                onclick={() => selectTheme('custom')}
              >
                <div class="relative h-8 w-8 shrink-0 rounded-md border" style="background: {editCustom['background']}; border-color: var(--border);">
                  <div class="absolute bottom-0.5 right-0.5 h-2 w-2 rounded-full" style="background: {editCustom['primary']};"></div>
                </div>
                <div class="flex min-w-0 flex-col">
                  <span class="truncate text-[13px] font-medium text-[var(--foreground)]">自定义</span>
                  <span class="text-[11px] text-[var(--muted-foreground)]">自己调配色板</span>
                </div>
              </button>
              <!-- 选中自定义时：第 6 格放编辑器入口,与主题卡片同高 -->
              {#if editTheme === 'custom'}
                <div class="flex items-center gap-2 rounded-lg border-2 border-dashed px-2.5 py-2" style="border-color: var(--border);">
                  <span class="flex-1 text-[13px] font-medium text-[var(--foreground)]">编辑配色</span>
                  <button class="btn btn-primary shrink-0" style="padding: 2px 10px; font-size: 12px; white-space: nowrap;" disabled={saving} onclick={openThemeEditorWindow}>
                    打开 →
                  </button>
                </div>
              {/if}
            </div>
            </SettingsGroup>
          {:else if activeSection === 'extensions'}
            {#if extModule === null}
              <!-- 文件夹视图:四个模块。启用开关放在这一层,点开只改具体设置 -->
              <div class="text-[12px] text-[var(--muted-foreground)] mb-4 leading-relaxed">
                扩展功能按模块独立管理。右侧开关直接启用或停用;点开进入各自设置。
              </div>
              <button
                class="flex items-center w-full text-left px-3 py-3 rounded-[var(--radius)] transition-colors hover:bg-[var(--overlay-hover)] mb-2"
                style="border: 1px solid var(--border);"
                onclick={() => (extModule = 'quick')}
              >
                <span class="text-[14px] font-medium text-[var(--foreground)]">快捷指令</span>
                <span class="ml-2 text-[12px]" style="color: var(--primary);">常驻</span>
                <span class="ml-auto text-[var(--muted-foreground)]">›</span>
              </button>
              <div class="flex items-center gap-2 px-3 py-3 rounded-[var(--radius)] transition-colors hover:bg-[var(--overlay-hover)] mb-2" style="border: 1px solid var(--border);">
                <button class="flex flex-1 min-w-0 items-center text-left" onclick={() => (extModule = 'data')}>
                  <span class="text-[14px] font-medium text-[var(--foreground)]">数据处理</span>
                </button>
                <label class="switch shrink-0" title={editShowDataTab ? '关闭数据处理' : '启用数据处理'}>
                  <input type="checkbox" aria-label="启用数据处理" bind:checked={editShowDataTab} />
                  <span class="switch-track"></span>
                </label>
                <button class="shrink-0 px-1 text-[var(--muted-foreground)] hover:text-[var(--foreground)]" aria-label="进入数据处理设置" onclick={() => (extModule = 'data')}>›</button>
              </div>
              <div class="flex items-center gap-2 px-3 py-3 rounded-[var(--radius)] transition-colors hover:bg-[var(--overlay-hover)] mb-2" style="border: 1px solid var(--border);">
                <button class="flex flex-1 min-w-0 items-center text-left" onclick={() => (extModule = 'suggest')}>
                  <span class="text-[14px] font-medium text-[var(--foreground)]">指令联想</span>
                </button>
                <label class="switch shrink-0" title={editSuggestEnabled ? '关闭输入联想' : '启用输入联想'}>
                  <input type="checkbox" aria-label="启用输入联想" bind:checked={editSuggestEnabled} />
                  <span class="switch-track"></span>
                </label>
                <button class="shrink-0 px-1 text-[var(--muted-foreground)] hover:text-[var(--foreground)]" aria-label="进入指令联想设置" onclick={() => (extModule = 'suggest')}>›</button>
              </div>
              <div class="flex items-center gap-2 px-3 py-3 rounded-[var(--radius)] transition-colors hover:bg-[var(--overlay-hover)]" style="border: 1px solid var(--border);">
                <button class="flex flex-1 min-w-0 items-center text-left" onclick={() => (extModule = 'mcp')}>
                  <span class="text-[14px] font-medium text-[var(--foreground)]">MCP 服务</span>
                </button>
                <label class="switch shrink-0" title="随应用启动 MCP。当前服务可在详情页单独启停。">
                  <input type="checkbox" aria-label="随应用启动 MCP 服务" bind:checked={editMcpAutoStart} />
                  <span class="switch-track"></span>
                </label>
                <button class="shrink-0 px-1 text-[var(--muted-foreground)] hover:text-[var(--foreground)]" aria-label="进入 MCP 服务设置" onclick={() => (extModule = 'mcp')}>›</button>
              </div>
            {:else if extModule === 'quick'}
              <!-- 快捷指令子页:常驻开启(无总开关),只有一组密度设置。
                   与指令联想页同一套页头(标题行 + 一行说明 + 分隔线收口),但项目少,不套折叠。 -->
              <button class="flex items-center gap-1 text-[13px] text-[var(--muted-foreground)] hover:text-[var(--foreground)] mb-3" onclick={() => (extModule = null)}>
                <span>‹</span><span>返回扩展</span>
              </button>
              <div class="flex items-center gap-3 mb-1">
                <div class="flex items-center gap-1 text-[15px] font-semibold text-[var(--foreground)]">快捷指令<SettingsHelp label="快捷指令" text="调整快捷指令编辑区的字号、输入框高度、行间距与字体。" /></div>
                <!-- 这一页没有开关(常驻开启),用一枚标记占住右侧那列,与另两页的总开关同位置 -->
                <span class="ml-auto text-[12px]" style="color: var(--primary);">常驻开启</span>
              </div>

              <!-- 四项密度设置和预览放进同一个框;框本身就把页头隔开了,不再画顶线 -->
              <SettingsGroup label="编辑区" variant="padded">
              <div class="flex items-center gap-3 mb-4">
                <span class="w-20 text-[13px] text-[var(--foreground)] shrink-0">字号</span>
                <input
                  type="range" min="11" max="18" step="1"
                  class="flex-1 accent-[var(--primary)]"
                  value={editQcFontSize}
                  oninput={(e) => (editQcFontSize = Number((e.target as HTMLInputElement).value))}
                />
                <span class="w-12 text-center text-[13px] text-[var(--muted-foreground)]">{editQcFontSize}px</span>
              </div>
              <div class="flex items-center gap-3 mb-4">
                <span class="w-20 text-[13px] text-[var(--foreground)] shrink-0">输入框高度</span>
                <input
                  type="range" min="22" max="40" step="1"
                  class="flex-1 accent-[var(--primary)]"
                  value={editQcInputHeight}
                  oninput={(e) => (editQcInputHeight = Number((e.target as HTMLInputElement).value))}
                />
                <span class="w-12 text-center text-[13px] text-[var(--muted-foreground)]">{editQcInputHeight}px</span>
              </div>
              <div class="flex items-center gap-3 mb-4">
                <span class="w-20 text-[13px] text-[var(--foreground)] shrink-0">行间距</span>
                <input
                  type="range" min="0" max="10" step="1"
                  class="flex-1 accent-[var(--primary)]"
                  value={editQcRowGap}
                  oninput={(e) => (editQcRowGap = Number((e.target as HTMLInputElement).value))}
                />
                <span class="w-12 text-center text-[13px] text-[var(--muted-foreground)]">{editQcRowGap}px</span>
              </div>
              <div class="flex items-center gap-3 mb-4">
                <span class="w-20 text-[13px] text-[var(--foreground)] shrink-0">字体</span>
                <select
                  class="flex-1 min-w-0"
                  value={editQcFontFamily}
                  onchange={(e) => (editQcFontFamily = (e.target as HTMLSelectElement).value)}
                >
                  {#each logFontLatinPresets as p}
                    <option value={p.value}>{p.label}</option>
                  {/each}
                </select>
              </div>

              <!-- 预览:两行样例,即时反映字号/高度/行间距/字体(只在此页生效,不联动主页) -->
              <div class="pt-3" style="border-top: 1px solid var(--border);">
                <div class="text-[12px] text-[var(--muted-foreground)] mb-2">预览</div>
                <div style="font-size: {editQcFontSize}px;{editQcFontFamily !== 'default' ? ` font-family: ${editQcFontFamily};` : ''}">
                  {#each ['AT+CSQ?', 'AT+CGDCONT?'] as sample}
                    <div style="padding: {editQcRowGap}px 0;">
                      <div
                        class="rounded border border-[var(--border)] bg-[var(--background-input)] px-2 flex items-center text-[var(--foreground)]"
                        style="height: {editQcInputHeight}px;"
                      >{sample}</div>
                    </div>
                  {/each}
                </div>
              </div>
              </SettingsGroup>
            {:else if extModule === 'data'}
              <button class="flex items-center gap-1 text-[13px] text-[var(--muted-foreground)] hover:text-[var(--foreground)] mb-3" onclick={() => (extModule = null)}>
                <span>‹</span><span>返回扩展</span>
              </button>
              <div class="flex items-center gap-3 mb-1">
                <div class="flex items-center gap-1 text-[15px] font-semibold text-[var(--foreground)]">数据处理<SettingsHelp label="数据处理" text="关闭后隐藏数据处理入口，已填写的内容、配置和模板仍会保留。" /></div>
              </div>
                <SettingsGroup label="显示模块" variant="padded">
                  <div class="flex flex-wrap gap-x-4 gap-y-2">
                    {#each DATA_TOOL_OPTIONS as option (option.value)}
                      <label class="flex cursor-pointer items-center gap-2 text-[13px]">
                        <input type="checkbox" class="h-4 w-4 rounded accent-[var(--primary)]"
                          checked={!editHiddenDataTools.includes(option.value)}
                          onchange={(event) => setDataToolVisible(option.value, event.currentTarget.checked)} />
                        <span class="option-label">{option.label}</span>
                      </label>
                    {/each}
                  </div>
                </SettingsGroup>
                <SettingsGroup label="帧构造器选项">
                  <Collapsible title="数据域生成方式" summary={dataFillOptionsSummary} bind:open={openDataFillOptions}>
                    <div class="grid grid-cols-2 gap-x-3 gap-y-2">
                      {#each DATA_SOURCE_OPTIONS as option (option.value)}
                        {@const fixed = option.value === 'content'}
                        <label class="flex items-center gap-2 text-[13px] {fixed ? 'text-[var(--muted-foreground)]' : 'text-[var(--foreground)] cursor-pointer'}" title={fixed ? '手动输入固定保留' : undefined}>
                          <input
                            type="checkbox"
                            class="h-4 w-4 rounded accent-[var(--primary)]"
                            checked={fixed || !editHiddenDataFillPatterns.includes(option.value)}
                            disabled={fixed}
                            onchange={(e) => setDataFillPatternVisible(option.value, (e.target as HTMLInputElement).checked)}
                          />
                          <span class="option-label">{option.label}{#if fixed}<span class="ml-1 text-[11px]">固定</span>{/if}</span>
                        </label>
                      {/each}
                    </div>
                  </Collapsible>

                  <Collapsible title="校验算法" summary={checksumOptionsSummary} bind:open={openChecksumOptions}>
                    <div class="grid grid-cols-2 gap-x-3 gap-y-2">
                      {#each CHECKSUM_OPTIONS as option (option.value)}
                        {@const fixed = option.value === 'none'}
                        <label class="flex items-center gap-2 text-[13px] {fixed ? 'text-[var(--muted-foreground)]' : 'text-[var(--foreground)] cursor-pointer'}" title={fixed ? '无校验固定保留' : undefined}>
                          <input
                            type="checkbox"
                            class="h-4 w-4 rounded accent-[var(--primary)]"
                            checked={fixed || !editHiddenChecksumAlgorithms.includes(option.value)}
                            disabled={fixed}
                            onchange={(e) => setChecksumAlgorithmVisible(option.value, (e.target as HTMLInputElement).checked)}
                          />
                          <span class="option-label">{option.label}{#if fixed}<span class="ml-1 text-[11px]">固定</span>{/if}</span>
                        </label>
                      {/each}
                    </div>
                  </Collapsible>
                </SettingsGroup>
                <SettingsGroup label="编解码选项">
                  <Collapsible title="默认参数" help="首次使用时生效；已有草稿可在工具中点击“使用默认编码”。" summary={codecEncodingLabel(editCodecDefaultEncoding)} bind:open={openCodecDefaults}>
                    <div class="flex items-center gap-3 text-[13px]">
                      <label for="settings-codec-encoding" class="w-24 shrink-0">默认文本编码</label>
                      <select id="settings-codec-encoding" class="min-w-0 flex-1" bind:value={editCodecDefaultEncoding}>
                        {#each CODEC_ENCODINGS as option}<option value={option.value}>{option.label}</option>{/each}
                      </select>
                    </div>
                  </Collapsible>
                  <Collapsible title="处理方式" summary={codecOperationsSummary} bind:open={openCodecOperations}>
                    <div class="grid grid-cols-2 gap-x-3 gap-y-2">
                      {#each CODEC_OPERATIONS as option (option.value)}
                        {@const fixed = isFixedCodecOperation(option.value)}
                        <label class="flex items-center gap-2 text-[13px] {fixed ? 'text-[var(--muted-foreground)]' : 'cursor-pointer'}">
                          <input type="checkbox" class="h-4 w-4 rounded accent-[var(--primary)]"
                            disabled={fixed} checked={fixed || !editHiddenCodecOperations.includes(option.value)}
                            onchange={(event) => setCodecOperationVisible(option.value, event.currentTarget.checked)} />
                          <span class="option-label">{option.label}{#if fixed}<span class="ml-1 text-[11px]">固定</span>{/if}</span>
                        </label>
                      {/each}
                    </div>
                  </Collapsible>
                </SettingsGroup>
                <SettingsGroup label="短信选项">
                  <Collapsible title="默认参数" help="首次使用或点击“恢复默认参数”时采用这些设置，不覆盖正在编辑的内容。" summary={editSmsDefaultSmsc.trim() || '使用模组短信中心'} bind:open={openSmsDefaults}>
                    <div class="space-y-3 text-[13px]">
                      <div>
                        <label for="settings-sms-center" class="mb-1 block">默认短信中心号码</label>
                        <input id="settings-sms-center" class="w-full rounded border border-[var(--border)] bg-[var(--background-input)] px-2 py-1.5 focus-visible:outline-none focus-visible:border-[var(--primary)]"
                          bind:value={editSmsDefaultSmsc} placeholder="留空使用模组设置，例如 +8613800210500" />
                      </div>
                      <div class="flex items-center gap-3">
                        <label for="settings-sms-encoding" class="w-24 shrink-0">默认短信编码</label>
                        <select id="settings-sms-encoding" class="min-w-0 flex-1" bind:value={editSmsDefaultEncoding}>
                          {#each SMS_ENCODING_OPTIONS as option}<option value={option.value}>{option.label}</option>{/each}
                        </select>
                      </div>
                      <div class="flex items-center gap-3">
                        <label for="settings-sms-validity" class="w-24 shrink-0">默认有效期</label>
                        <select id="settings-sms-validity" class="min-w-0 flex-1" bind:value={editSmsDefaultValidity}>
                          {#each SMS_VALIDITY_OPTIONS as option}<option value={option.value}>{option.label}</option>{/each}
                          {#if !SMS_VALIDITY_OPTIONS.some(option => option.value === editSmsDefaultValidity)}<option value={editSmsDefaultValidity}>自定义（{editSmsDefaultValidity}）</option>{/if}
                        </select>
                      </div>
                    </div>
                  </Collapsible>
                </SettingsGroup>
            {:else if extModule === 'suggest'}
              <!-- 指令联想子页:分节折叠(默认只展开一节),按自然流排布,超出由外层内容区滚动 -->
              <div>
                <button class="flex items-center gap-1 text-[13px] text-[var(--muted-foreground)] hover:text-[var(--foreground)] mb-3" onclick={() => (extModule = null)}>
                  <span>‹</span><span>返回扩展</span>
                </button>
                <div class="flex items-center gap-3 mb-1">
                  <div class="flex items-center gap-1 text-[15px] font-semibold text-[var(--foreground)]">指令联想<SettingsHelp label="指令联想" text="输入指令时显示知识库手册和发送历史候选，手册包含语法、参数与示例。" /></div>
                </div>

                  <!-- tab 显隐是"启用"的从属项;启用开关在扩展列表里。
                       和下面的分组一样画框,单独看也是"一个设置项"而不是页面说明文字 -->
                  <div class="mt-3 rounded-[var(--radius)] px-3 py-2" style="border: 1px solid var(--border);">
                    <label class="switch switch-row">
                      <input type="checkbox" bind:checked={editShowSuggestTab} />
                      <span class="switch-track"></span>
                      <span class="switch-label">显示指令查询标签页</span>
                    </label>
                  </div>

                  <!-- 手册行:平铺与分组两种排布共用,故抽成 snippet(同一本手册属多个分组时会渲染多次,
                       勾选绑 doc id 所以联动) -->
                  {#snippet docRow(d: ManualDocument)}
                    {@const ready = d.cmd_status === 'done'}
                    {@const cached = cachedCmdCounts.get(d.id) ?? 0}
                    {@const stale = ready && cached !== d.cmd_count}
                    <!-- 行不能整个是 <label>:点末尾的刷新按钮会被 label 转成"点了 checkbox",
                         连带切换勾选(与 CustomSelect 那处同一个 label 激活行为)。label 只包勾选+标题。 -->
                    <div class="flex items-center gap-2">
                      <label class="flex items-center gap-2 min-w-0 flex-1 select-none {ready ? 'cursor-pointer' : 'opacity-50 cursor-not-allowed'}">
                        <input
                          type="checkbox"
                          class="h-4 w-4 rounded accent-[var(--primary)] shrink-0"
                          disabled={!ready}
                          checked={ready && !editDisabledDocIds.includes(d.id)}
                          onchange={(e) => toggleDoc(d.id, (e.target as HTMLInputElement).checked)}
                        />
                        <span class="text-[13px] text-[var(--foreground)] truncate">{d.title}</span>
                        <!-- 条数显示本地缓存的数;与服务器报的不一致时补出"服务器 N",提示这本该刷新 -->
                        <span class="text-[12px] shrink-0" style="color: {stale ? 'var(--warning)' : 'var(--muted-foreground)'};">
                          {#if ready}
                            ({cached} 条指令{#if stale} · 服务器 {d.cmd_count}{/if})
                          {:else if d.cmd_status === 'running'}提取中{:else if d.cmd_status === 'failed'}提取失败{:else}未提取{/if}
                        </span>
                      </label>
                      <button
                        type="button"
                        class="btn btn-ghost shrink-0"
                        style="padding: 2px 6px;"
                        disabled={!canRefreshIndex || indexRefreshing || indexRefreshingDocId !== null}
                        title={canRefreshIndex ? `只刷新《${d.title}》,其余手册沿用缓存` : '填写地址和 API Key 后可刷新'}
                        onclick={() => handleRefreshDoc(d.id)}
                      >
                        {#if indexRefreshingDocId === d.id}<Loader2 size={13} class="animate-spin" />{:else}<RefreshCw size={13} />{/if}
                      </button>
                    </div>
                  {/snippet}

                  <!-- 两组四节,默认全收起。刷新状态作「知识库」组的描述常驻在组名下:
                       单本刷新的按钮在"参与联想的手册"里,两节都收起时点了刷新也有反馈。
                       不再套外层 div:组要和上面的 tab 开关做兄弟,才有组间距。 -->
                  <SettingsGroup label="知识库">
                    {#snippet description()}
                      <span style="color: {indexRefreshMsg?.kind === 'error' ? 'var(--error)' : indexRefreshMsg?.kind === 'warn' ? 'var(--warning)' : 'var(--muted-foreground)'};">
                        {#if indexRefreshMsg}
                          {indexRefreshMsg.text}
                        {:else if kbCred.user_key === 'undecryptable'}
                          已存的知识库 Key 解不开,请在下面重新填写。
                        {:else if !hasBase || !hasKey}
                          填写地址和 API Key 后可刷新;未配置时联想只用发送历史。
                        {:else if commandIndex.fetchedAt}
                          上次更新 {formatFetchedAt(commandIndex.fetchedAt)} · {commandIndex.documents.filter((d) => d.cmd_status === 'done').length} 本手册 · {commandIndex.commands.length} 条指令
                        {:else}
                          尚未拉取过,点"刷新指令库"。
                        {/if}
                      </span>
                    {/snippet}
                    <Collapsible title="知识库服务器" summary={kbSummary} bind:open={openKb}>
                      <!-- 地址/Key 都留空 = 用内置值。内置值不显示也不下发前端(它就是不该露出来的
                           那两个值),所以占位文字只说"已内置",能不能刷新看 kbCred 给的布尔。 -->
                      <div class="flex items-center gap-3 mb-3">
                        <span class="w-16 text-[13px] text-[var(--foreground)] shrink-0">地址</span>
                        <input
                          type="text"
                          class="flex-1 min-w-0"
                          style="padding: 6px 10px;"
                          bind:value={editKbBaseUrl}
                          placeholder={baseUrlPlaceholder}
                          spellcheck="false"
                        />
                        <!-- 测试连通性:与下方 API Key 行的显示/隐藏按钮同尺寸对齐;探活结果写进状态行 -->
                        <button
                          type="button"
                          class="btn btn-ghost shrink-0"
                          style="padding: 4px 8px;"
                          disabled={!canRefreshIndex || indexTesting}
                          title={canRefreshIndex ? '测试与知识库服务器的连通性' : '填写地址和 API Key 后可测试'}
                          onclick={handleTestConnection}
                        >{#if indexTesting}<Loader2 size={14} class="animate-spin" />{:else}<Plug size={14} />{/if}</button>
                      </div>
                      <div class="flex items-center gap-3 mb-1">
                        <span class="w-16 text-[13px] text-[var(--foreground)] shrink-0">API Key</span>
                        <input
                          type="text"
                          class="flex-1 min-w-0 {showApiKey ? '' : 'masked-input'}"
                          style="padding: 6px 10px;"
                          bind:value={editKbApiKey}
                          placeholder={apiKeyPlaceholder}
                          spellcheck="false"
                          autocomplete="off"
                        />
                        <button type="button" class="btn btn-ghost shrink-0" style="padding: 4px 8px;" title={showApiKey ? '隐藏' : '显示'} onclick={() => (showApiKey = !showApiKey)}>
                          {#if showApiKey}<EyeOff size={14} />{:else}<Eye size={14} />{/if}
                        </button>
                      </div>
                      <!-- Key 存的是 DPAPI 加密的独立文件,读不回来,所以"改"= 输入新值后点应用,
                           "去掉"只能给一个显式按钮。与"清空发送历史"一样即时生效(不等应用)。 -->
                      <div class="flex items-center gap-2 mb-3 text-[12px]" style="color: var(--muted-foreground);">
                        {#if kbCred.user_key === 'undecryptable'}
                          <span style="color: var(--warning);">已存的 Key 解不开(换了 Windows 用户或机器),请重新填写</span>
                        {:else if kbCred.user_key === 'set'}
                          <span>已保存一个 Key(加密存放,不显示);填新值可替换</span>
                        {:else if kbCred.builtin_api_key}
                          <span>使用内置 Key,填了才覆盖</span>
                        {:else}
                          <span>知识库管理员给的 X-API-Key</span>
                        {/if}
                        {#if kbCred.user_key !== 'unset'}
                          <button
                            type="button"
                            class="btn btn-ghost ml-auto shrink-0"
                            style="padding: 2px 8px; font-size: 12px;"
                            title={kbCred.builtin_api_key ? '删掉自己填的 Key,回到内置 Key' : '删掉已保存的 Key'}
                            onclick={handleClearApiKey}
                          >{keyCleared ? '已清除' : '清除'}</button>
                        {/if}
                      </div>
                      <div class="flex items-center gap-3">
                        <label class="flex items-center gap-2 cursor-pointer select-none">
                          <input type="checkbox" class="h-4 w-4 rounded accent-[var(--primary)]" bind:checked={editKbAutoRefresh} />
                          <span class="text-[13px] text-[var(--foreground)]">启动时自动刷新</span>
                        </label>
                        <button
                          class="btn btn-secondary ml-auto"
                          style="padding: 6px 14px;"
                          disabled={!canRefreshIndex}
                          title={canRefreshIndex || indexRefreshing ? '' : '填写地址和 API Key 后可刷新'}
                          onclick={handleRefreshIndex}
                        >{indexRefreshing ? '刷新中…' : '刷新指令库'}</button>
                      </div>
                    </Collapsible>

                    {#if commandIndex.documents.length}
                      <Collapsible title="参与联想的手册" summary={manualSummary} bind:open={openManuals}>
                        <!-- 内联滚动框:手册多到三四十本时不撑开整个设置页,固定高度内滚动 -->
                        <div
                          class="flex flex-col gap-1.5 overflow-y-auto px-1 py-1"
                          style="max-height: 200px; border: 1px solid var(--border); border-radius: var(--radius);"
                        >
                          {#if docGroups}
                            {#each docGroups as g (g.name)}
                              {@const st = groupCheck(g.docs)}
                              {@const collapsed = !expandedGroups.includes(g.name)}
                              <!-- 分组头同样不做成 <label>:点折叠按钮会连带切换该组勾选 -->
                              <div class="flex items-center gap-2">
                                <input
                                  type="checkbox"
                                  class="h-4 w-4 rounded accent-[var(--primary)] shrink-0"
                                  disabled={st.ready === 0}
                                  checked={st.ready > 0 && st.checked === st.ready}
                                  indeterminate={st.checked > 0 && st.checked < st.ready}
                                  title={st.ready === 0 ? '该分组没有已提取的手册' : '全选 / 全不选该分组'}
                                  onchange={(e) => toggleGroup(g.docs, (e.target as HTMLInputElement).checked)}
                                />
                                <button
                                  type="button"
                                  class="flex items-center gap-1 min-w-0 flex-1 text-left"
                                  style="color: var(--muted-foreground);"
                                  title={collapsed ? '展开' : '折叠'}
                                  onclick={() => toggleGroupCollapsed(g.name)}
                                >
                                  {#if collapsed}<ChevronRight size={13} />{:else}<ChevronDown size={13} />{/if}
                                  <span class="text-[13px] font-medium truncate" style="color: var(--foreground);">{g.name}</span>
                                  <span class="text-[12px] shrink-0">
                                    {st.ready === 0 ? '无已提取手册' : `${st.checked}/${st.ready}`}
                                  </span>
                                </button>
                              </div>
                              {#if !collapsed}
                                <!-- 组内手册缩进 + 左侧竖线,与分组头区分 -->
                                <div class="flex flex-col gap-1.5 ml-1.5 pl-2" style="border-left: 1px solid var(--border-subtle);">
                                  {#each g.docs as d (d.id)}
                                    {@render docRow(d)}
                                  {/each}
                                </div>
                              {/if}
                            {/each}
                          {:else}
                            {#each commandIndex.documents as d (d.id)}
                              {@render docRow(d)}
                            {/each}
                          {/if}
                        </div>
                      </Collapsible>
                    {/if}
                  </SettingsGroup>

                  <SettingsGroup label="联想与历史">
                    <Collapsible title="联想行为" help="↑ 进列表并选中最佳候选,继续 ↑ 向上翻;Tab / 有高亮时回车 = 填入,Esc 收起;无高亮时回车照旧发送。" summary={behaviorSummary} bind:open={openBehavior}>
                      <!-- 弹出时机:模组指令几乎全以 AT+ 开头,按输入字符数算门槛时
                           "AT""AT+"就命中整本手册,而它们是打任何指令的必经之路 -->
                      <label class="switch mb-3">
                        <input type="checkbox" bind:checked={editSuggestIgnoreAtPrefix} />
                        <span class="switch-track"></span>
                        <span class="switch-label">算长度时忽略 AT+ 前缀</span>
                      </label>
                      <div class="flex items-center gap-3 mb-2">
                        <span class="w-20 text-[13px] text-[var(--foreground)] shrink-0">最少输入</span>
                        <input
                          type="range" min="1" max="6" step="1"
                          class="flex-1 accent-[var(--primary)]"
                          value={editSuggestMinChars}
                          oninput={(e) => (editSuggestMinChars = Number((e.target as HTMLInputElement).value))}
                        />
                        <span class="w-12 text-center text-[13px] text-[var(--muted-foreground)]">{editSuggestMinChars} 字符</span>
                      </div>
                      <div class="text-[12px] text-[var(--muted-foreground)] mb-4">
                        {#if editSuggestIgnoreAtPrefix}
                          {@const sample = 'AT+' + 'MIPLCREATE'.slice(0, editSuggestMinChars)}
                          去掉 AT/AT+/AT&amp; 前缀后够 {editSuggestMinChars} 个字符才弹:<code>{sample}</code> 弹,
                          <code>{sample.slice(0, -1)}</code> 不弹。
                        {:else}
                          按输入的字符数算:输满 {editSuggestMinChars} 个字符就弹(<code>AT</code>、<code>AT+</code> 也算)。
                        {/if}
                      </div>

                      <div class="flex items-center gap-3 mb-3">
                        <span class="w-20 text-[13px] text-[var(--foreground)] shrink-0">手册指令</span>
                        <input
                          type="range" min="1" max="50" step="1"
                          class="flex-1 accent-[var(--primary)]"
                          value={editSuggestMaxManual}
                          oninput={(e) => (editSuggestMaxManual = Number((e.target as HTMLInputElement).value))}
                        />
                        <span class="w-12 text-center text-[13px] text-[var(--muted-foreground)]">{editSuggestMaxManual} 条</span>
                      </div>
                      <div class="flex items-center gap-3 mb-2">
                        <span class="w-20 text-[13px] text-[var(--foreground)] shrink-0">发送历史</span>
                        <input
                          type="range" min="0" max="30" step="1"
                          class="flex-1 accent-[var(--primary)]"
                          value={editSuggestMaxHistory}
                          oninput={(e) => (editSuggestMaxHistory = Number((e.target as HTMLInputElement).value))}
                        />
                        <span class="w-12 text-center text-[13px] text-[var(--muted-foreground)]">{editSuggestMaxHistory} 条</span>
                      </div>
                      <div class="text-[12px] text-[var(--muted-foreground)]">
                        两类各自限量,历史再多也挤不掉手册卡片;被挡住的条数会显示在弹层顶部。
                        历史上限设 0 = 联想里不出历史;空输入按 ↑ 翻历史不受此限。
                      </div>
                    </Collapsible>

                    <Collapsible title="发送历史" summary={historySummary} bind:open={openHistory}>
                      <!-- 说明挂在标签上(与「数据目录」两行同一路子):三句话里只有"别跟联想
                           条数搞混"那句真要紧,而它也不必常驻在页面上占三行。 -->
                      <div class="flex items-center gap-3 mb-3">
                        <span
                          class="w-20 text-[13px] text-[var(--foreground)] shrink-0 cursor-help"
                          title={'输入框手动发过的内容留这么多条,超出的挤掉最旧的(存在 send-history.json)。\n调小后保存,多出来的旧记录当场就裁掉。\n不是"联想里显示几条"——那个在「联想行为」里。'}
                        >留存上限</span>
                        <input
                          type="range" min="50" max="1000" step="50"
                          class="flex-1 accent-[var(--primary)]"
                          value={editHistoryLimit}
                          oninput={(e) => (editHistoryLimit = Number((e.target as HTMLInputElement).value))}
                        />
                        <span class="w-12 text-center text-[13px] text-[var(--muted-foreground)]">{editHistoryLimit} 条</span>
                      </div>
                      <div class="flex items-center gap-3">
                        <span class="text-[12px] text-[var(--muted-foreground)]">已记录 {commandIndex.history.length} 条</span>
                        <button class="btn btn-secondary ml-auto" style="padding: 6px 14px;" disabled={commandIndex.history.length === 0} onclick={handleClearHistory}>{historyCleared ? '已清空' : '清空'}</button>
                      </div>
                    </Collapsible>
                  </SettingsGroup>
              </div>
            {:else if extModule === 'mcp'}
              <!-- MCP 服务子页:标题行 + 从属开关与端口 + 客户端接入;开关在扩展列表里。
                   "重启生效"挂在端口行的问号上,页面不再常驻说明 -->
              <button class="flex items-center gap-1 text-[13px] text-[var(--muted-foreground)] hover:text-[var(--foreground)] mb-3" onclick={() => (extModule = null)}>
                <span>‹</span><span>返回扩展</span>
              </button>
              <div class="flex items-center gap-3 mb-1">
                <div class="flex items-center gap-1 text-[15px] font-semibold text-[var(--foreground)]">MCP 服务<SettingsHelp label="MCP 服务" text="支持 MCP Streamable HTTP 的客户端可接入并操作串口。" /></div>
              </div>

                <!-- 从属开关与端口放进一个框:与下面的分组同一套边界,
                     两行之间用分隔线,像正常的设置行 -->
                <div class="mt-3 rounded-[var(--radius)]" style="border: 1px solid var(--border);">
                  <div class="px-3 py-2">
                    <label class="switch switch-row">
                      <input type="checkbox" bind:checked={editMcpAutoStart} />
                      <span class="switch-track"></span>
                      <span class="switch-label">随应用启动 MCP 服务</span>
                    </label>
                  </div>
                  <div class="px-3 py-2 border-t border-[var(--border)]">
                    <label class="switch switch-row">
                      <input type="checkbox" bind:checked={editShowMcpTab} />
                      <span class="switch-track"></span>
                      <span class="switch-label">显示 MCP 日志标签页</span>
                    </label>
                  </div>
                  <div class="flex items-center gap-3 px-3 py-2" style="border-top: 1px solid var(--border);">
                    <span class="flex items-center gap-1 w-20 text-[13px] text-[var(--foreground)] shrink-0">端口<SettingsHelp label="MCP 端口" text="两版默认共用 34594。被占用时不会改用其他端口。改动后先应用，再停止并启动 MCP。" /></span>
                    <input type="number" class="w-24 px-2 py-1 text-[13px] rounded border border-[var(--border)] bg-[var(--background-input)] text-[var(--foreground)]" bind:value={editMcpPort} min="1024" max="65535" />
                  </div>
                </div>

              <SettingsGroup label="客户端接入" variant="padded">
                <McpSetup portEdited={editMcpPort !== cachedSettings.value?.mcp.port} />
              </SettingsGroup>
            {/if}
          {/if}
        </div>
      </div>

      <!-- 底部按钮:取消(撤销+关) | 应用(保存不关,无改动时置灰) | 保存(应用+关);保存失败原因显示在左侧 -->
      <div class="flex items-center gap-2 px-5 pb-3 border-t border-[var(--border)] pt-2">
        {#if saveError}
          <!-- select-text:报错要能拷出去问人(显示被 truncate 截断,选中拿到的是完整那句) -->
          <span class="flex-1 min-w-0 truncate text-[12px] select-text" style="color: var(--error);" title={saveError}>{saveError}</span>
        {:else}
          <span class="flex-1"></span>
        {/if}
        <button class="btn btn-ghost" style="padding: 4px 12px;" disabled={saving} onclick={handleCancel}>取消</button>
        <button
          class="btn btn-secondary"
          style="padding: 4px 12px;"
          disabled={saving || !hasUnsavedChanges}
          title={saving ? '正在保存本次修改' : hasUnsavedChanges ? '保存但不关闭,可继续调整其他设置' : '没有可应用的改动'}
          onclick={handleApply}
        >应用</button>
        <button class="btn btn-primary" style="padding: 4px 12px;" disabled={saving} onclick={handleSave}>保存</button>
      </div>
    </div>
  </div>
{/if}
