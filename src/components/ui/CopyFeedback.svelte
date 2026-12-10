<script lang="ts">
  import { Check, Copy } from 'lucide-svelte';
  let { label = '复制', copied = false, icon = false, size = 13 }: {
    label?: string; copied?: boolean; icon?: boolean; size?: number;
  } = $props();
</script>

<span class="copy-feedback" data-copy-feedback data-copied={copied} role="status" aria-live="polite" aria-atomic="true">
  <span class="copy-label" class:concealed={copied} aria-hidden={copied}>{#if icon}<Copy {size} />{/if}{label}</span>
  <span class="copy-success" class:revealed={copied} aria-hidden={!copied}><Check {size} />已复制</span>
</span>

<style>
  .copy-feedback { display: inline-grid; vertical-align: middle; }
  .copy-label, .copy-success { grid-area: 1 / 1; display: inline-flex; align-items: center; gap: 5px; white-space: nowrap; justify-self: center; align-self: center; }
  .copy-label.concealed { visibility: hidden; }
  .copy-success { gap: 4px; visibility: hidden; color: var(--primary); }
  .copy-success.revealed { visibility: visible; animation: copy-confirm 140ms ease-out; }
  @keyframes copy-confirm { from { opacity: 0; } to { opacity: 1; } }
  @media (prefers-reduced-motion: reduce) {
    .copy-success.revealed { animation: none; }
  }
</style>
