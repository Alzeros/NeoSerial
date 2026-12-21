<script lang="ts">
  import { send, onFileSendProgress } from '$lib/tauri';
  import {
    autoConnection,
    cachedSettings,
    connected,
    connectionParams,
    clearLogLines,
    fileSendPath,
    fileSendProgress,
    displayMode,
    hexSend,
    lineEnding,
    logSendContent,
    loggingPath,
    loggingActive,
    paused,
    sendText,
    showTimestamp,
    showLineIndex,
    appendLogLine,
    windowPort,
  } from '$lib/stores';
  import { openFileDialog, saveFileDialog, sendFile, sendHistoryPush, startLogging, stopLogging, getLoggingStatus, onLoggingChanged, type LoggingStatus } from '$lib/tauri';
  import { buildDefaultLogFileName, resolveLoggingPort, shouldApplyLoggingStatus } from '$lib/logging';
  import { onMount, tick, untrack } from 'svelte';
  import { Pause, Play, Send, SlidersHorizontal, Trash2 } from 'lucide-svelte';
  import SendSuggest from '$components/SendSuggest.svelte';
  import { notifyError } from '$lib/notifications.svelte';

  const targetLogPort = $derived(resolveLoggingPort({
    windowPort: windowPort.value,
    autoPort: autoConnection.binding?.params.port ?? null,
    selectedPort: connectionParams.port,
  }));

  onMount(() => {
    const unlisten = onFileSendProgress((p) => {
      // 只认本窗口正在进行的那次发送:失败/结束后迟到的进度事件、agent 对同一口发文件的进度都不上按钮
      if (!fileSendBusy) return;
      fileSendProgress.value = p.total > 0 ? Math.round((p.sent / p.total) * 100) : 0;
    });
    // 文件日志按端口隔离:本窗口只订阅并同步自身目标端口的记录状态，多窗口各自独立。
    const unlistenLogging = onLoggingChanged(applyLoggingStatus);

    return () => {
      unlisten.then((f) => f());
      unlistenLogging.then((f) => f());
    };
  });

  // 发送节流：30ms 最小间隔（约 33 次/秒），防止极端连按刷爆 IPC/串口
  let lastSendTime = 0;
  // 必须用 $state：发送中按钮要禁用+显示"..."。若用普通 let，finally 里设回 false
  // 不会触发 Svelte 重渲染，按钮会永远卡在"..."禁用态。
  let pendingSend = $state(false);
  let sendErrorFlash = $state(false);

  // 联想弹层与输入框 DOM:bind:this,只在事件处理里读,不需要响应式
  let suggest: ReturnType<typeof SendSuggest> | undefined;
  let inputEl: HTMLInputElement | undefined;

  /** 接受候选:填进输入框、光标放末尾、焦点留在输入框(可接着输 =参数 或回车发送)。
   *  必须原样填 text:弹层用 dismissedFor === 填入文本 防止立刻重开,加空格/trim 都会破坏它。 */
  async function handleSuggestAccept(text: string) {
    sendText.value = text;
    await tick();
    inputEl?.focus();
    inputEl?.setSelectionRange(text.length, text.length);
  }

  async function handleSend() {
    if (!sendText.value.trim()) return;
    if (!connected.value) return;

    const now = Date.now();
    // 节流：30ms 内的重复调用直接忽略
    if (now - lastSendTime < 30) return;
    lastSendTime = now;

    // 防重入：上一次 invoke 还没返回时忽略
    if (pendingSend) return;
    pendingSend = true;

    // await 期间输入框仍可编辑:发送与记历史都用此刻的快照,不然 IPC 返回后
    // 重读 sendText 会把用户已经开始输入的下一条记进历史
    const text = sendText.value;
    const isHex = hexSend.value;
    try {
      await send(windowPort.value!, text, lineEnding.value, isHex);
      // 发送后保留输入内容，便于重复发送/修改后再发;联想收起到文本再变化。
      // await 期间已开始输入下一条时不收起——dismiss 记的是"当前文本",会误伤新输入的联想
      if (sendText.value === text) suggest?.dismiss();
      // 只记输入框手动发送的文本指令;HEX 内容不记(联想在 HEX 模式下也不弹)
      if (!isHex) {
        sendHistoryPush(text).catch((e) => {
          console.error('记录发送历史失败:', e);
          notifyError('记录发送历史失败', e);
        });
      }
    } catch (e) {
      console.error('发送失败:', e);
      notifyError('发送失败', e);
      sendErrorFlash = true;
      setTimeout(() => (sendErrorFlash = false), 300);
    } finally {
      pendingSend = false;
    }
  }

  async function handleSendCtrlZ() {
    try {
      await send(windowPort.value!, '1A', 'None', true);
    } catch (e) {
      console.error('发送 Ctrl-Z 失败:', e);
      notifyError('发送 Ctrl-Z 失败', e);
    }
  }

  // 文件发送没有断点续传:每次点击都从头发当前选中的文件。进度和失败态只描述"这个文件的上一次发送",
  // 换文件即作废——否则新文件名旁挂着旧文件的进度,用户分不清再点发的是哪个、从哪开始。
  let fileSendBusy = $state(false);
  let fileSendError = $state<string | null>(null);

  async function handleSelectFile() {
    try {
      const path = await openFileDialog('选择要发送的文件');
      if (!path) return;
      fileSendPath.value = path;
      fileSendProgress.value = 0;
      fileSendError = null;
    } catch (e) {
      console.error('选择发送文件失败:', e);
      notifyError('选择发送文件失败', e);
    }
  }

  async function handleSendFile() {
    if (!fileSendPath.value || fileSendBusy) return;
    fileSendBusy = true;
    fileSendError = null;
    fileSendProgress.value = 0;
    try {
      await sendFile(windowPort.value!, fileSendPath.value);
      fileSendProgress.value = 100;
    } catch (e) {
      console.error('文件发送失败:', e);
      notifyError('文件发送失败', e);
      fileSendError = String(e);
      fileSendProgress.value = 0;
    } finally {
      fileSendBusy = false;
    }
  }

  // 该路径是否已启动过记录（区分首次新建 vs 停止后续写）。后端有 last_log_path 就说明记过。
  let logFileStarted = $state(false);
  // 存盘线程写失败的原因(磁盘满、U 盘掉了)。后端已停掉记录,这里把原因挂在按钮上
  let loggingError = $state<string | null>(null);
  // 本窗口当前已确认激活的日志端口，用于未连接切口时自动释放原预占句柄
  let activeLoggedPort: string | null = null;
  let loggingQuerySeq = 0;
  let previousTargetPort: string | null | undefined = undefined;
  let wasConnectedForLog = false;

  function resetLocalLoggingState() {
    loggingPath.value = null;
    loggingActive.value = false;
    logFileStarted = false;
    loggingError = null;
    activeLoggedPort = null;
  }

  async function refreshLoggingStatus(port: string | null, resetOnIdle: boolean) {
    const seq = ++loggingQuerySeq;
    try {
      const status = await getLoggingStatus(port);
      if (seq !== loggingQuerySeq) return;
      if (port && status.port && status.port !== port) return;
      if (status.active || status.path || status.error) {
        applyLoggingStatus(status);
      } else if (resetOnIdle) {
        resetLocalLoggingState();
      }
    } catch (e) {
      if (seq !== loggingQuerySeq && port !== null && port !== targetLogPort) return;
      console.error('查询日志状态失败:', e);
      notifyError('查询日志状态失败', e);
    }
  }

  $effect(() => {
    const port = targetLogPort;
    const isConnected = connected.value;
    const hasAutoBinding = autoConnection.binding !== null;
    untrack(() => {
      const prev = previousTargetPort;
      const justConnected = isConnected && !wasConnectedForLog;
      wasConnectedForLog = isConnected;

      if (prev === undefined) {
        previousTargetPort = port;
        void refreshLoggingStatus(port, false);
        return;
      }

      if (port !== prev) {
        previousTargetPort = port;
        if (prev !== null) {
          // 未连接状态下切换下拉端口：释放原预占端口的活跃文件句柄，防止孤儿句柄泄漏
          if (!isConnected && !hasAutoBinding && activeLoggedPort === prev) {
            void stopLogging(prev).catch((e) => console.error('停止原端口预占日志失败:', e));
          }
          resetLocalLoggingState();
          if (port) void refreshLoggingStatus(port, true);
        } else if (port) {
          void refreshLoggingStatus(port, false);
        }
        return;
      }

      if (justConnected && port) {
        void refreshLoggingStatus(port, false);
      }
    });
  });

  /** 把后端推送/查询到的端口日志状态镜像到本窗口。
   *  仅接收匹配本窗口目标端口的事件，防止多窗口互相覆盖路径或录制态。 */
  function applyLoggingStatus(s: LoggingStatus) {
    if (!shouldApplyLoggingStatus(s, targetLogPort)) return;
    loggingActive.value = s.active;
    activeLoggedPort = s.active ? (s.port ?? targetLogPort) : null;
    if (s.path && (s.active || !loggingPath.value)) {
      loggingPath.value = s.path;
      logFileStarted = true;
    }
    if (s.active) loggingError = null;
    if (s.error) {
      loggingError = s.error;
      notifyError('日志写入失败', s.error);
    }
  }

  // 点路径框：选/换日志文件路径（仅设路径，不自动开始记录）
  async function handleSelectLogPath() {
    try {
      const selectedPath = await saveFileDialog(
        '保存日志文件',
        buildDefaultLogFileName(targetLogPort),
        [{ name: '日志文件', extensions: ['log'] }, { name: '文本文件', extensions: ['txt'] }]
      );
      if (!selectedPath) return;
      // 记录中换路径:先停掉当前端口,否则后端还在往旧文件写,界面却显示新路径 + "开始记录"
      const activePort = activeLoggedPort ?? targetLogPort;
      if (loggingActive.value && activePort) await stopLogging(activePort);
      // 仅记录路径，等用户点"开始记录"再启动；标记该文件尚未记录过
      loggingPath.value = selectedPath;
      loggingActive.value = false;
      logFileStarted = false;
      loggingError = null;
      activeLoggedPort = null;
    } catch (e) {
      console.error('选择日志路径失败:', e);
      notifyError('选择日志路径失败', e);
    }
  }

  // 点"开始记录"按钮：
  // - 无路径 → 弹对话框选路径（选完不自动开始）
  // - 有路径但未选定/连接任何串口 → 提示先选择或连接串口
  // - 有路径且首次 → 传 (port, path) 新建覆盖
  // - 有路径且曾停止 → 只传 port，后端用该端口 last_log_path 续写
  async function handleStartLogging() {
    if (!loggingPath.value) {
      await handleSelectLogPath();
      return;
    }
    const port = targetLogPort;
    if (!port) {
      const msg = '请先选择或连接串口';
      loggingError = msg;
      notifyError('启动日志失败', msg);
      return;
    }
    try {
      const path = logFileStarted
        ? await startLogging(port)                      // 续写：不传 path，后端用该端口 last_log_path append
        : await startLogging(port, loggingPath.value);  // 首次：传 path 新建覆盖
      // 后端会定向发 logging-changed,这里先同步一份,不等事件
      loggingPath.value = path;
      loggingActive.value = true;
      logFileStarted = true;
      loggingError = null;
      activeLoggedPort = port;
    } catch (e) {
      console.error('启动日志失败:', e);
      notifyError('启动日志失败', e);
      loggingError = String(e);
    }
  }

  async function handleStopLogging() {
    const port = activeLoggedPort ?? targetLogPort;
    if (!port) return;
    try {
      await stopLogging(port);
      // 停止记录但保留路径，再次开始时续写同一文件
      loggingActive.value = false;
      activeLoggedPort = null;
    } catch (e) {
      console.error('停止日志失败:', e);
      notifyError('停止日志失败', e);
    }
  }

  // IME 状态：用于诊断和调试。组合中按 Enter 也立即发送（不补发），
  // 因为中文用户回车 = 发送意图，候选词确认走空格即可。
  let isComposing = $state(false);

  function handleKeydown(e: KeyboardEvent) {
    // 联想弹层先处理 ↑↓/Tab/Esc 和"有高亮时的回车";它放行的键(含无高亮的回车)照旧走下面
    if (suggest?.handleKey(e)) return;
    // Enter 键：无论是否在 IME 组合中都触发发送。
    // 中文输入法下 e.key 是 'Process' 不是 'Enter'，所以用 e.code 判断物理键位。
    if (e.code === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      handleSend();
      return;
    }
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      handleSend();
    }
  }

  function handleCompositionStart() {
    isComposing = true;
  }
  function handleCompositionEnd() {
    isComposing = false;
  }

  // 文件发送 / 日志保存 折叠区：默认收起，点击标题展开
  let extraOpen = $state(false);
  const showFileLogPanel = $derived(cachedSettings.value?.ui?.show_file_log_panel ?? true);
  $effect(() => {
    if (!showFileLogPanel) extraOpen = false;
  });

  // 选项弹层：点外面或按 Esc 收起
  let optionsOpen = $state(false);
  let optionsEl = $state<HTMLDivElement | undefined>();
  function closeOptionsOnOutside(e: MouseEvent) {
    if (optionsOpen && optionsEl && !optionsEl.contains(e.target as Node)) optionsOpen = false;
  }
