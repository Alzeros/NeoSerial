<script lang="ts">
  import { notifications } from '$lib/notifications.svelte';
  import NotificationCard from './NotificationCard.svelte';

  // 宿主是日志数据区上的浮层：自身不接收鼠标，只有卡片可点，不挡日志的滚动、框选和右键。
  let { searchOpen = false, followVisible = false }: { searchOpen?: boolean; followVisible?: boolean } = $props();

  const errors = $derived(notifications.items.filter(item => item.kind === 'error'));
  const success = $derived(notifications.items.find(item => item.kind === 'success') ?? null);
</script>

<section data-notifications class="notification-host" class:search-open={searchOpen} aria-label="操作通知">
  {#if errors.length > 0}
    <div class="error-stack">
      {#each errors as item (item.id)}
        <NotificationCard {item} />
      {/each}
    </div>
  {/if}
  {#if success}
    <div class="toast-slot" class:above-follow={followVisible}>
      <NotificationCard item={success} />
    </div>
  {/if}
</section>

<style>
  .notification-host {
    position: absolute;
    inset: 0;
    z-index: 30;
    pointer-events: none;
  }
  .error-stack, .toast-slot {
    position: absolute;
    right: 16px;
    width: min(460px, calc(100% - 32px));
  }
  /* 右上角：搜索栏打开时整体下移，让开它的浮层；窗口很矮时在区域内滚动，不压到下方面板 */
  .error-stack {
    top: 8px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-height: calc(100% - 16px);
    overflow-y: auto;
  }
  .notification-host.search-open .error-stack { top: 48px; max-height: calc(100% - 56px); }
  /* 右下角：与日志行同一条右边界和底边界；停止跟随时上移，让开「回到最新」按钮 */
  .toast-slot { bottom: 16px; display: flex; justify-content: flex-end; }
  .toast-slot.above-follow { bottom: 56px; }
</style>
