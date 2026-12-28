<script module lang="ts">
  import { cachedSettings, hexCompact } from '$lib/stores';
  import { patchSettings } from '$lib/tauri';

  let saveSeq = 0;
  let saveTail: Promise<unknown> = Promise.resolve();

  function persistHexCompact(next: boolean) {
    const seq = ++saveSeq;
    hexCompact.value = next;
    const task = saveTail.then(() => patchSettings({ ui: { hex_compact: next } }));
    saveTail = task.catch(() => {});
    void task
      .then((saved) => {
        if (seq === saveSeq) {
          cachedSettings.value = saved;
          hexCompact.value = Boolean(saved.ui?.hex_compact);
        }
      })
      .catch((error) => {
        console.error('保存 Hex 格式设置失败:', error);
        if (seq === saveSeq) {
          hexCompact.value = Boolean(cachedSettings.value?.ui?.hex_compact);
        }
      });
  }
</script>

<script lang="ts">
  let {
    testId = 'hex-format-toggle',
    onchange,
  }: {
    testId?: string;
    onchange?: (compact: boolean) => void;
  } = $props();

  function select(compact: boolean) {
    if (hexCompact.value === compact) return;
    persistHexCompact(compact);
    onchange?.(compact);
  }
</script>

<div
  role="group"
  aria-label="Hex 字节分隔格式"
  data-hex-format-toggle={testId}
  class="hex-seg inline-flex h-6 shrink-0 items-center rounded-md border p-0.5 font-mono text-[11px] font-medium leading-none"
>
  <button
    type="button"
    data-hex-compact="false"
    aria-pressed={!hexCompact.value}
    title="带空格显示并复制（如 AA 55）"
    class="hex-seg-item inline-flex h-full items-center justify-center rounded-[4px] px-1.5 transition-colors cursor-pointer"
    class:active={!hexCompact.value}
    onclick={() => select(false)}
  >AA 55</button>
  <button
    type="button"
    data-hex-compact="true"
    aria-pressed={hexCompact.value}
    title="无空格连续 Hex 显示并复制（如 AA55）"
    class="hex-seg-item inline-flex h-full items-center justify-center rounded-[4px] px-1.5 transition-colors cursor-pointer"
    class:active={hexCompact.value}
    onclick={() => select(true)}
  >AA55</button>
</div>

<style>
  .hex-seg {
    border-color: var(--border);
    background: var(--border-subtle);
    gap: 1px;
  }
  .hex-seg-item {
    color: var(--muted-foreground);
    background: transparent;
    white-space: nowrap;
  }
  .hex-seg-item:hover:not(.active) {
    color: var(--foreground);
  }
  .hex-seg-item.active {
    color: var(--primary);
    background: var(--background-elevated);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08);
  }
  .hex-seg-item:focus-visible {
    outline: 1.5px solid var(--primary);
    outline-offset: -1px;
  }
</style>
