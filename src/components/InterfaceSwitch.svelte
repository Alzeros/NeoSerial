<script lang="ts">
  import { onMount } from 'svelte';
  import { ChevronDown, ChevronRight } from 'lucide-svelte';
  import { flushAllSequences } from '$lib/sequenceFlush';
  import { interfaceStatus, openNativeInterface, openUrl, type InterfaceStatus } from '$lib/tauri';

  let { dirty = false }: { dirty?: boolean } = $props();
  let info = $state<InterfaceStatus>();
  let message = $state('');
  let pending = $state(false);
  let confirming = $state(false);
  let confirmPorts = $state('');
  let confirmReleaseId = $state<string | undefined>(undefined);
  let detailsOpen = $state(false);
  const releases = 'https://github.com/Alzeros/NeoSerial/releases';

  function resetConfirm() {
    confirming = false;
    confirmPorts = '';
    confirmReleaseId = undefined;
  }

  async function refresh() {
    try {
      info = await interfaceStatus();
      resetConfirm();
      message = '';
    } catch (error) { message = String(error); }
  }
  onMount(() => { void refresh(); });

  async function launch(keep = false) {
    if (pending) return;
    pending = true;
    try {
      const current = await interfaceStatus();
      info = current;
      if (!current.compatible) {
        resetConfirm();
        await openUrl(releases);
        message = '请选择 NeoSerial-GPUI 的 x64 安装包，安装后点击「重新检测」。';
        return;
      }
      if (dirty) {
        resetConfirm();
        message = '请先保存或取消设置修改。';
        return;
      }
      if (current.busy) {
        resetConfirm();
        message = '正在连接、发送文件或执行序列，请完成后再切换。';
        return;
      }
      const ports = current.ports.join('、');
      if (!keep) {
        const nextReleaseId = current.release_id ?? undefined;
        if (ports && !nextReleaseId) {
          resetConfirm();
          message = ports + ' 仍在使用。请先停止记录、重连或断开串口，也可以选择「同时打开」。';
          return;
        }
        if (!confirming || confirmPorts !== ports || confirmReleaseId !== nextReleaseId) {
          confirming = true;
          confirmPorts = ports;
          confirmReleaseId = nextReleaseId;
          message = ports
            ? '将断开 ' + ports + ' 并退出经典版，由原生版接管 MCP 服务。如需保留连接请选「同时打开」。'
            : '将保存草稿并退出经典版，由原生版接管 MCP 服务。';
          return;
        }
      }
      const releaseId = keep ? undefined : confirmReleaseId;
      message = keep ? '正在打开…' : '正在等待原生版就绪…';
      await flushAllSequences();
      await openNativeInterface(keep, releaseId);
      message = keep ? '已请求打开原生版。当前连接和 MCP 服务保持不变。' : '切换成功，正在退出经典版。';
      resetConfirm();
    } catch (error) { message = String(error); }
    finally { pending = false; }
  }
</script>

