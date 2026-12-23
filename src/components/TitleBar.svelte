<script lang="ts">
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { flushSequence } from '$lib/sequenceFlush';
  import { getVersion } from '@tauri-apps/api/app';
  import { onMount } from 'svelte';
  import UpdateNotice from './UpdateNotice.svelte';
  import { Pin, PinOff, PanelRight, PanelRightClose, Settings as SettingsIcon, Plus } from 'lucide-svelte';
  import { scriptPanelOpen, toggleScriptPanel, currentPort, mcpOnlyConnections, settingsRequest, cachedSettings } from '$lib/stores';
  import { openPortWindow, openSettingsWindow, getMcpOnlyConnections, onMcpConnectionsChanged } from '$lib/tauri';
  import { notifyError } from '$lib/notifications.svelte';

  const appWindow = getCurrentWindow();
  let appVersion = $state('');

  let alwaysOnTop = $state<{ value: boolean }>({ value: false });

  async function handleMinimize() {
    await appWindow.minimize();
  }

  async function handleToggleMaximize() {
    await appWindow.toggleMaximize();
  }

  // × 的实际行为由后端 CloseRequested 按"后台运行"设置决定(见 tray::close_plan):
  // 后台模式连接留在后台、应用常驻;轻量模式断开本窗口自己连的、关最后一个窗口退出。
  // 关非最后一个窗口不会伤到别的窗口或 agent,所以不需要前端二次确认。
  async function handleClose() {
    try { await flushSequence(); }
    catch { return; }
    await appWindow.close();
  }
  const closeTitle = $derived(
    cachedSettings.value?.ui?.background_mode ? '关闭窗口（连接留在后台）' : '关闭'
  );

  async function handleToggleAlwaysOnTop() {
    alwaysOnTop.value = !alwaysOnTop.value;
    await appWindow.setAlwaysOnTop(alwaysOnTop.value);
  }

  // 点击设置按钮：直接打开设置面板（默认停在"关于"页）
  async function handleOpenSettings() {
    try {
      await openSettingsWindow();
    } catch (e) {
      console.error('打开设置窗口失败:', e);
      notifyError('打开设置窗口失败', e);
    }
  }

  // 新窗口按钮:开一个完整串口界面的复制品(空白,用户进去自己选端口连接)。
  async function handleNewWindow() {
    try {
      await openPortWindow();
    } catch (e) {
      console.error('打开新窗口失败:', e);
    }
  }

  // 快捷打开一个后台连接(agent 建的 / 窗口关掉留下的):开新窗口并自动挂上。
  // 后端 open_port_window(port,baud) 先记 pending 再开窗,
  // 新窗口 onMount 取走 pending 后自动 connect 挂上(不重开串口)。
  async function handleTakeover(port: string, baud: number) {
    try {
      await openPortWindow(port, baud);
    } catch (e) {
      console.error('快捷打开端口失败:', e);
    }
  }

  // 指针斜着移向列表时可能短暂经过标题栏，给它留出进入浮层的时间。
  let showTakeoverMenu = $state(false);
  let takeoverDismissTimer: ReturnType<typeof setTimeout> | undefined;
  function openTakeoverMenu() {
    clearTimeout(takeoverDismissTimer);
    if (mcpOnlyConnections.value.length > 0) showTakeoverMenu = true;
  }
  function closeTakeoverMenu() {
    clearTimeout(takeoverDismissTimer);
    showTakeoverMenu = false;
  }
  function scheduleTakeoverDismiss() {
    clearTimeout(takeoverDismissTimer);
    if (showTakeoverMenu) takeoverDismissTimer = setTimeout(closeTakeoverMenu, 250);
  }

  // 拉取"没有窗口显示"的连接列表 + 监听变化刷新。
  // chip 是全局连接视图,任何窗口都看同一份;每个窗口 onMount 自行拉取。
  async function refreshMcpOnly() {
    try {
      mcpOnlyConnections.value = await getMcpOnlyConnections();
    } catch (e) {
      console.error('查询后台连接失败:', e);
    }
  }

  // 标题栏拖动区域：按住鼠标拖动移动窗口（data-tauri-drag-region 由 Tauri 拦截）
  // 双击标题栏切换最大化
  function handleTitleDblClick(event: MouseEvent) {
    if (event.target instanceof Element && event.target.closest('button')) return;
    handleToggleMaximize();
  }

  onMount(() => {
    let active = true;
    getVersion().then((value) => { if (active) appVersion = value; })
      .catch((error) => console.error('读取应用版本失败:', error));
    refreshMcpOnly();
    const unlisten = onMcpConnectionsChanged(() => refreshMcpOnly());
    return () => {
      active = false;
      clearTimeout(takeoverDismissTimer);
      unlisten.then((f) => f());
    };
  });

  // 跨组件打开设置页：settingsRequest.section 被写入时触发
  $effect(() => {
    const section = settingsRequest.section;
    if (section) {
      const extMod = settingsRequest.extModule;
      const anchor = settingsRequest.anchor;
      openSettingsWindow({ section, ext_module: extMod, anchor }).catch((e) => {
        console.error('打开设置窗口失败:', e);
        notifyError('打开设置窗口失败', e);
      });
      settingsRequest.section = null;
      settingsRequest.extModule = null;
      settingsRequest.anchor = null;
    }
  });
