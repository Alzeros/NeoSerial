<script lang="ts">
  import { ChevronUp, ChevronDown, Filter, X, WholeWord } from 'lucide-svelte';
  import { onDestroy, tick } from 'svelte';
  import { cachedSettings, displayMode, textEncoding, logLines, logVersion, logActivity, autoScroll, logSendContent, logDirLabelStyle, showTimestamp, showLineIndex, scrollContainerRef, clearLogLines, paused, connected, currentPort, currentConnId, connectionParams } from '$lib/stores';
  import type { LogLine } from '$lib/types';
  import { partialLogContents, selectedLogRowIds, selectedLogText } from '$lib/logSelection';
  import { formatAiLogRef, logLocator, resolveAiLogSelection, snapshotAiLogRef, type AiLogMenuRef } from '$lib/aiLogRef';
  import { matchesLog, snippetLines, elapsedMilliseconds, formatDiagnosticSnippet, type LogFilter } from '$lib/logDiagnostics';
  import { exportLogSnippet, saveFileDialog, validateAiLogRef } from '$lib/tauri';
  import { notifyError, notifySuccess } from '$lib/notifications.svelte';
  import LogToolbar from './LogToolbar.svelte';
  import Notifications from './Notifications.svelte';

  // 每批集合变化只发布一次浅快照，保留记录身份，避免数组移位使所有行重新失效。
  const retainedLines = $derived.by(() => {
    logVersion.value;
    return logLines.slice();
  });
  let toolsOpen = $state(false);
  const showLogTools = $derived(cachedSettings.value?.ui?.show_log_tools ?? false);
  const pauseFollowOnScroll = $derived(cachedSettings.value?.ui?.pause_follow_on_scroll ?? false);
  let filter = $state<LogFilter>({ direction: 'all', errorsOnly: false, include: '', exclude: '' });
  const filtering = $derived(showLogTools && (filter.direction !== 'all' || filter.errorsOnly || !!filter.include.trim() || !!filter.exclude.trim()));
  const renderedLines = $derived(filtering ? retainedLines.filter(line => cachedRecord(line).matches()) : retainedLines);
  let selectionMode = $state(false);
  let selectedLines = $state<LogLine[]>([]);
  let markerText = $state('');
  let markers = $state<{ line: LogLine; text: string }[]>([]);
  const markerLookup = $derived(new Map(markers.map(marker => [marker.line, marker.text])));
  let contextCount = $state(10);
  let snippetBusy = $state(false);
  let errorCursor = $state<LogLine | null>(null);
  const errorLines = $derived(renderedLines.filter(line => line.is_error));
  const elapsed = $derived(selectedLines.length === 2 ? elapsedMilliseconds(selectedLines[0], selectedLines[1]) : null);
  let seenAppended = $state(logActivity.appended);
  let evictionBaseline = $state(logActivity.evicted);
  let seenClear = logActivity.cleared;
  const unreadCount = $derived(autoScroll.value ? 0 : Math.max(0, logActivity.appended - seenAppended));
  const evictedCount = $derived(Math.max(0, logActivity.evicted - evictionBaseline));
  const rowIds = new WeakMap<LogLine, number>();
  let nextRowId = 0;
  function rowId(line: LogLine): number {
    let identifier = rowIds.get(line);
    if (identifier === undefined) { identifier = ++nextRowId; rowIds.set(line, identifier); }
    return identifier;
  }

  let scrollContainer = $state<HTMLDivElement>();
  // 同步给 App.svelte 用的容器引用（兜底 + 兼容旧调用）
  $effect(() => {
    scrollContainerRef.el = scrollContainer ?? null;
    const container = scrollContainer;
    const resize = new ResizeObserver(() => {
      if (container && autoScroll.value) container.scrollTop = container.scrollHeight;
    });
    if (container) resize.observe(container);
    return () => {
      resize.disconnect();
      if (scrollContainerRef.el === scrollContainer) {
        scrollContainerRef.el = null;
      }
    };
  });

  let previousRendered: LogLine[] | null = null;
  let hexLayoutVersion = $state(0);
  let previousHexLayout = 0;
  let suppressScroll = false;
  let userGestureUntil = 0;

  // 共享一个观察器，按各行扣除行号、时间戳、标记后的实际内容宽度排 HEX。
  // 保留行追加/淘汰时不重新测量所有记录；字体探针覆盖设置页的即时预览。
  type HexWidth = { width: number; apply: (columns: number) => void };
  const hexWidths = new Map<Element, HexWidth>();
  let hexCharacterWidth = 0;
  let hexResizeObserver: ResizeObserver | undefined;

  function fitHex(record: HexWidth) {
    if (record.width <= 0 || hexCharacterWidth <= 0) return;
    const columns = [16, 8, 4, 2, 1].find(count =>
      (count * 4 + (count > 8 ? 2 : 1)) * hexCharacterWidth + 1 <= record.width
    ) ?? 1;
    record.apply(columns);
  }

  function measureHex(node: HTMLElement, apply: ((columns: number) => void) | undefined) {
    const stop = () => { hexResizeObserver?.unobserve(node); hexWidths.delete(node); };
    const update = (next: typeof apply) => {
      if (hexWidths.get(node)?.apply === next) return;
      stop();
      if (!next) return;
      hexWidths.set(node, { width: 0, apply: next });
      hexResizeObserver ??= new ResizeObserver(entries => {
        for (const entry of entries) {
          const record = hexWidths.get(entry.target);
          if (record) { record.width = entry.contentRect.width; fitHex(record); }
        }
      });
      hexResizeObserver.observe(node);
    };
    update(apply);
    return { update, destroy: stop };
  }

  function measureHexFont(node: HTMLElement) {
    const observer = new ResizeObserver(([entry]) => {
      const width = entry.contentRect.width / 8;
      if (width <= 0 || width === hexCharacterWidth) return;
      hexCharacterWidth = width;
      for (const record of hexWidths.values()) fitHex(record);
    });
    observer.observe(node);
    return { destroy: () => observer.disconnect() };
  }

  function visibleAnchor() {
    if (!scrollContainer) return null;
    const viewport = scrollContainer.getBoundingClientRect();
    const hit = document.elementFromPoint(viewport.left + Math.min(80, viewport.width / 2), viewport.top + 2);
    const hitRow = hit?.closest<HTMLElement>('[data-log-row]');
    const element = hitRow && scrollContainer.contains(hitRow) ? hitRow :
      Array.from(scrollContainer.querySelectorAll<HTMLElement>('[data-log-row]')).find(row => row.getBoundingClientRect().bottom > viewport.top);
    return element ? { element, offset: element.getBoundingClientRect().top - viewport.top } : null;
  }

  $effect.pre(() => {
    const rows = renderedLines;
    const following = autoScroll.value;
    const changed = rows !== previousRendered;
    const layoutChanged = hexLayoutVersion !== previousHexLayout;
    previousRendered = rows;
    previousHexLayout = hexLayoutVersion;
    if (!scrollContainer || (!changed && !following && !layoutChanged)) return;
    const anchor = following ? null : visibleAnchor();
    suppressScroll = true;
    let cancelled = false;
    tick().then(() => {
      if (cancelled || !scrollContainer) return;
      if (autoScroll.value) {
        scrollContainer.scrollTop = scrollContainer.scrollHeight;
      } else if (anchor?.element.isConnected && scrollContainer.contains(anchor.element)) {
        scrollContainer.scrollTop += anchor.element.getBoundingClientRect().top - scrollContainer.getBoundingClientRect().top - anchor.offset;
      } else if (anchor) {
        scrollContainer.scrollTop = 0;
      }
      requestAnimationFrame(() => { if (!cancelled) suppressScroll = false; });
    });
    return () => { cancelled = true; suppressScroll = false; };
  });

  $effect(() => {
    if (autoScroll.value) seenAppended = logActivity.appended;
    if (logActivity.cleared !== seenClear) {
      seenClear = logActivity.cleared;
      evictionBaseline = logActivity.evicted;
      seenAppended = logActivity.appended;
      selectedLines = [];
      markers = [];
      errorCursor = null;
    }
  });

  $effect(() => {
    const present = new Set(retainedLines);
    for (const [line, cached] of renderCache) {
      if (!present.has(line)) { cached.dispose(); renderCache.delete(line); }
    }
    if (selectedLines.some(line => !present.has(line))) selectedLines = selectedLines.filter(line => present.has(line));
    if (markers.some(marker => !present.has(marker.line))) markers = markers.filter(marker => present.has(marker.line));
    if (errorCursor && !present.has(errorCursor)) errorCursor = null;
    if (!selectionMode && selectedLines.length) selectedLines = [];
  });

  function userScroll(event: WheelEvent | KeyboardEvent | PointerEvent) {
    if (!pauseFollowOnScroll) return;
    userGestureUntil = performance.now() + 600;
    if ((event instanceof WheelEvent && event.deltaY < 0) ||
      (event instanceof KeyboardEvent && ['ArrowUp', 'PageUp', 'Home'].includes(event.key))) autoScroll.value = false;
  }

  function handleScroll() {
    if (!pauseFollowOnScroll || !scrollContainer || (suppressScroll && performance.now() > userGestureUntil)) return;
    const atBottom = scrollContainer.scrollHeight - scrollContainer.clientHeight - scrollContainer.scrollTop < 8;
    if (!atBottom) autoScroll.value = false;
  }

  function returnToLatest() {
    autoScroll.value = true;
    seenAppended = logActivity.appended;
    if (scrollContainer) scrollContainer.scrollTop = scrollContainer.scrollHeight;
  }

  function resetFilter() {
    filter = { direction: 'all', errorsOnly: false, include: '', exclude: '' };
  }

  $effect(() => {
    if (showLogTools) return;
    toolsOpen = false;
    resetFilter();
    selectionMode = false;
    selectedLines = [];
    errorCursor = null;
  });

  function selectLine(line: LogLine) {
    if (selectedLines.includes(line)) selectedLines = selectedLines.filter(record => record !== line);
    else if (selectedLines.length < 2) selectedLines = [...selectedLines, line];
    else notifyError('最多选择两条记录', '请先取消一条选择，再选择新的记录。');
  }

  function goToError(step: number) {
    if (!errorLines.length) return;
    autoScroll.value = false;
    const previous = errorCursor ? errorLines.indexOf(errorCursor) : -1;
    const index = previous < 0 ? (step < 0 ? errorLines.length - 1 : 0) : (previous + step + errorLines.length) % errorLines.length;
    errorCursor = errorLines[index];
    const identifier = rowId(errorCursor);
    tick().then(() => scrollContainer?.querySelector(`[data-log-id="${identifier}"]`)?.scrollIntoView({ block: 'center' }));
  }

  function addMarker() {
    const selected = retainedLines.filter(line => selectedLines.includes(line));
    const line = selected[0] ?? retainedLines.at(-1);
    const text = markerText.trim().slice(0, 120);
    if (!line || !text) return;
    markers = [...markers.filter(marker => marker.line !== line), { line, text }];
    markerText = '';
  }

  function snippetSnapshot(): string {
    const rows = selectedLines.length ? snippetLines(retainedLines, selectedLines, contextCount) : [...renderedLines];
    if (!rows.length) throw new Error('当前没有可导出的记录，请先调整筛选或等待日志。');
    return formatDiagnosticSnippet({
      rows, capturedAt: new Date().toISOString(), port: currentPort.value || connectionParams.port || null,
      settings: `波特率 ${connectionParams.baudRate} / 数据位 ${connectionParams.dataBits} / 校验 ${connectionParams.parity} / 停止位 ${connectionParams.stopBits} / 流控 ${connectionParams.flowControl}`,
      mode: `${displayMode.value} / ${textEncoding.value}`,
      scope: selectedLines.length ? '选中记录及前后上下文（含被筛选隐藏的记录）' : '当前筛选结果（无额外上下文）',
      render: line => cachedRecord(line).canonical(), markers: markerLookup,
    });
  }

  async function copySnippet() {
    try {
      const text = snippetSnapshot();
      await navigator.clipboard.writeText(text);
      notifySuccess('日志片段已复制');
    } catch (error) { notifyError('复制日志片段失败', error); }
  }

  async function saveSnippet() {
    if (snippetBusy) return;
    snippetBusy = true;
    try {
      const text = snippetSnapshot();
      const path = await saveFileDialog('导出日志片段', `neoserial_${currentPort.value || 'log'}_${Date.now()}.txt`, [{ name: '文本文件', extensions: ['txt'] }]);
      if (!path) return;
      await exportLogSnippet(path, text);
      notifySuccess('日志片段已导出', path);
    } catch (error) { notifyError('导出日志片段失败', error); }
    finally { snippetBusy = false; }
  }

  // ============ 搜索 ============
  let searchOpen = $state(false);
  let searchQuery = $state('');
  let searchCaseSensitive = $state(false);
  let searchWholeWord = $state(false);
  let searchInput: HTMLInputElement;
  /** 匹配行的索引列表（logLines 中的下标） */
  let matchIndices = $state<number[]>([]);
  /** 当前定位的匹配在 matchIndices 中的下标 */
  let currentMatch = $state(0);
  // 上一轮的查询条件，用于区分"查询变了"和"只是 logLines 变了"
  let lastQuery = '';
  let lastCs = false;
  let lastWw = false;
  let lastHex = false;
  let lastEnc = 'ascii';

  const matchSet = $derived(new Set(matchIndices.map(i => renderedLines[i])));
  // 下标只供搜索定位使用，普通记录期间不为每行维护随淘汰变化的响应式下标。
  const rowIndices = $derived(
    searchQuery ? new Map(renderedLines.map((line, i) => [line, i])) : null
  );

  /**
   * 共享搜索正则：行匹配(testRe, 无 g)与高亮(globalRe, 有 g)共用同一 pattern，
   * 避免两套逻辑各算各的导致"匹配命中行但高亮没描边"。全字匹配用 \b 包裹。
   * 查询词首尾本身为非词字符时 \b 不成立，会命中不了——这是 VSCode 同款行为，
   * 遇此情况用户应关闭全字匹配。
   */
  const searchMatcher = $derived.by(() => {
    if (!searchQuery) return null;
    const escaped = searchQuery.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const pattern = searchWholeWord ? `\\b${escaped}\\b` : escaped;
    const flags = searchCaseSensitive ? '' : 'i';
    try {
      return {
        testRe: new RegExp(pattern, flags),
        globalRe: new RegExp(pattern, flags + 'g')
      };
    } catch {
      return null;
    }
  });

  function openSearch() {
    autoScroll.value = false;
    // 已开着再按 Ctrl/F3:只 focus 回搜索框,不动当前查询(避免覆盖正在编辑的词)。
    if (searchOpen) {
      searchInput?.focus();
      searchInput?.select();
      return;
    }
    // 首次打开:Ctrl+F 前若在日志区选中了文本,带进搜索框(浏览器/VSCode 惯例)。
    // window.getSelection() 拿 DOM 选区;input 内选区不归它管,故只处理"日志区选中文本"。
    // 多行/超长选区(如选中整片日志)不塞进搜索框——限长 200 字符且无换行才带。
    const sel = window.getSelection();
    const picked = sel ? sel.toString().trim() : '';
    if (picked && picked.length <= 200 && !picked.includes('\n')) {
      searchQuery = picked;
    }
    searchOpen = true;
    requestAnimationFrame(() => {
      searchInput?.focus();
      // 全选便于直接覆盖输入;空查询时光标定位到末尾即可
      searchInput?.select();
    });
  }

  function closeSearch() {
    searchOpen = false;
    searchQuery = '';
    matchIndices = [];
    currentMatch = 0;
  }

  function handleGlobalKeydown(e: KeyboardEvent) {
    if (e.target instanceof Node && scrollContainer?.contains(e.target)) userScroll(e);
    if ((e.ctrlKey || e.metaKey) && e.key === 'f') {
      e.preventDefault();
      openSearch();
    }
    if (e.key === 'Escape') {
      if (ctxMenu) { closeCtxMenu(); return; }
      if (searchOpen) { closeSearch(); return; }
    }
    if (searchOpen && e.key === 'F3') {
      e.preventDefault();
      if (e.shiftKey) prevMatch(); else nextMatch();
    }
  }

  // ============ 右键菜单 ============
  let ctxMenu = $state.raw<{ x: number; y: number; hasSelection: boolean; aiRef: AiLogMenuRef | null } | null>(null);

  function snapshotAiRef(container: HTMLElement, selection: Selection | null, ids: number[]): AiLogMenuRef {
    const selected = new Set(ids);
    const lines = renderedLines.filter(line => selected.has(rowId(line)));
    if (lines.length !== ids.length) return { ok: false, reason: '所选日志已变化，请重新选择' };
    const ref = resolveAiLogSelection(lines, connected.value ? currentPort.value : null, currentConnId.value);
    if (!ref.ok) return ref;

    const mode = displayMode.value === 'hex' ? 'hex' : textEncoding.value;
    const parts = partialLogContents(container, selection);
    return snapshotAiLogRef(ref, lines, mode, markerLookup, line => {
      const part = parts.get(rowId(line));
      return part && logLocator(line, mode, part, cachedRecord(line).hexColumns());
    });
  }

  function handleContextMenu(e: MouseEvent) {
    // 输入框/文本域保留浏览器默认菜单（复制/粘贴）
    const target = e.target as HTMLElement;
    if (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA') return;
    e.preventDefault();
    e.stopPropagation();
    const selection = window.getSelection();
    const ids = scrollContainer ? selectedLogRowIds(scrollContainer, selection) : [];
    ctxMenu = { x: e.clientX, y: e.clientY, hasSelection: ids.length > 0,
      aiRef: scrollContainer && ids.length ? snapshotAiRef(scrollContainer, selection, ids) : null };
  }

  function positionMenu(node: HTMLElement, anchor: { x: number; y: number }) {
    const place = () => {
      const { width, height } = node.getBoundingClientRect();
      node.style.left = `${Math.max(4, Math.min(anchor.x, window.innerWidth - width - 4))}px`;
      node.style.top = `${Math.max(4, Math.min(anchor.y, window.innerHeight - height - 4))}px`;
    };
    place();
    const observer = new ResizeObserver(place);
    observer.observe(node);
    window.addEventListener('resize', place);
    return {
      update(next: typeof anchor) { anchor = next; place(); },
      destroy() { observer.disconnect(); window.removeEventListener('resize', place); },
    };
  }

  function closeCtxMenu() {
    ctxMenu = null;
  }

  async function ctxCopyAiRef() {
    const ref = ctxMenu?.aiRef;
    closeCtxMenu();
    if (!ref?.ok) return;
    const { port, connId, minSeq, maxSeq } = ref;
    try {
      const res = await validateAiLogRef({ port, connId, minSeq, maxSeq });
      if (!res.ok) {
        notifyError('无法复制 AI 引用', res.error);
        return;
      }
      await navigator.clipboard.writeText(formatAiLogRef(ref));
      notifySuccess('AI 引用已复制', `${port} seq:${minSeq}${minSeq === maxSeq ? '' : `-${maxSeq}`}`);
    } catch (error) {
      notifyError('复制 AI 引用失败', error);
    }
  }

  async function ctxCopy() {
    const sel = window.getSelection();
    if (sel && scrollContainer) {
      const text = selectedLogText(scrollContainer, sel) ?? sel.toString();
      try { await navigator.clipboard.writeText(text); } catch { /* 剪贴板不可用 */ }
    }
    closeCtxMenu();
  }

  function handleCopy(e: ClipboardEvent) {
    const target = e.target;
    if (target instanceof HTMLElement && target.closest('input, textarea, [contenteditable="true"]')) return;
    if (!scrollContainer || !e.clipboardData) return;
    const text = selectedLogText(scrollContainer, window.getSelection());
    if (text === null) return;
    e.clipboardData.setData('text/plain', text);
    e.preventDefault();
  }

  function ctxClear() {
    clearLogLines();
    closeCtxMenu();
  }

  function ctxTogglePause() {
    paused.value = !paused.value;
    closeCtxMenu();
  }

  function ctxSearch() {
    openSearch();
    closeCtxMenu();
  }

  $effect(() => {
    if (!ctxMenu) return;
    document.addEventListener('mousedown', closeCtxMenu);
    return () => document.removeEventListener('mousedown', closeCtxMenu);
  });

  function handleSearchInputKeydown(e: KeyboardEvent) {
    if (e.key === 'Enter') {
      e.preventDefault();
      if (e.shiftKey) prevMatch(); else nextMatch();
    }
  }

  function onSearchInput() {
    currentMatch = 0;
    requestAnimationFrame(() => scrollToMatch());
  }

  function nextMatch() {
    if (matchIndices.length === 0) return;
    currentMatch = (currentMatch + 1) % matchIndices.length;
    scrollToMatch();
  }

  function prevMatch() {
    if (matchIndices.length === 0) return;
    currentMatch = (currentMatch - 1 + matchIndices.length) % matchIndices.length;
    scrollToMatch();
  }

  function scrollToMatch() {
    const lineIdx = matchIndices[currentMatch];
    if (lineIdx === undefined) return;
    const el = scrollContainer?.querySelector(`[data-idx="${lineIdx}"]`);
    autoScroll.value = false;
    el?.scrollIntoView({ block: 'center' });
  }

  /** 重新计算匹配行。查询/大小写/全字/显示模式/编码变化时重置到第一个匹配；
   *  仅 logLines 变化时保留当前位置（夹紧到有效范围）。 */
  $effect(() => {
    const q = searchQuery;
    const cs = searchCaseSensitive;
    const ww = searchWholeWord;
    const lines = renderedLines;
    const hex = displayMode.value === 'hex';
    // 编码变化也会改变 renderLine 输出，纳入依赖触发重算
    const enc = textEncoding.value;
    const matcher = searchMatcher;

    if (!q || !matcher) {
      matchIndices = [];
      currentMatch = 0;
      lastQuery = '';
      lastCs = cs;
      lastWw = ww;
      lastHex = hex;
      lastEnc = enc;
      return;
    }

    const queryChanged = q !== lastQuery || cs !== lastCs || ww !== lastWw || hex !== lastHex || enc !== lastEnc;
    lastQuery = q;
    lastCs = cs;
    lastWw = ww;
    lastHex = hex;
    lastEnc = enc;

    const { testRe } = matcher;
    const indices: number[] = [];
    for (let i = 0; i < lines.length; i++) {
      const text = cachedRecord(lines[i]).canonical();
      if (testRe.test(text)) {
        indices.push(i);
      }
    }
    matchIndices = indices;

    if (queryChanged) {
      currentMatch = indices.length > 0 ? 0 : -1;
      if (indices.length > 0) {
        requestAnimationFrame(() => scrollToMatch());
      }
    } else if (currentMatch >= indices.length) {
      currentMatch = Math.max(0, indices.length - 1);
    }
  });

  /** 把文本按搜索词切分为片段，标记匹配段用于高亮渲染。
   *  使用共享正则 searchMatcher.globalRe，与行匹配同一 pattern，保证高亮范围与命中行一致。 */
  function highlightSegments(text: string, regex: RegExp): { text: string; match: boolean }[] {
    regex.lastIndex = 0;
    const segments: { text: string; match: boolean }[] = [];
    let lastIndex = 0;
    let m: RegExpExecArray | null;
    while ((m = regex.exec(text)) !== null) {
      if (m.index > lastIndex) {
        segments.push({ text: text.slice(lastIndex, m.index), match: false });
      }
      segments.push({ text: m[0], match: true });
      lastIndex = m.index + m[0].length;
      if (m.index === regex.lastIndex) regex.lastIndex++;
    }
    if (lastIndex < text.length) {
      segments.push({ text: text.slice(lastIndex), match: false });
    }
    if (segments.length === 0) {
      return [{ text, match: false }];
    }
    return segments;
  }

  function isCurrentMatch(line: LogLine): boolean {
    return renderedLines[matchIndices[currentMatch]] === line;
  }

  function highlightLine(line: LogLine, regex: RegExp): { text: string; match: boolean }[] {
    const cached = cachedRecord(line);
    const segments = highlightSegments(cached.canonical(), regex);
    if (displayMode.value !== 'hex' || line.omitted_bytes !== undefined || cached.hexColumns() === 16) return segments;

    // 搜索始终针对固定的 16 字节格式；将命中字符映射到当前显示行，
    // 关键词跨过 8 字节分行时仍保留完整匹配和两侧高亮。
    const ranges: { start: number; end: number }[] = [];
    let offset = 0;
    for (const segment of segments) {
      if (segment.match) ranges.push({ start: offset, end: offset + segment.text.length });
      offset += segment.text.length;
    }
    const matched = (position: number) => {
      let low = 0, high = ranges.length;
      while (low < high) {
        const mid = (low + high) >>> 1;
        if (ranges[mid].end <= position) low = mid + 1; else high = mid;
      }
      return low < ranges.length && ranges[low].start <= position;
    };
    const displayed: { text: string; match: boolean }[] = [];
    let length = 0;
    const text = renderHex(line, cached.hexColumns(), (part, source) => {
      length += part.length;
      for (let i = 0; i < part.length; i++) {
        const match = source >= 0 && matched(source + i);
        const previous = displayed.at(-1);
        if (previous?.match === match) previous.text += part[i];
        else displayed.push({ text: part[i], match });
      }
    });
    // 与普通 HEX 渲染一致，去掉末尾换行和空白。
    while (length > text.length && displayed.length) {
      const last = displayed.at(-1)!;
      const remove = Math.min(length - text.length, last.text.length);
      last.text = last.text.slice(0, last.text.length - remove);
      length -= remove;
      if (!last.text) displayed.pop();
    }
    return displayed;
  }

  // ============ 渲染 ============

  /** 解码器缓存：按编码 label 复用 TextDecoder，避免每条日志都新建（开销小但没必要） */
  const decoderCache = new Map<string, TextDecoder>();
  function getDecoder(label: string): TextDecoder {
    let d = decoderCache.get(label);
    if (!d) {
      d = new TextDecoder(label, { fatal: false });
      decoderCache.set(label, d);
    }
    return d;
  }

  /**
   * 解码原始字节为文本显示。根据 textEncoding 选择编码：
   * - 'ascii'：只保留可打印 ASCII（0x20-0x7E），过滤控制字符——即 LogLine.ascii
   * - 'utf8'：UTF-8 解码，非法字节用 � 替换，过滤控制字符
   * - 'gbk'：GBK 解码（TextDecoder label 'gbk'，WebView2/Chromium 支持）
   */
  const renderCache = new Map<LogLine, {
    read: () => string; canonical: () => string; matches: () => boolean;
    hexColumns: () => number;
    setHexColumns: (columns: number) => void; dispose: () => void;
  }>();
  onDestroy(() => {
    hexResizeObserver?.disconnect();
    hexWidths.clear();
    for (const cached of renderCache.values()) cached.dispose();
    renderCache.clear();
  });

  function cachedRecord(line: LogLine) {
    let cached = renderCache.get(line);
    if (!cached) {
      let columns = $state(16);
      let read = () => renderUncachedLine(line);
      let canonical = read;
      let matches = () => matchesLog(line, filter, read);
      const dispose = $effect.root(() => {
        // 筛选和文件导出保留固定格式，窗口缩放只改变屏幕排版。
        const canonicalText = $derived(renderUncachedLine(line));
        const text = $derived(displayMode.value === 'hex' && line.omitted_bytes === undefined && columns !== 16
          ? renderHex(line, columns) : canonicalText);
        const accepted = $derived(matchesLog(line, filter, () => canonicalText));
        read = () => text;
        canonical = () => canonicalText;
        matches = () => accepted;
      });
      cached = { read, canonical, matches, dispose, hexColumns: () => columns, setHexColumns: next => {
        if (columns !== next) { columns = next; hexLayoutVersion++; }
      } };
      renderCache.set(line, cached);
    }
    return cached;
  }

  function renderLine(line: LogLine): string {
    return cachedRecord(line).read();
  }

  function renderUncachedLine(line: LogLine): string {
    if (line.omitted_bytes !== undefined) return line.ascii;
    if (displayMode.value === 'hex') {
      return renderHex(line);
    }
    if (textEncoding.value === 'ascii') {
      return line.ascii;
    }
    const enc = textEncoding.value === 'gbk' ? 'gbk' : 'utf-8';
    const s = getDecoder(enc).decode(new Uint8Array(line.raw));
    // 过滤控制字符（C0/C1 + DEL），避免 CR/LF/TAB 扰乱日志行排版。
    // 用 charCodeAt 判断：0x20 空格、0x7E 以内可打印，0x7F DEL 及 C1 区(0x80-0x9F)过滤，
    // 中文等可打印 Unicode（码点 >0x9F）保留。
    return Array.from(s)
      .filter((c) => {
        const code = c.codePointAt(0)!;
        return code >= 0x20 && code !== 0x7f && !(code >= 0x80 && code <= 0x9f);
      })
      .join('');
  }

  /**
   * HEX 显示：hex dump + ASCII 解析列，让用户直观看到字节对应的字符。
   * 格式: "41 54 0D 0A  AT.."
   */
  function renderHex(line: LogLine, columns = 16, map?: (text: string, sourceOffset: number) => void): string {
    if (line.raw.length === 0) return '';
    let out = '';
    for (let i = 0; i < line.raw.length; i += columns) {
      const chunk = line.raw.slice(i, i + columns);
      // 固定格式每行 67 字符：49 位 HEX（含分组空格）+ 分隔空格 + 16 位 ASCII + 换行。
      const canonicalBase = Math.floor(i / 16) * 67;
      let hexPart = '';
      for (let j = 0; j < columns; j++) {
        const cell = j < chunk.length ? chunk[j].toString(16).toUpperCase().padStart(2, '0') + ' ' : '   ';
        hexPart += cell;
        if (map) {
          const canonicalColumn = (i + j) % 16;
          map(cell, canonicalBase + canonicalColumn * 3 + (canonicalColumn >= 8 ? 1 : 0));
        }
        if (j === 7 && columns > 8) {
          hexPart += ' '; // 两组 8 字节间额外空格
          map?.(' ', canonicalBase + 24);
        }
      }
      const ascii = chunk
        .map((b) => (b >= 0x20 && b <= 0x7e ? String.fromCharCode(b) : '.'))
        .join('');
      out += `${hexPart} ${ascii}\n`;
      map?.(' ', i % 16 === 0 ? canonicalBase + 49 : -1);
      map?.(ascii, canonicalBase + 50 + i % 16);
      map?.('\n', (i + chunk.length) % 16 === 0 ? canonicalBase + 66 : -1);
    }
    return out.trimEnd();
  }

  function dirLabel(dir: string): string {
    const full = logDirLabelStyle.value === 'full';
    switch (dir) {
      case 'rx':
        return full ? '接收' : 'Rx';
      case 'tx':
        return full ? '发送' : 'Tx';
      default:
        return 'Sys';
    }
  }
</script>

<svelte:window on:keydown={handleGlobalKeydown} on:copy={handleCopy} on:pointerdown={(event) => { if (event.target instanceof Node && scrollContainer?.contains(event.target)) userScroll(event); }} />

<!-- 数据显示区：最干净的纸白，视觉重心 -->
<div class="relative h-full overflow-hidden flex flex-col" data-theme-target="background-data" style="background: var(--background-data);" oncontextmenu={handleContextMenu}>
  {#if displayMode.value === 'hex'}
    <span use:measureHexFont aria-hidden="true" class="absolute invisible pointer-events-none whitespace-pre"
      style="font-family: var(--log-font-family); font-size: var(--log-font-size);">00000000</span>
  {/if}
  {#if showLogTools}
    <div class="flex shrink-0 items-center gap-2.5 border-b border-[var(--border)] px-4 text-[12px] text-[var(--muted-foreground)]" style="background: var(--background-elevated); padding-top: 5px; padding-bottom: 5px;">
      <button data-log-tools-toggle aria-expanded={toolsOpen} class="tool-btn tool-btn-sm" onclick={() => toolsOpen = !toolsOpen}><Filter size={12} />{toolsOpen ? '收起工具' : '筛选 / 工具'}</button>
      <span class="tabular-nums">{filtering ? `显示 ${renderedLines.length} / ${retainedLines.length} 条` : `${retainedLines.length} 条`}</span>
      {#if paused.value}<span>已暂停显示</span>{/if}
      <button data-log-follow-toggle aria-pressed={autoScroll.value} class="tool-btn tool-btn-sm ml-auto" title={autoScroll.value ? '停止自动跟随（继续显示日志）' : '恢复跟随到最新（不解除暂停显示）'} onclick={() => autoScroll.value ? autoScroll.value = false : returnToLatest()}>
        <span class="h-1.5 w-1.5 rounded-full shrink-0" style={autoScroll.value ? 'background: var(--rx);' : 'background: var(--muted-foreground); opacity: 0.45;'}></span>
        {autoScroll.value ? '跟随中' : '已停止跟随'}
      </button>
    </div>
  {/if}
  {#if showLogTools && toolsOpen}
    <LogToolbar bind:filter bind:selectionMode bind:context={contextCount} bind:marker={markerText}
      selectedCount={selectedLines.length} {elapsed} hasRows={retainedLines.length > 0}
      hasErrors={errorLines.length > 0} busy={snippetBusy} onreset={resetFilter} onerror={goToError}
      onclearSelection={() => selectedLines = []} onmark={addMarker} oncopy={copySnippet} onsave={saveSnippet} />
  {/if}
  {#if evictedCount > 0}
    <div data-log-eviction class="flex shrink-0 items-center gap-2 px-4 py-1 text-[11px] text-[var(--muted-foreground)]" style="background: var(--background-elevated);">
      <span>缓存达到上限，已淘汰 {evictedCount.toLocaleString()} 条最旧记录；存盘文件不受影响。</span>
      <button aria-label="关闭缓存淘汰提示" class="ml-auto cursor-pointer" onclick={() => evictionBaseline = logActivity.evicted}>×</button>
    </div>
  {/if}
  <!-- 搜索栏：右上角浮动，与浏览器 find bar 类似 -->
  {#if searchOpen}
    <div
      class="absolute top-0 right-0 z-20 flex items-center gap-1 px-2 py-1.5 border-b border-l rounded-bl-md shadow-md"
      style="background: var(--background-elevated); border-color: var(--border);"
    >
      <input
        bind:this={searchInput}
        bind:value={searchQuery}
        onkeydown={handleSearchInputKeydown}
        oninput={onSearchInput}
        placeholder="搜索日志..."
        style="width: 160px; height: 28px; font-size: 13px; padding: 0 8px; border-radius: var(--radius-sm);"
      />
      <button
        class="flex items-center justify-center w-7 h-7 rounded-md text-[13px] font-medium transition-colors {searchCaseSensitive
          ? 'bg-[var(--primary)] text-[var(--primary-foreground)]'
          : 'text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)]'}"
        onclick={() => (searchCaseSensitive = !searchCaseSensitive)}
        title="区分大小写"
      >Aa</button>
      <button
        class="flex items-center justify-center w-7 h-7 rounded-md transition-colors {searchWholeWord
          ? 'bg-[var(--primary)] text-[var(--primary-foreground)]'
          : 'text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)]'}"
        onclick={() => (searchWholeWord = !searchWholeWord)}
        title="全字匹配"
      ><WholeWord size={15} /></button>
      <button
        class="flex items-center justify-center w-7 h-7 rounded-md text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)] transition-colors disabled:opacity-30 disabled:cursor-not-allowed"
        onclick={prevMatch}
        disabled={matchIndices.length === 0}
        title="上一个 (Shift+Enter)"
      ><ChevronUp size={15} /></button>
      <button
        class="flex items-center justify-center w-7 h-7 rounded-md text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)] transition-colors disabled:opacity-30 disabled:cursor-not-allowed"
        onclick={nextMatch}
        disabled={matchIndices.length === 0}
        title="下一个 (Enter)"
      ><ChevronDown size={15} /></button>
      <span class="text-[12px] text-[var(--muted-foreground)] tabular-nums min-w-[48px] text-center">
        {matchIndices.length > 0 ? `${currentMatch + 1}/${matchIndices.length}` : '0/0'}
      </span>
      <button
        class="flex items-center justify-center w-7 h-7 rounded-md text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)] transition-colors"
        onclick={closeSearch}
        title="关闭 (Esc)"
      ><X size={15} /></button>
    </div>
  {/if}

  <!-- tabindex="-1":让容器能被鼠标点击聚焦,Ctrl+A 才知道该只圈日志区(范围逻辑在
       App.svelte 的 handleSelectAll)。用 -1 不进 Tab 序列,不干扰输入框键盘导航;
       outline-none 去掉点击聚焦后的焦点环(选中高亮已足够提示)。
       select-text:全局默认不可选,数据区显式开(见 app.css"文本选中范围")。 -->
  <!-- 通知浮层与滚动容器共用这一层定位：通知不参与布局，出现和消失都不移动日志区 -->
  <div class="relative flex-1 min-h-0">
  <div
    bind:this={scrollContainer}
    tabindex="-1"
    role="log"
    data-diagnostic-private
    aria-label="串口日志"
    onwheel={userScroll}
    onscroll={handleScroll}
    class="h-full overflow-y-auto overflow-x-auto px-3 py-4 outline-none select-text"
    style="font-family: var(--log-font-family); font-size: var(--log-font-size); line-height: var(--log-line-height);"
  >
    <!-- 按记录身份复用行：淘汰最旧日志时，保留行只更新位置，不重写内容。
         后端行号在旧数据和重连后可能重复，因此不使用 line_index 作 key。 -->
    {#each renderedLines as line (line)}
      <div
        data-idx={rowIndices?.get(line)}
        data-log-id={rowId(line)}
        data-log-row
        class="flex px-1 py-px {selectedLines.includes(line) || errorCursor === line ? 'bg-[var(--search-hit-active)]' : searchQuery && matchSet.has(line)
          ? (isCurrentMatch(line)
            ? 'bg-[var(--search-hit-active)]'
            : 'bg-[var(--search-hit)]')
          : 'hover:bg-[var(--overlay-hover)]'}"
      >
        {#if selectionMode}
          <input data-log-select-row type="checkbox" class="mr-2 mt-1 shrink-0" aria-label={`选择记录 ${line.line_index || rowId(line)}`}
            checked={selectedLines.includes(line)} onchange={(event) => { selectLine(line); event.currentTarget.checked = selectedLines.includes(line); }} />
        {/if}
        <!-- 行号(本次连接期间 index,最左列,等宽数字右对齐) -->
        {#if showLineIndex.value}
          <div data-log-field class="shrink-0 pr-2 mr-2 border-r border-[var(--border)] text-right tabular-nums text-[var(--muted-foreground)]" style="min-width: 3em;">
            {line.line_index || ''}
          </div>
        {/if}
        <!-- 方向 + 时间戳：包在一个框里，右边框与日志内容分隔 -->
        {#if logSendContent.value || showTimestamp.value}
          <div class="flex items-baseline gap-2 shrink-0 pr-2 mr-2 border-r border-[var(--border)]">
            {#if logSendContent.value}
              <span data-log-field class="dir-badge" data-dir={line.dir}>{dirLabel(line.dir)}</span>
            {/if}
            {#if showTimestamp.value}
              <span data-log-field class="text-[var(--muted-foreground)] tabular-nums">{line.ts}</span>
            {/if}
          </div>
        {/if}
        <!-- 内容：搜索匹配时高亮关键词片段 -->
        {#if markerLookup.has(line)}
          <span data-log-field data-log-marker class="mr-2 max-w-[12em] shrink-0 truncate rounded px-1 text-[12px] font-medium text-[var(--primary)]" style="background: var(--background-elevated);" title={markerLookup.get(line)}>标记：{markerLookup.get(line)}</span>
        {/if}
        <span data-log-field data-log-content
          use:measureHex={displayMode.value === 'hex' && line.omitted_bytes === undefined ? cachedRecord(line).setHexColumns : undefined}
          class="{displayMode.value === 'hex' && line.omitted_bytes === undefined ? 'flex-1 min-w-0 whitespace-pre' : 'break-all whitespace-pre-wrap'} {line.is_error ? 'text-[var(--error)]' : ''}">
          {#if searchQuery && matchSet.has(line) && searchMatcher}
            {#each highlightLine(line, searchMatcher.globalRe) as seg}
              {#if seg.match}
                <mark style="background: var(--search-mark); color: inherit; border-radius: 2px; padding: {displayMode.value === 'hex' ? '0' : '0 1px'};">{seg.text}</mark>
              {:else}
                {seg.text}
              {/if}
            {/each}
          {:else}
            {renderLine(line)}
          {/if}
        </span>
      </div>
    {/each}
    </div>
    <Notifications searchOpen={searchOpen} followVisible={!autoScroll.value} />
  </div>

  <!-- 空状态：无日志时的占位提示，避免大面积空白被误读为故障 -->
  {#if renderedLines.length === 0}
    <div
      data-log-empty
      class="pointer-events-none absolute inset-0 flex items-center justify-center text-[13px] text-[var(--muted-foreground)]"
    >{filtering && retainedLines.length ? '没有符合筛选条件的记录，原始日志仍保留在缓存中' : connected.value ? '等待数据…' : '连接串口后开始显示数据'}</div>
  {/if}

  {#if !autoScroll.value}
    <button data-log-follow class="absolute bottom-4 right-4 z-10 rounded-md border border-[var(--border)] px-3 py-1.5 text-[12px] shadow-sm cursor-pointer" style="background: var(--background-elevated); color: var(--primary);" title="回到底部并恢复跟随；不解除暂停显示，新增条数包含被筛选隐藏的记录" onclick={returnToLatest}>
      {unreadCount > 0 ? `${unreadCount.toLocaleString()} 条新日志 · ` : ''}回到最新 ↓
    </button>
  {/if}

  {#if ctxMenu}
    <div
      use:positionMenu={ctxMenu}
      class="fixed z-[200] w-max max-w-[calc(100vw-8px)] max-h-[calc(100vh-8px)] overflow-auto py-1 rounded-md border shadow-lg min-w-[100px]"
      style="background: var(--background-elevated); border-color: var(--border);"
      onmousedown={(e) => { e.preventDefault(); e.stopPropagation(); }}
    >
      {#if ctxMenu.hasSelection}
        <button
          class="block w-full text-left px-3 py-1.5 text-[13px] hover:bg-[var(--overlay-hover)] transition-colors cursor-pointer"
          onclick={ctxCopy}
        >复制</button>
        <button
          data-log-ctx-copy-ai-ref
          disabled={!ctxMenu.aiRef?.ok}
          title={ctxMenu.aiRef?.ok ? '复制单行 MCP 指针，供 AI 经 search_history 读取日志与前后文' : ctxMenu.aiRef?.reason}
          class="block w-full text-left px-3 py-1.5 text-[13px] transition-colors {ctxMenu.aiRef?.ok ? 'hover:bg-[var(--overlay-hover)] cursor-pointer' : 'opacity-45 cursor-not-allowed'}"
          onclick={ctxCopyAiRef}
        >{ctxMenu.aiRef?.ok && ctxMenu.aiRef.wholeRange ? `复制整个区间的 AI 引用（含未选行，已选 ${ctxMenu.aiRef.selectedCount}/${ctxMenu.aiRef.span}）` : '复制 AI 引用'}</button>
      {/if}
      <button
        class="block w-full text-left px-3 py-1.5 text-[13px] hover:bg-[var(--overlay-hover)] transition-colors cursor-pointer"
        onclick={ctxClear}
      >清空</button>
      <button
        class="block w-full text-left px-3 py-1.5 text-[13px] hover:bg-[var(--overlay-hover)] transition-colors cursor-pointer"
        onclick={ctxTogglePause}
      >{paused.value ? '继续' : '暂停'}</button>
      <button
        class="block w-full text-left px-3 py-1.5 text-[13px] hover:bg-[var(--overlay-hover)] transition-colors cursor-pointer"
        onclick={ctxSearch}
      >搜索</button>
    </div>
  {/if}
</div>
