<script lang="ts">
  import { onMount } from 'svelte';
  import { flushAllSequences } from '$lib/sequenceFlush';
  import { interfaceStatus, openNativeInterface, openUrl, type InterfaceStatus } from '$lib/tauri';

  let { dirty = false }: { dirty?: boolean } = $props();
  let info = $state<InterfaceStatus>();
  let message = $state('');
  let pending = $state(false);
  let confirmed = $state('');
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

<section class="mt-4 w-full max-w-[360px] rounded-lg border border-[var(--border)] p-4 text-left" aria-label="界面版本">
  <div class="flex items-center justify-between gap-2">
    <strong class="text-[13px] font-semibold">界面版本 · 经典版 Tauri</strong>
    <button class="text-xs text-[var(--primary)]" disabled={pending} onclick={refresh}>重新检测</button>
  </div>
  <p class="my-2 text-xs leading-5 text-[var(--muted-foreground)]">
    {#if info?.compatible}
      原生版 GPUI {info.version} 已安装。{info.shared ? '两版共用快捷指令、模板、历史和串口偏好。' : ''}
    {:else if info?.version}
      已检测到原生版 {info.version}，请升级到 0.4.0 或更高版本以共享数据。
    {:else if info}
      未检测到原生版。安装后可随时切回经典版。
    {:else}
      正在检测原生版…
    {/if}
  </p>
  {#if info?.compatible}
    <p class="mb-2 text-xs leading-5 text-[var(--muted-foreground)]">切换会退出经典版，由原生版接管 MCP。若同时打开，MCP 仍由先启动服务的版本提供。</p>
  {/if}
  {#if info?.notice}<p class="mb-2 text-xs leading-5">{info.notice}</p>{/if}
  <div class="flex items-center gap-3">
    <button class="btn btn-secondary text-[13px]" disabled={pending || !info} onclick={() => launch(false, confirmed ? info?.release_id ?? undefined : undefined)}>
      {confirmed ? '断开并切换' : info?.compatible ? '切换至原生版' : '获取原生版'}
    </button>
    {#if info?.compatible}
      <button class="btn btn-secondary text-[13px]" disabled={pending} onclick={() => launch(true)}>同时打开</button>
    {/if}
    {#if confirmed}<button class="text-xs" onclick={() => { confirmed = ''; message = ''; }}>取消</button>{/if}
  </div>
  {#if message}<div class="mt-2 text-xs leading-5" role="status">{message}</div>{/if}
</section>
