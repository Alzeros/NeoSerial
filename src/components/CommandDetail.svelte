<script lang="ts">
  import { tick, onMount } from 'svelte';
  import { BookOpen, Search, Settings2, X } from 'lucide-svelte';
  import { commandIndex, ensureCommandIndexLoaded } from '$lib/commandIndex.svelte';
  import { cachedSettings, requestSuggestFill, settingsRequest } from '$lib/stores';
  import {
    buildManualEntries,
    displayName,
    docTitle,
    exampleLines,
    searchCommands,
    shortTitle,
    splitSyntax,
    type ManualEntry,
  } from '$lib/suggest';
  import type { ManualCommand } from '$lib/types';

  let searchQuery = $state('');
  let selectedIndex = $state(0);
  // 0=primary,n>0=alsoIn[n-1];选中项变化时复位为 0
  let sourceIndex = $state(0);
  let searchEl: HTMLInputElement | undefined;
  let listEl: HTMLDivElement | undefined;

  const disabledDocIds = $derived(cachedSettings.value?.command_index?.disabled_doc_ids ?? []);
  const manualEntries = $derived(
    buildManualEntries(commandIndex.documents, commandIndex.commands, disabledDocIds),
  );
  const results = $derived(searchCommands(searchQuery, manualEntries));
  const selected = $derived(results[selectedIndex] ?? null);

  const enabledDocCount = $derived(new Set(manualEntries.map((e) => e.primary.document_id)).size);

  function openSuggestSettings() {
    settingsRequest.section = 'extensions';
    settingsRequest.extModule = 'suggest';
  }

  // 空态类型：无索引 / 手册全关 / 无匹配 / 待输入
  const emptyState = $derived.by((): 'no-index' | 'no-docs' | 'no-match' | 'idle' | null => {
    if (results.length) return null;
    if (!commandIndex.commands.length) return 'no-index';
    if (!manualEntries.length) return 'no-docs';
    return searchQuery.trim() ? 'no-match' : 'idle';
  });

  // 结果集变化(新搜索/输入)时选回第一条,来源复位。读 results.length 触发。
  let prevLen = -1;
  $effect(() => {
    const len = results.length;
    if (len !== prevLen) {
      prevLen = len;
      selectedIndex = 0;
      sourceIndex = 0;
    }
  });

  const record = $derived.by((): ManualCommand | null => {
    const s = selected;
    if (!s) return null;
    return sourceIndex === 0 ? s.primary : s.alsoIn[sourceIndex - 1] ?? s.primary;
  });

  async function scrollSelectedIntoView() {
    await tick();
    listEl?.querySelector<HTMLElement>(`[data-idx="${selectedIndex}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  function handleSearchKey(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (!results.length) return;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      selectedIndex = Math.min(selectedIndex + 1, results.length - 1);
      sourceIndex = 0;
      void scrollSelectedIntoView();
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      selectedIndex = Math.max(selectedIndex - 1, 0);
      sourceIndex = 0;
      void scrollSelectedIntoView();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (selected) requestSuggestFill(selected.key);
    }
  }

  function selectRow(i: number) {
    selectedIndex = i;
    sourceIndex = 0;
  }

  // 切到本 tab 时自动聚焦搜索框(便于直接开搜)。
  onMount(() => {
    // 指令查询不受联想开关约束:开了这个面板就得有索引,这个窗口没载过就现载
    ensureCommandIndexLoaded();
    searchEl?.focus();
  });
</script>

<div class="flex flex-col h-full min-h-0">
  <!-- 搜索栏：模糊搜 command/name/summary；内置搜索图标与清空按钮 -->
  <div class="flex items-center px-2 py-2 shrink-0 border-b border-[var(--border)]">
    <div class="cmd-search-box">
      <Search size={14} class="shrink-0 text-[var(--muted-foreground)] opacity-75" />
      <input
        bind:this={searchEl}
        type="text"
        style="flex: 1 1 0%; min-width: 0; height: 100%; border: none; border-radius: 0; background: transparent; padding: 0; box-shadow: none;"
        placeholder="搜索指令、功能或关键词（如 AT+CSQ、MQTT、信号）"
        title="↑↓ 选中，Enter 将指令填入发送框"
        spellcheck="false"
        bind:value={searchQuery}
        onkeydown={handleSearchKey}
      />
      {#if searchQuery}
        <button
          type="button"
          class="flex h-5 w-5 shrink-0 items-center justify-center rounded text-[var(--muted-foreground)] hover:bg-[var(--overlay-hover)] hover:text-[var(--foreground)] cursor-pointer transition-colors"
          title="清空搜索"
          aria-label="清空搜索"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => { searchQuery = ''; searchEl?.focus(); }}
        ><X size={13} /></button>
      {/if}
    </div>
  </div>

  <!-- 结果列表 + 详情:上下堆叠(避免左右分栏在窄面板里挤压),各自独立滚动 -->
  <div class="flex flex-col min-h-0" style="flex: 1 1 0%;">
    {#if results.length}
      <!-- 结果列表:command + 来源徽标 + 中文名,点击选中(不直接填,Enter 或详情里示例才填) -->
      <div bind:this={listEl} class="overflow-y-auto py-1 shrink-0" style="max-height: 42%;" role="listbox" tabindex="-1">
        {#each results as entry, i (entry.key)}
          <div
            role="option"
            aria-selected={i === selectedIndex}
            tabindex="-1"
            data-idx={i}
            class="suggest-row flex items-center gap-2 px-2 cursor-pointer select-none"
            style="height: 30px; font-size: 13px; {i === selectedIndex ? 'background: var(--overlay-hover); box-shadow: inset 2px 0 0 var(--primary);' : ''}"
            onclick={() => selectRow(i)}
          >
            <span class="shrink-0 flex items-center gap-1">
              <span
                class="rounded px-1.5 text-[10px] leading-[16px] whitespace-nowrap overflow-hidden text-ellipsis"
                style="background: var(--border-subtle); color: var(--muted-foreground); max-width: 72px;"
              >{shortTitle(docTitle(commandIndex.documents, entry.primary.document_id))}</span>
              {#if entry.alsoIn.length}
                <!-- 选中前就看得出这条在多本手册里有(选中后详情底部的"也见于"可切换来源) -->
                <span
                  class="text-[10px] leading-[16px]"
                  style="color: var(--muted-foreground);"
                  title="另见 {entry.alsoIn.length} 本手册"
                >+{entry.alsoIn.length}</span>
              {/if}
            </span>
            <span class="truncate" style="font-family: var(--font-mono); color: var(--foreground);">{entry.key}</span>
            <span class="truncate ml-auto text-[12px]" style="color: var(--muted-foreground); max-width: 45%;">{displayName(entry.primary)}</span>
          </div>
        {/each}
      </div>
    {:else if emptyState}
      <div class="flex flex-1 flex-col items-center justify-center px-6 pb-8 text-center select-none">
        <div
          class="mb-3 flex h-10 w-10 items-center justify-center rounded-lg"
          style="background: color-mix(in srgb, var(--foreground) 5%, transparent); color: var(--muted-foreground);"
        >
          {#if emptyState === 'no-match'}
            <Search size={19} strokeWidth={1.75} />
          {:else}
            <BookOpen size={19} strokeWidth={1.75} />
          {/if}
        </div>
        {#if emptyState === 'no-index'}
          <div class="text-[13px] font-medium text-[var(--foreground-secondary)]">尚未加载指令库</div>
          <p class="mt-1.5 max-w-[270px] text-[12px] leading-relaxed text-[var(--muted-foreground)]">
            配置知识库地址并刷新后，可在此检索 AT 指令语法与示例。
          </p>
          <button type="button" class="tool-btn mt-4" onclick={openSuggestSettings}><Settings2 size={13} />配置指令库</button>
        {:else if emptyState === 'no-docs'}
          <div class="text-[13px] font-medium text-[var(--foreground-secondary)]">未启用任何指令手册</div>
          <p class="mt-1.5 max-w-[270px] text-[12px] leading-relaxed text-[var(--muted-foreground)]">
            请在设置中勾选需要参与检索的手册。
          </p>
          <button type="button" class="tool-btn mt-4" onclick={openSuggestSettings}><Settings2 size={13} />选择手册</button>
        {:else if emptyState === 'no-match'}
          <div class="text-[13px] font-medium text-[var(--foreground-secondary)]">未找到匹配的指令</div>
          <p class="mt-1.5 max-w-[270px] text-[12px] leading-relaxed text-[var(--muted-foreground)]">
            请尝试缩短关键词或更换更通用的描述。
          </p>
        {:else}
          <div class="text-[13px] font-medium text-[var(--foreground-secondary)]">检索 AT 指令手册</div>
          <p class="mt-1.5 max-w-[280px] text-[12px] leading-relaxed text-[var(--muted-foreground)]">
            已载入 {enabledDocCount} 本手册 · 共 {manualEntries.length} 条指令，按 Enter 可将选中指令填入发送框。
          </p>
        {/if}
      </div>
    {/if}

    {#if record}
      {@const entry = (selected as ManualEntry)}
      <!-- select-text:语法/参数/示例是要往别处抄的正文(全局默认不可选,见 app.css"文本选中范围")。
           tabindex="-1":点一下后 Ctrl+A 只圈这块(范围逻辑在 App.svelte 的 handleSelectAll) -->
      <div tabindex="-1" class="overflow-y-auto outline-none px-2 py-3 text-[12px] leading-relaxed select-text" style="flex: 1 1 0%; min-height: 0; border-top: 1px solid var(--border); color: var(--foreground);">
        <div class="flex items-baseline gap-2 flex-wrap">
          <span class="text-[14px] font-semibold" style="font-family: var(--font-mono);">{record.command.trim()}</span>
          <span style="color: var(--muted-foreground);">{displayName(record, 60)}</span>
        </div>

        {#if record.syntax.trim()}
          <div class="mt-2 font-medium" style="color: var(--muted-foreground);">语法</div>
          {#each splitSyntax(record.syntax) as line}
            <div class="break-all" style="font-family: var(--font-mono);">{line}</div>
          {/each}
        {/if}

        {#if record.parameters.length}
          <div class="mt-2 font-medium" style="color: var(--muted-foreground);">参数 <span class="font-normal">（* 必选）</span></div>
          <div class="overflow-y-auto" style="max-height: 240px;">
            {#each record.parameters as p}
              <div class="flex gap-2 py-0.5" style="border-top: 1px solid var(--border-subtle);">
                <span class="shrink-0" style="font-family: var(--font-mono); min-width: 96px;">{p.name}{p.required ? ' *' : ''}</span>
                <span class="break-all" style="color: var(--muted-foreground);">{p.description}</span>
              </div>
            {/each}
          </div>
        {/if}

        {#if record.example.trim()}
          <div class="mt-2 font-medium" style="color: var(--muted-foreground);">示例 <span class="font-normal">（点击指令填入发送框）</span></div>
          <div class="flex flex-col gap-0.5 items-start">
            {#each exampleLines(record.example) as ex}
              {#if ex.fillable}
                <!-- 按钮只包会被填入的那段,行首标签("Test Command:")留在按钮外做纯文字:
                     可点范围 = 填入内容,点什么进去什么 -->
                <div class="flex items-baseline gap-1 break-all">
                  {#if ex.prefix}
                    <span class="pl-1.5 shrink-0" style="font-family: var(--font-mono); color: var(--muted-foreground);">{ex.prefix}</span>
                  {/if}
                  <button
                    type="button"
                    class="suggest-example text-left rounded px-1.5 py-0.5 break-all"
                    style="font-family: var(--font-mono); background: var(--border-subtle); color: var(--foreground);"
                    title="填入输入框"
                    onclick={() => {
                      // 详情区可选中(复制语法/示例),拖选恰好落在这个按钮里时不该顺手填进输入框。
                      // 普通单击会先把选区折叠掉,isCollapsed 为真(无 range 也算真),照常填。
                      if (!window.getSelection()?.isCollapsed) return;
                      requestSuggestFill(ex.fill);
                    }}
                  >{ex.fill}</button>
                </div>
              {:else}
                <div class="px-1.5 break-all" style="font-family: var(--font-mono); color: var(--muted-foreground);">{ex.text}</div>
              {/if}
            {/each}
          </div>
        {/if}

        {#if record.summary.trim()}
          <div class="mt-2" style="color: var(--muted-foreground);">{record.summary}</div>
        {/if}

        <div class="mt-2 flex flex-wrap items-center gap-x-2 gap-y-0.5" style="color: var(--muted-foreground);">
          <span>来源：{docTitle(commandIndex.documents, record.document_id)}{record.page_no != null ? ` · 第 ${record.page_no} 页` : ''}</span>
          {#if entry.alsoIn.length}
            <span>也见于：</span>
            {#each [entry.primary, ...entry.alsoIn] as rec, si}
              {#if si !== sourceIndex}
                <button
                  type="button"
                  class="underline decoration-dotted hover:opacity-80"
                  style="color: var(--primary);"
                  onclick={() => (sourceIndex = si)}
                >{docTitle(commandIndex.documents, rec.document_id)}</button>
              {/if}
            {/each}
          {/if}
        </div>
      </div>
    {/if}
  </div>
</div>

<style>
  .cmd-search-box {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 1 1 0%;
    min-width: 0;
    height: 32px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border);
    background: var(--background-input);
    transition: border-color 0.15s ease, box-shadow 0.15s ease;
  }
  .cmd-search-box:focus-within {
    border-color: var(--primary);
    box-shadow: 0 0 0 3px var(--focus-ring);
  }
  .suggest-row:hover {
    background: var(--overlay-hover);
  }
  .suggest-example:hover {
    background: var(--overlay-hover);
  }
</style>
