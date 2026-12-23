<script lang="ts">
  import { onMount } from 'svelte';
  import { installSequenceFlush } from '$lib/sequenceFlush';
  import { notifyError } from '$lib/notifications.svelte';
  import { getCurrentWebview } from '@tauri-apps/api/webview';
  import { scriptModules, activeScriptModule, activeScriptPage, currentModulePages } from '$lib/stores';
  import { loadSequenceAuto, saveSequenceAuto, onSequenceChanged } from '$lib/tauri';
  import { loadSequenceOnce, initialSequenceBase, sequenceLoadError } from '$lib/startup';
  import type { ScriptModule } from '$lib/types';

  // 无界面、每个串口窗口仅挂载一次。右侧 ScriptSequencer 可随时卸载，
  // 但草稿、防抖保存和跨窗口监听必须一直存在，否则重新展开会用磁盘旧值覆盖草稿。
  let loaded = $state(false);
  let baseJson = '[]';
  let readOnly = false;
  let saveTimer: ReturnType<typeof setTimeout> | null = null;
  let lastPersistedJson: string | null = null;
  let saving: Promise<void> | undefined;
  let disposed = false;
  let reloadId = 0;
  let pendingReload = false;

  function cancelTimer() {
    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = null;
  }

  async function reload(afterConflict = false) {
    const id = ++reloadId;
    const before = JSON.stringify(scriptModules);
    try {
      const { modules, base } = await loadSequenceAuto();
      // 读盘期间又收到新通知/本地编辑时，不用晚到的旧数据覆盖它们。
      if (disposed || id !== reloadId || (!afterConflict && saving) || JSON.stringify(scriptModules) !== before) return;
      baseJson = base;
      if (modules.length > 0 && JSON.stringify(modules) !== before) {
        scriptModules.length = 0;
        scriptModules.push(...modules);
        lastPersistedJson = JSON.stringify(scriptModules);
        activeScriptModule.value = Math.min(activeScriptModule.value, scriptModules.length - 1);
        const pages = currentModulePages();
        activeScriptPage.value = Math.min(activeScriptPage.value, Math.max(0, pages.length - 1));
      }
    } catch (e) {
      notifyError('共享指令读取失败，已保留当前内容', e);
    }
  }

  async function persist(snapshot: string) {
    try {
      const merged = await saveSequenceAuto(JSON.parse(snapshot) as ScriptModule[],
        JSON.parse(baseJson) as ScriptModule[]);
      baseJson = snapshot;
      lastPersistedJson = snapshot;
      if (JSON.stringify(merged) !== snapshot) pendingReload = true;
    } catch (error) {
      notifyError('快捷指令未同步', error);
      // 确认后端已成功另存冲突副本才允许重新加载共享版本。
      if (String(error).includes('本地副本：') && JSON.stringify(scriptModules) === snapshot) {
        await reload(true);
      }
      throw error;
    }
  }

  async function flush() {
    cancelTimer();
    if (!loaded) await loadSequenceOnce();
    if (readOnly) return;
    while (!disposed) {
      if (saving) { await saving; continue; }
      const snapshot = JSON.stringify(scriptModules);
      if (snapshot === lastPersistedJson) break;
      saving = persist(snapshot);
      try { await saving; }
      finally { saving = undefined; }
    }
    if (pendingReload && !disposed) {
      pendingReload = false;
      await reload();
    }
  }

  $effect(() => {
    const json = JSON.stringify(scriptModules);
    if (!loaded || readOnly) return;
    cancelTimer();
    if (json === lastPersistedJson) return;
    saveTimer = setTimeout(() => { void flush().catch(() => {}); }, 800);
  });

  const myLabel = getCurrentWebview().label;
  onMount(() => {
    // 与 main.ts 的预取共享同一 Promise；侧栏显隐不会再次加载磁盘或重置草稿。
    loadSequenceOnce().then((persisted) => {
      if (disposed) return;
      lastPersistedJson = persisted;
      baseJson = initialSequenceBase;
      readOnly = sequenceLoadError !== null;
      if (readOnly) notifyError('快捷指令加载失败，已暂停自动保存', sequenceLoadError);
      loaded = true;
    });
    const removeFlush = installSequenceFlush(flush);
    const unlisten = onSequenceChanged((event) => {
      if (event.source === myLabel || !loaded) return;
      if (saving || JSON.stringify(scriptModules) !== lastPersistedJson) {
        pendingReload = true;
        return;
      }
      void reload();
    });
    return () => {
      disposed = true;
      removeFlush();
      cancelTimer();
      unlisten.then((stop) => stop());
    };
  });
</script>
