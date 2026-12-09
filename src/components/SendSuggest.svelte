<script lang="ts">
  import { tick } from 'svelte';
  import { X } from 'lucide-svelte';
  import { cachedSettings, suggestFillRequest } from '$lib/stores';
  import { commandIndex, ensureCommandIndexLoaded } from '$lib/commandIndex';
  import { sendHistoryRemove } from '$lib/tauri';
  import { notifyError } from '$lib/notifications.svelte';
  import {
    buildManualEntries,
    defaultSuggestLimits,
    displayName,
    docTitle,
    matchSuggestions,
    shortTitle,
    type Suggestion,
    type SuggestLimits,
  } from '$lib/suggest';

  let {
    query,
    hexMode,
    enabled,
    onAccept,
  }: {
    /** 输入框当前文本 */
    query: string;
    /** HEX发送开着 → 不联想 */
    hexMode: boolean;
    /** 设置里的联想总开关 */
    enabled: boolean;
    /** 用户接受一条候选(键盘/点击/示例块):把 text 填进输入框 */
    onAccept: (text: string) => void;
  } = $props();

  // 键盘高亮项;-1 = 无高亮(此时回车照旧发送)。只由键盘改,鼠标悬停不改。
  let highlight = $state(-1);
  // 空输入按 ↑ 弹出的纯历史列表
  let forcedHistory = $state(false);
  // 收起态记的是"针对哪段文本收起":Esc/发送/失焦时记当前文本,接受候选时记将要填入的文本;
  // 文本一变化就自然解除。不用 $effect 监听 query 复位,否则接受候选后会被自己触发重开。
  let dismissedFor = $state<string | null>(null);
  let listEl: HTMLDivElement | undefined;

  // 启用时才把手册索引读进来,关着的窗口不占这几百 KB。
  // 用 $effect 而非 onMount:别的窗口把开关打开时,这个窗口也要跟着补上(幂等,重复调不会重复读)。
  $effect(() => {
    if (enabled) ensureCommandIndexLoaded();
  });

  const disabledDocIds = $derived(cachedSettings.value?.command_index?.disabled_doc_ids ?? []);
  const manualEntries = $derived(buildManualEntries(commandIndex.documents, commandIndex.commands, disabledDocIds));

  // 联想行为(门槛与两类上限)取自设置,缺字段回落到与后端一致的默认值
  const limits = $derived.by((): SuggestLimits => {
    const ci = cachedSettings.value?.command_index;
    return {
      minChars: ci?.suggest_min_chars ?? defaultSuggestLimits.minChars,
      ignoreAtPrefix: ci?.suggest_ignore_at_prefix ?? defaultSuggestLimits.ignoreAtPrefix,
      maxManual: ci?.suggest_max_manual ?? defaultSuggestLimits.maxManual,
      maxHistory: ci?.suggest_max_history ?? defaultSuggestLimits.maxHistory,
    };
  });

  // 空输入按 ↑ 的纯历史列表上限。这是"显式翻历史",不是联想过滤,不受 maxHistory 限制
  // (那个设成 5 的话这里就只能翻 5 条,而历史按留存上限存着几百条);列表本身可滚。
  const FORCED_HISTORY_MAX = 50;

  const matched = $derived.by(() => {
    if (!enabled || hexMode) return { items: [] as Suggestion[], hidden: 0 };
    const q = query.trim();
    if (forcedHistory && q.length === 0) {
      const all = commandIndex.history;
      return {
        items: all.slice(0, FORCED_HISTORY_MAX).map((text) => ({ kind: 'history' as const, text })),
        hidden: Math.max(0, all.length - FORCED_HISTORY_MAX),
      };
    }
    return matchSuggestions(q, manualEntries, commandIndex.history, limits);
  });
  const items = $derived(matched.items);

  // 列表自下而上展示:rank 0(最佳匹配/最近发送的历史)贴着输入框渲染在最下,↑ 从输入框
  // 进入后向上走。内部逻辑(高亮/预览/Tab 兜底)全用 rank 下标,只在渲染这一处反转。
  const rows = $derived(items.map((item, i) => ({ item, i })).reverse());

  const open = $derived(items.length > 0 && query !== dismissedFor);

  // 右栏"点示例填入":nonce 变化即走自己的 accept(填输入框 + 设 dismissedFor 防弹层重开)。
  // 读 nonce 不读 text:accept 内部会改 query 相关态,不与 text 形成环。
  let lastFillNonce = 0;
  $effect(() => {
    const n = suggestFillRequest.nonce;
    if (n !== lastFillNonce) {
      lastFillNonce = n;
      accept(suggestFillRequest.text);
    }
  });

  /** 父组件在输入框 oninput 时调:文本变了,高亮复位。 */
  export function onInput() {
    highlight = -1;
    forcedHistory = false;
  }

  /** 收起,直到文本再变化。父组件在发送成功、输入框失焦时调。 */
  export function dismiss() {
    dismissedFor = query;
    forcedHistory = false;
    highlight = -1;
  }

  function accept(text: string) {
    dismissedFor = text;
    forcedHistory = false;
    highlight = -1;
    onAccept(text);
  }

  function acceptItem(item: Suggestion | undefined) {
    if (!item) return;
    // 手册项填 key(规范大写):primary.command 是原始串,可能带小写/尾随空格
    accept(item.kind === 'history' ? item.text : item.entry.key);
  }

  /** 历史行的 ×:只删这一条,不填入输入框。列表靠后端广播刷新,这里不改弹层状态。 */
  function removeHistory(text: string) {
    sendHistoryRemove(text).catch((e) => {
      console.error('删除发送历史失败:', e);
      notifyError('删除发送历史失败', e);
    });
  }

  async function scrollHighlightIntoView() {
    await tick();
    if (!listEl) return;
    const row = listEl.querySelector<HTMLElement>(`[data-idx="${highlight}"]`);
    if (!row) return;
    // 只动内层列表,不碰外层容器。scrollIntoView 会滚所有祖先,反转+钉底布局下
    // 可能滚到外层 overflow:hidden 而内层滚动条不动,看着像没跟到高亮项。
    const rowRect = row.getBoundingClientRect();
    const listRect = listEl.getBoundingClientRect();
    if (rowRect.top < listRect.top) {
      listEl.scrollTop -= listRect.top - rowRect.top;
    } else if (rowRect.bottom > listRect.bottom) {
      listEl.scrollTop += rowRect.bottom - listRect.bottom;
    }
  }

  // 列表反转后 rank 0(最佳候选)在 DOM 末尾。候选多到溢出时浏览器默认 scrollTop=0 停在顶部
  // (最旧候选),贴输入框的最佳候选被滚出视野。无高亮时把滚动钉到底部:open、候选数
  // (items.length)、高亮清除都会触发重跑;有高亮交给 scrollHighlightIntoView。tick 等 DOM 渲染完再读 scrollHeight。
  $effect(() => {
    void items.length;
    if (open && highlight < 0) {
      void tick().then(() => {
        if (listEl && highlight < 0) listEl.scrollTop = listEl.scrollHeight;
      });
    }
  });

  /** 父组件 handleKeydown 先调这里;返回 true 表示该键已被弹层处理。
   *  无高亮时的回车返回 false → 父组件照旧发送。IME 组合中一律不处理。 */
  export function handleKey(e: KeyboardEvent): boolean {
    if (e.isComposing) return false;
    if (!open) {
      // 输入为空时按 ↑:弹出纯历史列表(最近在前)
      if (e.key === 'ArrowUp' && enabled && !hexMode && query.trim().length === 0 && commandIndex.history.length > 0) {
        e.preventDefault();
        forcedHistory = true;
        dismissedFor = null;
        highlight = -1;
        return true;
      }
      return false;
    }
    switch (e.key) {
      // 弹层在输入框上方(bottom-full)且列表反转(最佳候选贴着输入框):
      // ↑ 是唯一"进入列表"的键,进入即选中贴着输入框的最佳候选,继续 ↑ 向列表上方翻;
      // ↓ 只在高亮列表内向下走(回向输入框方向),无高亮时放行给输入框。
      case 'ArrowDown':
        if (highlight < 0) return false;
        e.preventDefault();
        // 视觉下方 = rank 减小(向贴输入框的最佳候选回);高亮可能因后台刷新越界,先夹回再移
        highlight = Math.max(Math.min(highlight, items.length) - 1, 0);
        scrollHighlightIntoView();
        return true;
      case 'ArrowUp':
        e.preventDefault();
        // 无高亮 → 最佳候选(rank 0,视觉上在最下贴着输入框);继续 ↑ 向视觉上方移动
        highlight = Math.min(highlight + 1, items.length - 1);
        scrollHighlightIntoView();
        return true;
      case 'Enter':
        if (highlight < 0 || highlight >= items.length) return false;
        e.preventDefault();
        acceptItem(items[highlight]);
        return true;
      case 'Tab':
        // Shift+Tab 是反向焦点导航,不劫持
        if (e.shiftKey) return false;
        e.preventDefault();
        acceptItem(items[highlight >= 0 && highlight < items.length ? highlight : 0]);
        return true;
      case 'Escape':
        e.preventDefault();
        dismiss();
        return true;
    }
    return false;
  }

  /** 把候选文本按当前输入切成 [前, 命中, 后],命中段加粗。 */
  function splitMatch(text: string): [string, string, string] {
    const q = query.trim().toUpperCase();
    if (q.length < 2) return [text, '', ''];
    const pos = text.toUpperCase().indexOf(q);
    if (pos < 0) return [text, '', ''];
    return [text.slice(0, pos), text.slice(pos, pos + q.length), text.slice(pos + q.length)];
  }