<section class="w-full rounded-lg border border-[var(--border)] p-3 text-left" aria-label="界面版本">
  <div class="flex items-center justify-between gap-2">
    <h2 class="text-xs font-medium text-[var(--muted-foreground)]">界面版本</h2>
    <button class="shrink-0 rounded px-1 py-0.5 text-xs text-[var(--primary)] hover:bg-[var(--overlay-hover)]" disabled={pending} onclick={refresh}>重新检测</button>
  </div>
  <div class="mt-2 grid grid-cols-2 gap-2.5">
    <div
      class="rounded-md border border-[var(--primary)] px-2.5 py-2"
      style="background: color-mix(in srgb, var(--primary) 6%, transparent);"
    >
      <div class="flex flex-wrap items-center justify-between gap-x-1.5 gap-y-0.5">
        <span class="text-[13px] font-semibold text-[var(--foreground)]">经典版 Tauri</span>
        <span
          class="rounded px-1.5 py-0.5 text-[10px] font-medium leading-none"
          style="background: color-mix(in srgb, var(--primary) 14%, transparent); color: var(--primary);"
        >当前使用</span>
      </div>
      <div class="mt-1.5 space-y-0.5 text-[11px] leading-4 text-[var(--muted-foreground)]">
        <p><span class="text-[var(--foreground)] opacity-75">优点</span> 界面成熟，细节与兼容性更稳</p>
        <p><span class="text-[var(--foreground)] opacity-75">不足</span> 依赖 WebView2，内存占用偏高</p>
      </div>
    </div>
    <div class="rounded-md border border-[var(--border)] px-2.5 py-2">
      <div class="flex flex-wrap items-center justify-between gap-x-1.5 gap-y-0.5">
        <span class="text-[13px] font-medium text-[var(--muted-foreground)]">原生版 GPUI</span>
        <span class="text-[11px] leading-4 text-[var(--muted-foreground)]">
          {#if info?.compatible}已安装 v{info.version}
          {:else if info?.version}v{info.version} 需升级
          {:else if info}未安装
          {:else}检测中…{/if}
        </span>
      </div>
      <div class="mt-1.5 space-y-0.5 text-[11px] leading-4 text-[var(--muted-foreground)]">
        <p><span class="text-[var(--foreground)] opacity-75">优点</span> Rust 原生界面，无需 WebView2</p>
        <p><span class="text-[var(--foreground)] opacity-75">不足</span> 架构较新，部分细节仍在完善</p>
      </div>
    </div>
  </div>
  {#if message}
    <div class="mt-2.5 border-t border-[var(--border)] pt-2 text-xs leading-5 text-[var(--foreground)]" role="status">{message}</div>
  {/if}
  <div class="mt-2.5 flex flex-wrap items-center gap-2">
    {#if confirming}
      <button class="btn btn-primary text-xs" disabled={pending} onclick={() => launch(false)}>
        {confirmPorts ? '断开并切换' : '确认切换'}
      </button>
      <button class="btn btn-secondary text-xs" disabled={pending} onclick={() => launch(true)}>同时打开</button>
      <button class="btn btn-secondary text-xs" disabled={pending} onclick={() => { resetConfirm(); message = ''; }}>取消</button>
    {:else}
      <button class="btn btn-secondary text-xs" disabled={pending || !info} onclick={() => launch(false)}>
        {info?.compatible ? '切换至原生版' : '获取原生版'}
      </button>
      {#if info?.compatible}
        <button class="btn btn-secondary text-xs" disabled={pending} onclick={() => launch(true)}>同时打开</button>
      {/if}
    {/if}
    {#if info?.compatible || info?.notice}
      <button type="button" class="ml-auto inline-flex shrink-0 items-center gap-1 rounded px-1 py-1 text-xs text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)]"
        aria-expanded={detailsOpen} aria-controls="interface-switch-details" onclick={() => { detailsOpen = !detailsOpen; }}>
        {#if detailsOpen}<ChevronDown size={12} />{:else}<ChevronRight size={12} />{/if}
        {info?.notice ? (info.shared ? '切换说明与迁移记录' : '查看共享状态') : '切换说明'}
      </button>
    {/if}
  </div>
  <div id="interface-switch-details" hidden={!detailsOpen}>
    {#if detailsOpen}
      <div class="mt-2 space-y-1 border-t border-[var(--border)] pt-2 text-xs leading-5 text-[var(--muted-foreground)]">
        {#if info?.compatible}
          <p>切换会退出当前版，由目标版接管 MCP。同时打开时，MCP 仍由先启动服务的版本提供。</p>
          {#if info.shared}<p>两版共用快捷指令、模板、发送历史和串口偏好。</p>{/if}
        {/if}
        {#if info?.notice}<p>{info.notice}</p>{/if}
      </div>
    {/if}
  </div>
</section>