</script>

<!-- 自定义标题栏：左侧应用名 + 右侧 脚本折叠按钮 | 窗口控制按钮 -->
<div
  class="flex items-center h-8 border-b border-[var(--border)] select-none"
  data-theme-target="background-elevated"
  style="background: var(--background-elevated);"
>
  <!-- 左侧：应用名 + 拖动区域(连了端口显示端口名) -->
  <div class="flex-1 min-w-0 h-full flex items-center bg-[var(--background)] text-[13px] text-[var(--foreground)]" ondblclick={handleTitleDblClick}>
    <div class="flex min-w-0 items-baseline">
      <div data-tauri-drag-region class="pl-3 pr-2 shrink-0 font-semibold">NeoSerial</div>
      <UpdateNotice currentVersion={appVersion} />
      <div data-tauri-drag-region class="min-w-0 flex items-baseline gap-3 px-3">
        {#if currentPort.value}
          <span data-tauri-drag-region data-title-separator aria-hidden="true" class="h-3 w-px shrink-0 self-center border-l border-[var(--border-strong)]"></span>
          <span data-tauri-drag-region data-title-port class="truncate font-medium">{currentPort.value}</span>
        {/if}
      </div>
    </div>
    <div data-tauri-drag-region class="flex-1 h-full"></div>
  </div>

  <!-- 新窗口按钮 + 后台连接提示:
       - 无后台连接:普通 + 号,点击开空白窗口。
       - 有后台连接(agent 建的 / 窗口关掉留下的,没窗口显示):+ 号右上角显红点;
         hover 弹出浮层列出这些端口(点击开窗挂上)+ "新开空白窗口"项。托盘菜单是同一份列表。 -->
  <div
    class="relative h-full flex items-center"
    onmouseenter={openTakeoverMenu}
    onmouseleave={scheduleTakeoverDismiss}
  >
    <button
      class="relative flex items-center h-full px-3 text-[13px] text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)] cursor-pointer transition-colors"
      onclick={() => { closeTakeoverMenu(); void handleNewWindow(); }}
      data-diagnostic-action="new-window"
      title={mcpOnlyConnections.value.length > 0 ? '打开新窗口 / 打开后台连接' : '打开新窗口'}
    >
      <Plus size={15} />
      {#if mcpOnlyConnections.value.length > 0}
        <!-- 红点:右上角,提示有后台连接没窗口显示。pointer-events-none 避免挡点击 -->
        <span
          class="absolute top-1 right-1.5 w-1.5 h-1.5 rounded-full pointer-events-none"
          style="background: #dc2626; box-shadow: 0 0 0 1px var(--background-elevated);"
        ></span>
      {/if}
    </button>

    {#if showTakeoverMenu}
      <!-- hover 浮层:列出后台连接 + 新开空白窗口。
           absolute 定位在 + 号下方右对齐,top-0 紧贴按钮下沿(无间隙),
           避免鼠标从按钮移到浮层时穿过间隙触发 mouseleave 关闭。
           z-index 高于状态栏。 -->
      <div
        class="absolute right-0 top-full z-[200] min-w-[180px] rounded-md border shadow-lg py-1 text-[13px]"
        style="background: var(--background-elevated); border-color: var(--border);"
      >
        {#each mcpOnlyConnections.value as c (c.port)}
          <button
            class="w-full text-left px-3 py-1.5 hover:bg-[var(--overlay-hover)] cursor-pointer transition-colors flex items-center gap-2"
            onclick={() => { handleTakeover(c.port, c.baud); closeTakeoverMenu(); }}
          >
            <span class="w-1.5 h-1.5 rounded-full flex-shrink-0" style="background: #dc2626;"></span>
            <span class="font-medium">打开 {c.port}</span>
            <span class="text-[var(--muted-foreground)] text-[11px] ml-auto">@{c.baud}</span>
          </button>
        {/each}
        <!-- 分隔线 -->
        <div class="my-1 border-t" style="border-color: var(--border);"></div>
        <button
          class="w-full text-left px-3 py-1.5 hover:bg-[var(--overlay-hover)] cursor-pointer transition-colors flex items-center gap-2"
          onclick={() => { handleNewWindow(); closeTakeoverMenu(); }}
        >
          <Plus size={13} class="flex-shrink-0" />
          <span>新开空白窗口</span>
        </button>
      </div>
    {/if}
  </div>

  <!-- 置顶按钮：切换窗口是否始终置于其他窗口之上。
       lucide pin / pin-off：未置顶=实心图钉（待钉），已置顶=斜杠图钉（已钉住）。 -->
  <button
    class="flex items-center h-full px-3 text-[13px] cursor-pointer transition-colors {alwaysOnTop.value
      ? 'text-[var(--primary)]'
      : 'text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)]'}"
    onclick={handleToggleAlwaysOnTop}
    title={alwaysOnTop.value ? '取消置顶' : '窗口置顶'}
  >
    {#if alwaysOnTop.value}
      <PinOff size={15} />
    {:else}
      <Pin size={15} />
    {/if}
  </button>

  <!-- 脚本面板折叠按钮：lucide PanelRight / PanelRightClose -->
  <button
    class="flex items-center h-full px-3 text-[13px] text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)] cursor-pointer transition-colors"
    onclick={toggleScriptPanel}
    data-diagnostic-action="toggle-tools"
    title={scriptPanelOpen.value ? '收起脚本面板' : '展开脚本面板'}
  >
    {#if scriptPanelOpen.value}
      <PanelRightClose size={16} />
    {:else}
      <PanelRight size={16} />
    {/if}
  </button>

  <!-- 设置按钮：直接打开设置面板（默认停在"关于"页） -->
  <button
    class="flex items-center h-full px-3 text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)] cursor-pointer transition-colors"
    onclick={handleOpenSettings}
    data-diagnostic-action="open-settings"
    title="设置"
  >
    <SettingsIcon size={15} />
  </button>

  <div class="w-px h-4 bg-[var(--border)]"></div>

  <!-- 窗口控制按钮 -->
  <button
    class="flex items-center justify-center w-12 h-full text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)] cursor-pointer transition-colors"
    onclick={handleMinimize}
    data-diagnostic-action="minimize"
    title="最小化"
  >
    <svg width="11" height="11" viewBox="0 0 12 12" fill="none">
      <rect x="1" y="5.5" width="10" height="1" fill="currentColor" />
    </svg>
  </button>
  <button
    class="flex items-center justify-center w-12 h-full text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)] cursor-pointer transition-colors"
    onclick={handleToggleMaximize}
    data-diagnostic-action="toggle-maximize"
    title="最大化/还原"
  >
    <svg width="11" height="11" viewBox="0 0 12 12" fill="none">
      <rect x="1.5" y="1.5" width="9" height="9" stroke="currentColor" stroke-width="1" fill="none" rx="1" />
    </svg>
  </button>
  <button
    class="flex items-center justify-center w-12 h-full text-[var(--muted-foreground)] hover:bg-[var(--error)] hover:text-white cursor-pointer transition-colors"
    onclick={handleClose}
    data-diagnostic-action="close-window"
    title={closeTitle}
  >
    <svg width="11" height="11" viewBox="0 0 12 12" fill="none">
      <path d="M1 1L11 11M11 1L1 11" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
    </svg>
  </button>
</div>
