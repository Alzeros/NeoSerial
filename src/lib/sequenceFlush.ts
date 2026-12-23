import { emit, listen } from '@tauri-apps/api/event';
import { getAllWindows, getCurrentWindow } from '@tauri-apps/api/window';

let flush: (() => Promise<void>) | undefined;
export function installSequenceFlush(handler: () => Promise<void>) {
  flush = handler;
  const label = getCurrentWindow().label;
  const unsubscribe = listen<{ id: string }>('flush-shared-drafts', async ({ payload }) => {
    try {
      await handler();
      await emit('shared-draft-saved', { id: payload.id, label });
    } catch (error) {
      await emit('shared-draft-saved', { id: payload.id, label, error: String(error) });
    }
  });
  return () => {
    flush = undefined;
    void unsubscribe.then(remove => remove());
  };
}

export async function flushSequence() {
  await flush?.();
}

// 设置是独立 WebView，收到全部串口窗口的保存确认后才允许切换。
export async function flushAllSequences() {
  const windows = await getAllWindows();
  const waiting = new Set(windows.map(w => w.label).filter(label => label === 'main' || label.startsWith('win-')));
  if (!waiting.size) return;
  const id = crypto.randomUUID();
  let done!: () => void;
  let fail!: (reason: unknown) => void;
  const saved = new Promise<void>((resolve, reject) => { done = resolve; fail = reject; });
  const remove = await listen<{ id: string; label: string; error?: string }>('shared-draft-saved', ({ payload }) => {
    if (payload.id !== id || !waiting.delete(payload.label)) return;
    if (payload.error) fail(payload.error);
    else if (!waiting.size) done();
  });
  const timer = setTimeout(() => fail('部分窗口尚未完成保存，请稍后再试。'), 6000);
  try {
    await Promise.all([emit('flush-shared-drafts', { id }), saved]);
  } finally {
    clearTimeout(timer);
    remove();
  }
}