</script>

{#if open}
  <!-- mousedown 阻止默认:点弹层不让输入框失焦(失焦会收起),点完焦点仍在输入框 -->
  <div
    class="absolute left-0 right-0 bottom-full mb-1 z-[300] overflow-hidden"
    style="background: var(--background-elevated); border: 1px solid var(--border); border-radius: var(--radius); box-shadow: var(--shadow-lg);"
    tabindex="-1"
    onmousedown={(e) => e.preventDefault()}
  >
    <!-- 候选列表:弹层只放列表,详情在右栏 CommandDetail。max-height 放内层使它成为真正的
         滚动容器(外层 overflow:hidden 只管圆角裁剪,不滚);role="listbox" 放这里使 option 行是其直接子元素 -->
    <!-- 被上限挡掉的条数:列表是反转的(最佳候选贴输入框在最下),被挡掉的都是最差那几条,
         所以提示放在弹层最上方。它不是候选项(不进 items、键盘选不到、点不了)。 -->
    {#if matched.hidden > 0}
      <div
        class="px-3 py-1 text-[11px] border-b select-none"
        style="color: var(--muted-foreground); border-color: var(--border-subtle);"
      >还有 {matched.hidden} 条,继续输入以收窄</div>
    {/if}
    <div bind:this={listEl} class="overflow-y-auto py-1" role="listbox" tabindex="-1" style="min-width: 0; max-height: 320px;">
      {#each rows as { item, i } (item.kind === 'history' ? 'h:' + item.text : 'm:' + item.entry.key)}
        {@const text = item.kind === 'history' ? item.text : item.entry.key}
        {@const [before, hit, after] = splitMatch(text)}
        <div
          role="option"
          aria-selected={i === highlight}
          tabindex="-1"
          data-idx={i}
          class="suggest-row flex items-center gap-2 px-3 cursor-pointer select-none"
          style="height: 30px; font-size: 13px; {i === highlight ? 'background: var(--overlay-hover); box-shadow: inset 2px 0 0 var(--primary);' : ''}"
          onclick={() => acceptItem(item)}
        >
          <span class="shrink-0 flex items-center gap-1">
            <span
              class="rounded px-1.5 text-[10px] leading-[16px] whitespace-nowrap overflow-hidden text-ellipsis"
              style="background: var(--border-subtle); color: var(--muted-foreground); max-width: 72px;"
            >{item.kind === 'history' ? '历史' : shortTitle(docTitle(commandIndex.documents, item.entry.primary.document_id))}</span>
            {#if item.kind === 'manual' && item.entry.alsoIn.length}
              <!-- 徽标只报排最前那本手册;同名指令还在别的手册里就标出几本,
                   免得照着这一本的语法发指令却不知道别本写法不同(切换看版本去指令查询 tab) -->
              <span
                class="text-[10px] leading-[16px]"
                style="color: var(--muted-foreground);"
                title="另见 {item.entry.alsoIn.length} 本手册"
              >+{item.entry.alsoIn.length}</span>
            {/if}
          </span>
          <span class="truncate" style="font-family: var(--font-mono); color: var(--foreground);">{before}<b>{hit}</b>{after}</span>
          {#if item.kind === 'history'}
            <!-- 阻止冒泡:点 × 只删除,不触发行的"填入输入框" -->
            <button
              type="button"
              class="remove ml-auto shrink-0 flex items-center justify-center rounded"
              aria-label={`从历史中删除 ${text}`}
              title="从历史中删除"
              onclick={(e) => { e.stopPropagation(); removeHistory(item.text); }}
            ><X size={14} /></button>
          {/if}
          {#if item.kind === 'manual'}
            <span class="truncate ml-auto text-[12px]" style="color: var(--muted-foreground); max-width: 45%;">{displayName(item.entry.primary)}</span>
          {/if}
        </div>
      {/each}
    </div>
  </div>
{/if}

<style>
  .suggest-row:hover {
    background: var(--overlay-hover);
  }
  /* 历史行的 ×:行悬停或键盘高亮时才出现,平时不占视觉 */
  .suggest-row .remove {
    width: 20px;
    height: 20px;
    color: var(--muted-foreground);
    opacity: 0;
    transition: opacity 0.12s ease, color 0.12s ease;
  }
  .suggest-row:hover .remove,
  .suggest-row[aria-selected="true"] .remove {
    opacity: 1;
  }
  .suggest-row .remove:hover {
    color: var(--error);
    background: var(--overlay-hover);
  }
</style>
