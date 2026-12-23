<script lang="ts">
  import { onMount } from 'svelte';
  import { ChevronDown, ChevronRight } from 'lucide-svelte';
  import { flushAllSequences } from '$lib/sequenceFlush';
  import { interfaceStatus, openNativeInterface, openUrl, type InterfaceStatus } from '$lib/tauri';

  let { dirty = false }: { dirty?: boolean } = $props();
  let info = $state<InterfaceStatus>();
  let message = $state('');
  let pending = $state(false);
  let confirmed = $state('');
  let detailsOpen = $state(false);
  const releases = 'https://github.com/Alzeros/NeoSerial/releases';

  async function refresh() {
    try {
      info = await interfaceStatus();
      confirmed = '';
      message = '';
    } catch (error) { message = String(error); }
  }
  onMount(() => { void refresh(); });

  async function launch(keep = false, releaseId?: string) {
    if (pending) return;
    pending = true;
    try {
      const current = await interfaceStatus();
      info = current;
      if (!current.compatible) {
        await openUrl(releases);
        message = '请选择 NeoSerial-GPUI 的 x64 安装包，安装后点击「重新检测」。';
        return;
      }
      if (dirty) {
        message = '请先保存或取消设置修改。';
        return;
      }
      if (current.busy) {
        message = '正在连接、发送文件或执行序列，请完成后再切换。';
        return;
      }
      const ports = current.ports.join('、');
      if (!keep && ports && (confirmed !== ports || !releaseId || releaseId !== current.release_id)) {
        confirmed = current.release_id ? ports : '';
        message = current.release_id
          ? '切换将断开 ' + ports + ' 并退出经典版。需要保留连接时请选择「同时打开」。'
          : '如需在原生版使用 ' + ports + '，请先在经典版断开。也可保留连接并打开原生版。';
        return;
      }
      message = keep ? '正在打开…' : '正在等待原生版就绪…';
      await flushAllSequences();
      await openNativeInterface(keep, releaseId);
      message = keep ? '已请求打开原生版。当前连接和 MCP 服务保持不变。' : '切换成功，正在退出经典版。';
      confirmed = '';
    } catch (error) { message = String(error); }
    finally { pending = false; }
  }
</script>

<section class="w-full rounded-lg border border-[var(--border)] p-3 text-left" aria-label="界面版本">
  <div class="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
    <div class="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
      <h2 class="text-[13px] font-semibold">原生版 GPUI</h2>
      <span class="text-[11px] text-[var(--muted-foreground)]">
        {#if info?.compatible}已安装 v{info.version}
        {:else if info?.version}v{info.version} 需升级
        {:else if info}未安装
        {:else}正在检测…{/if}
      </span>
    </div>
    <button class="shrink-0 rounded px-1 py-0.5 text-xs text-[var(--primary)] hover:bg-[var(--overlay-hover)]" disabled={pending} onclick={refresh}>重新检测</button>
  </div>
  <p class="mt-1 text-xs leading-5 text-[var(--muted-foreground)]">Rust 原生界面，无需 WebView2。</p>
  <div class="mt-2 flex flex-wrap items-center gap-2">
    <button class="btn btn-primary text-xs" disabled={pending || !info} onclick={() => launch(false, confirmed ? info?.release_id ?? undefined : undefined)}>
      {confirmed ? '断开并切换' : info?.compatible ? '切换至原生版' : '获取原生版'}
    </button>
    {#if info?.compatible}
      <button class="btn btn-secondary text-xs" disabled={pending} onclick={() => launch(true)}>同时打开</button>
    {/if}
    {#if confirmed}<button class="btn btn-secondary text-xs" onclick={() => { confirmed = ''; message = ''; }}>取消</button>{/if}
    {#if info?.compatible || info?.notice}
      <button type="button" class="ml-auto inline-flex shrink-0 items-center gap-1 rounded px-1 py-1 text-xs text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)]"
        aria-expanded={detailsOpen} aria-controls="interface-switch-details" onclick={() => { detailsOpen = !detailsOpen; }}>
        {#if detailsOpen}<ChevronDown size={12} />{:else}<ChevronRight size={12} />{/if}
        {info?.notice ? (info.shared ? '切换说明与迁移记录' : '查看共享状态') : '切换说明'}
      </button>
    {/if}
  </div>
  {#if message}<div class="mt-2 text-xs leading-5" role="status">{message}</div>{/if}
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
