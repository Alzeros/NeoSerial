<script lang="ts">
  import { Check, ChevronDown, ChevronRight } from 'lucide-svelte';
  import { dismissNotification, notifyError } from '$lib/notifications.svelte';
  import { summarizeDetail, type Notification } from '$lib/notificationModel';
  import CopyFeedback from '$components/ui/CopyFeedback.svelte';

  const TOAST_MS = 2000;
  const FADE_MS = 150;
  const ERROR_MS = 10000;

  let { item }: { item: Notification } = $props();

  let expanded = $state(false);
  let copied = $state(false);
  let leaving = $state(false);
  let timer: ReturnType<typeof setTimeout> | null = null;
  let removal: ReturnType<typeof setTimeout> | null = null;

  // 折叠态只显示一行摘要；完整详情留给展开后。
  const reason = $derived(summarizeDetail(item.detail));
  const summary = $derived(item.detail ? `${item.title} · ${item.detail}` : item.title);

  function stopTimer() {
    if (timer !== null) { clearTimeout(timer); timer = null; }
  }

  // 成功提示：到时先淡出，再从列表移除；悬停期间暂停，移开重新计时。
  function schedule() {
    stopTimer();
    timer = setTimeout(() => {
      timer = null;
      leaving = true;
      removal = setTimeout(() => dismissNotification(item.id), FADE_MS);
    }, TOAST_MS);
  }

  $effect(() => {
    if (item.kind !== 'success') return;
    schedule();
    return () => {
      stopTimer();
      if (removal !== null) { clearTimeout(removal); removal = null; }
    };
  });

  async function copyDetails() {
    copied = false;
    try {
      await navigator.clipboard.writeText(`${item.title}\n${item.detail}`);
      copied = true;
    } catch (error) {
      notifyError('复制错误详情失败', error);
    }
  }
</script>

{#if item.kind === 'success'}
  <div
    data-notification
    data-kind="success"
    class="toast"
    class:leaving
    role="status"
    aria-atomic="true"
    title={summary}
    onpointerenter={stopTimer}
    onpointerleave={() => { if (!leaving) schedule(); }}
  >
    <span class="toast-icon"><Check size={14} /></span>
    <strong>{item.title}</strong>
    {#if item.detail}
      <span class="sep" aria-hidden="true">·</span>
      <span class="detail">{item.detail}</span>
    {/if}
  </div>
{:else}
  <div data-notification data-kind="error" class="card" class:expanded role="alert" aria-atomic="true" style="--countdown: {ERROR_MS}ms">
    {#key item.count}
      <span class="countdown" aria-hidden="true" onanimationend={() => dismissNotification(item.id)}></span>
    {/key}
    <div class="row">
      <button
        data-notification-toggle
        class="toggle"
        aria-expanded={expanded}
        title={expanded ? '收起详情' : '展开完整详情'}
        onclick={() => expanded = !expanded}
      >
        <strong>{item.title}</strong>
        {#if reason}
          <span class="sep" aria-hidden="true">·</span>
          <span class="reason" title={reason}>{reason}</span>
        {/if}
        {#if item.count > 1}<span class="repeat-count" aria-label={`重复 ${item.count} 次`}>×{item.count}</span>{/if}
        <span class="chevron" aria-hidden="true">
          {#if expanded}<ChevronDown size={14} />{:else}<ChevronRight size={14} />{/if}
        </span>
      </button>
      <button class="dismiss" aria-label="关闭通知" title="关闭通知" onclick={() => dismissNotification(item.id)}>×</button>
    </div>
    {#if expanded}
      <pre>{item.detail}</pre>
      <button class="copy" data-copy-details onclick={copyDetails}>
        <CopyFeedback label="复制详情" copied={copied} />
      </button>
    {/if}
  </div>
{/if}

<style>
  .toast, .card {
    pointer-events: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--background-elevated);
    color: var(--foreground);
    box-shadow: var(--shadow-md);
    font-size: 12px;
    line-height: 1.5;
  }
  strong { flex: none; font-weight: 600; }
  .sep { flex: none; color: var(--muted-foreground); }
  .detail, .reason {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--foreground-secondary);
  }

  /* 成功提示：单行，右下角，约 2 秒后淡出 */
  .toast {
    display: flex;
    align-items: center;
    gap: 6px;
    max-width: 100%;
    padding: 6px 10px;
    animation: toast-in 150ms ease-out;
    transition: opacity 150ms ease;
  }
  .toast.leaving { opacity: 0; }
  .toast-icon { display: inline-flex; flex: none; color: var(--rx); }

  /* 错误卡：折叠单行，点击展开详情 */
  .card {
    position: relative;
    isolation: isolate;
    overflow: hidden;
    padding: 4px 6px 4px 10px;
    border-left: 3px solid var(--error);
  }
  /* 倒计时：整张卡片的底纹从右往左排空，到时关闭；悬停或展开时暂停 */
  .countdown {
    position: absolute;
    inset: 0;
    z-index: -1;
    background: color-mix(in srgb, var(--error) 12%, transparent);
    transform-origin: left center;
    animation: countdown var(--countdown) linear forwards;
    pointer-events: none;
  }
  .card:hover .countdown, .card.expanded .countdown { animation-play-state: paused; }
  @keyframes countdown {
    from { transform: scaleX(1); }
    to { transform: scaleX(0); }
  }
  .row { display: flex; align-items: center; gap: 4px; min-width: 0; }
  button { cursor: pointer; border-radius: var(--radius-sm); }
  button:hover { background: var(--overlay-hover); }
  button:focus-visible { outline: 2px solid var(--primary); outline-offset: 2px; }
  .toggle {
    display: flex;
    flex: 1 1 auto;
    align-items: center;
    gap: 6px;
    min-width: 0;
    padding: 2px 4px;
    text-align: left;
  }
  .repeat-count { flex: none; color: var(--muted-foreground); white-space: nowrap; }
  .chevron { display: inline-flex; flex: none; margin-left: auto; color: var(--muted-foreground); }
  .dismiss { flex: none; width: 24px; height: 20px; font-size: 16px; line-height: 1; color: var(--muted-foreground); }
  pre {
    margin: 4px 4px 0;
    max-height: 160px;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font: inherit;
    color: var(--foreground-secondary);
  }
  .copy { display: block; margin: 2px 4px 0 auto; padding: 0 4px; color: var(--foreground-secondary); font-size: 11px; }

  @keyframes toast-in {
    from { opacity: 0; transform: translateY(4px); }
    to { opacity: 1; transform: none; }
  }
  @media (prefers-reduced-motion: reduce) {
    .toast { animation: none; transition: none; }
  }
</style>