</script>

<svelte:window onmousedown={closeOptionsOnOutside} onkeydown={(e) => { if (e.key === 'Escape') optionsOpen = false; }} />

<div class="border-t border-[var(--border)]" data-diagnostic-region="send-and-log" data-theme-target="background-elevated" style="background: var(--background-elevated);">
  <!-- 选项行 + 输入行：共用同一水平 padding（px-4） -->
  <div class="px-4">
    <!-- 选项行：日志操作在左，发送 Ctrl-Z 和选项按钮在右；与上下留白对称（8px），左右与输入行 16px 齐平 -->
    <div class="flex items-center gap-1.5 py-2">
      <button data-m-clear class="tool-btn tool-btn-danger" onclick={clearLogLines}><Trash2 size={13} />清空日志</button>
      {#if paused.value}
        <button data-m-pause class="tool-btn tool-btn-active" onclick={() => (paused.value = false)}><Play size={13} />继续</button>
      {:else}
        <button data-m-pause class="tool-btn" onclick={() => (paused.value = true)} disabled={!connected.value}><Pause size={13} />暂停</button>
      {/if}

      <div class="ml-auto flex items-center gap-1.5">
        <button
          class="tool-btn"
          onclick={handleSendCtrlZ}
          disabled={!connected.value}
          title="发送 Ctrl-Z (0x1A)，结束文件或短信正文发送"
        ><Send size={13} />发送 Ctrl-Z</button>
        <div class="tool-sep" aria-hidden="true"></div>
        <div class="relative" bind:this={optionsEl}>
          <button type="button" class="tool-btn" aria-expanded={optionsOpen} onclick={() => (optionsOpen = !optionsOpen)}><SlidersHorizontal size={13} />选项</button>
          {#if optionsOpen}
            <div
              class="absolute right-0 bottom-full mb-1 z-[300] w-[320px] rounded-[var(--radius)] border p-2"
              style="background: var(--background-elevated); border-color: var(--border); box-shadow: var(--shadow-lg);"
            >
              <div class="px-2 pt-1 pb-0.5 text-[11px] text-[var(--muted-foreground)]">显示</div>
              <label data-m-lineidx class="switch flex w-full items-center gap-2 rounded px-2 h-8 hover:bg-[var(--overlay-hover)]">
                <input type="checkbox" bind:checked={showLineIndex.value} />
                <span class="switch-track"></span>
                <span class="switch-label w-16">行号</span>
                <span class="text-[12px] text-[var(--muted-foreground)]">日志行前显示序号</span>
              </label>
              <label data-m-ts class="switch flex w-full items-center gap-2 rounded px-2 h-8 hover:bg-[var(--overlay-hover)]">
                <input type="checkbox" bind:checked={showTimestamp.value} />
                <span class="switch-track"></span>
                <span class="switch-label w-16">时间戳</span>
                <span class="text-[12px] text-[var(--muted-foreground)]">每行显示到达时间</span>
              </label>
              <label data-m-hexdisp class="switch flex w-full items-center gap-2 rounded px-2 h-8 hover:bg-[var(--overlay-hover)]">
                <input type="checkbox" checked={displayMode.value === 'hex'} onchange={(e) => (displayMode.value = (e.target as HTMLInputElement).checked ? 'hex' : 'ascii')} />
                <span class="switch-track"></span>
                <span class="switch-label w-16">HEX显示</span>
                <span class="text-[12px] text-[var(--muted-foreground)]">日志以十六进制显示</span>
              </label>
              <div class="px-2 pt-2 pb-0.5 text-[11px] text-[var(--muted-foreground)]">发送</div>
              <label data-m-hexsend class="switch flex w-full items-center gap-2 rounded px-2 h-8 hover:bg-[var(--overlay-hover)]">
                <input type="checkbox" bind:checked={hexSend.value} />
                <span class="switch-track"></span>
                <span class="switch-label w-16">HEX发送</span>
                <span class="text-[12px] text-[var(--muted-foreground)]">输入框内容按十六进制发送</span>
              </label>
              <label data-m-crlf class="switch flex w-full items-center gap-2 rounded px-2 h-8 hover:bg-[var(--overlay-hover)]">
                <input type="checkbox" checked={lineEnding.value === 'Crlf'} onchange={(e) => lineEnding.value = (e.target as HTMLInputElement).checked ? 'Crlf' : 'None'} />
                <span class="switch-track"></span>
                <span class="switch-label w-16">回车换行</span>
                <span class="text-[12px] text-[var(--muted-foreground)]">发送后追加 CR LF</span>
              </label>
              <label data-m-logsend class="switch flex w-full items-center gap-2 rounded px-2 h-8 hover:bg-[var(--overlay-hover)]">
                <input type="checkbox" bind:checked={logSendContent.value} />
                <span class="switch-track"></span>
                <span class="switch-label w-16">记录发送</span>
                <span class="text-[12px] text-[var(--muted-foreground)]">把发送的内容写进日志</span>
              </label>
            </div>
          {/if}
        </div>
      </div>
    </div>

    <!-- 输入行：输入框 + 发送。输入框与下方文件发送、日志保存的路径框同宽，三者右缘对齐 -->
    <div class="flex items-center gap-3 pb-2">
      <!-- 相对定位容器只包输入框:联想弹层贴输入框上方、与输入框同宽 -->
      <div class="relative" style="flex:1 1 0%;min-width:0;">
        <SendSuggest
          bind:this={suggest}
          query={sendText.value}
          hexMode={hexSend.value}
          enabled={cachedSettings.value?.command_index?.suggest_enabled ?? true}
          onAccept={handleSuggestAccept}
        />
        <div class="send-input-box">
          <input
            bind:this={inputEl}
            type="text"
            placeholder="输入要发送的内容..."
            bind:value={sendText.value}
            onkeydown={handleKeydown}
            oninput={() => suggest?.onInput()}
            onblur={() => suggest?.dismiss()}
            oncompositionstart={handleCompositionStart}
            oncompositionend={handleCompositionEnd}
          />
          <!-- 右侧常驻微型模式开关：HEX 与 CRLF 均直接影响实际发出字节，可一眼看清状态并一键切换 -->
          <div class="send-mode-group">
            <button
              type="button"
              class="send-mode-chip"
              aria-pressed={hexSend.value}
              title={hexSend.value ? 'HEX 发送：已开启（点击切换为文本发送）' : 'HEX 发送：已关闭（点击切换为十六进制发送）'}
              onmousedown={(e) => e.preventDefault()}
              onclick={() => (hexSend.value = !hexSend.value)}
            >HEX</button>
            <button
              type="button"
              class="send-mode-chip"
              aria-pressed={lineEnding.value === 'Crlf'}
              title={lineEnding.value === 'Crlf' ? '回车换行 (CR LF)：已开启（点击关闭）' : '回车换行 (CR LF)：已关闭（点击开启）'}
              onmousedown={(e) => e.preventDefault()}
              onclick={() => (lineEnding.value = lineEnding.value === 'Crlf' ? 'None' : 'Crlf')}
            >CRLF</button>
          </div>
        </div>
      </div>
      <button
        class="btn btn-primary min-w-[96px] h-9 leading-none inline-flex items-center justify-center transition-all {sendErrorFlash ? 'bg-[var(--error)] border-[var(--error)]' : ''}"
        style="padding: 0 16px;"
        onclick={handleSend}
        disabled={!connected.value || pendingSend}
      >{pendingSend ? '...' : '发送'}</button>
    </div>
  </div>

  <!-- 第三、四排：文件发送 + 日志保存（可折叠，默认收起，向上展开） -->
  {#if showFileLogPanel}
  <div class="flex flex-col-reverse">
    {#if extraOpen}
      <!-- 第四排：日志保存 -->
      <div class="flex items-center gap-3 px-4 pb-3">
        <button
          class="flex-1 min-w-0 h-9 rounded-[var(--radius-sm)] px-3 text-left text-[13px] cursor-pointer transition-colors flex items-center"
          style="background: var(--background-input); border: 1px solid var(--border); color: var(--muted-foreground);"
          onclick={handleSelectLogPath}
          title="点击选择/更换日志文件（新建覆盖）"
        >
          <span class="truncate">{loggingPath.value || '点击选择日志保存路径'}</span>
        </button>
        {#if loggingActive.value}
          <button class="btn btn-secondary min-w-[96px] h-9 leading-none inline-flex items-center justify-center" style="padding: 0 12px;" onclick={handleStopLogging}>停止</button>
        {:else}
          <!-- 写盘失败(磁盘满、U 盘掉了):后端已停掉记录,按钮标红、原因放 title;再点一次照常重新开始 -->
          <button
            class="btn btn-secondary min-w-[96px] h-9 leading-none inline-flex items-center justify-center"
            style="padding: 0 12px;{loggingError ? 'background: var(--danger-overlay); color: var(--error); border-color: var(--error);' : ''}"
            title={loggingError ? `记录已停止：${loggingError}` : ''}
            onclick={handleStartLogging}
          >
            {#if loggingError}记录失败{:else if logFileStarted}继续记录{:else}开始记录{/if}
          </button>
        {/if}
      </div>

      <!-- 第三排：文件发送（进度内置进按钮） -->
      <div class="flex items-center gap-3 px-4 pb-3">
        <button
          class="flex-1 min-w-0 h-9 rounded-[var(--radius-sm)] px-3 text-left text-[13px] cursor-pointer transition-colors flex items-center"
          style="background: var(--background-input); border: 1px solid var(--border); color: var(--muted-foreground);"
          onclick={handleSelectFile}
        >
          <span class="truncate">{fileSendPath.value || '点击选择发送文件路径'}</span>
        </button>
        <!-- 发送中不用 disabled(:disabled 的 0.45 透明度会把进度填充层压得看不见),靠 handleSendFile 内拒绝重入。
             失败态用内联样式:.btn-secondary 定义在 @tailwind utilities 之后,同权重的 bg-[...] 工具类会被它盖掉 -->
        <button
          class="relative overflow-hidden min-w-[96px] h-9 leading-none inline-flex items-center justify-center btn btn-secondary"
          style="padding: 0 12px;{fileSendError
            ? 'background: var(--danger-overlay); color: var(--error); border-color: var(--error);'
            : fileSendBusy ? 'cursor: progress;' : ''}"
          onclick={handleSendFile}
          disabled={!connected.value || !fileSendPath.value}
          aria-busy={fileSendBusy}
          title={fileSendError ? `发送失败：${fileSendError}` : '从头发送当前选中的文件'}
        >
          <!-- 进度填充层 -->
          <span
            class="absolute inset-y-0 left-0 transition-[width] duration-150"
            style="width: {fileSendProgress.value}%; background: var(--primary); opacity: 0.18;"
          ></span>
          <span class="relative z-10 font-medium">
            {#if fileSendBusy}发送中 {fileSendProgress.value}%{:else if fileSendError}发送失败{:else}发送文件{/if}
          </span>
        </button>
      </div>
    {/if}

    <!-- 折叠标题栏：左侧 3px 主色条提示可点，hover 时整条亮一点。
         显式底色 + 自定义选中色，避免半透明 hover 透出下方路径框、避免默认蓝选中色 -->
    <button
      class="relative w-full flex items-center gap-1.5 px-4 py-1.5 text-[12px] text-[var(--muted-foreground)] hover:text-[var(--foreground)] hover:bg-[var(--overlay-hover)] cursor-pointer transition-colors border-t border-[var(--border-subtle)] select-none"
      style="background: var(--background-elevated);"
      onclick={() => (extraOpen = !extraOpen)}
      title={extraOpen ? '收起' : '展开文件发送 / 日志保存'}
    >
      <span
        class="absolute left-0 top-0 bottom-0 w-[3px] transition-opacity"
        style="background: var(--primary); opacity: {extraOpen ? '0.85' : '0.22'};"
      ></span>
      <span class="inline-block transition-transform {extraOpen ? 'rotate-180' : ''}" style="font-size: 10px;">▾</span>
      文件发送 / 日志保存
    </button>
  </div>
  {/if}
</div>
