export const MAX_NOTIFICATIONS = 3;

export interface Notification {
  id: number;
  kind: 'error' | 'success';
  title: string;
  detail: string;
  count: number;
}

export function normalizeError(error: unknown): string {
  try {
    if (error == null || (typeof error === 'string' && !error.trim())) return '未知错误';
    if (typeof error === 'string') return error;
    if (error instanceof Error) return error.stack || error.message || error.name;
    if (typeof error !== 'object') return String(error);
    const seen = new WeakSet<object>();
    return JSON.stringify(error, (_key, value: unknown) => {
      if (typeof value === 'bigint') return String(value);
      if (value && typeof value === 'object') {
        if (seen.has(value)) return '[Circular]';
        seen.add(value);
        if (value instanceof Error) return { name: value.name, message: value.message, stack: value.stack };
      }
      return value;
    }, 2) || '未知错误';
  } catch {
    try {
      return String(error) || '未知错误';
    } catch {
      return '未知错误';
    }
  }
}

/**
 * 折叠态的一行摘要。结构化错误（JSON 对象）取 `port` 和 `message`：纯文本和堆栈的首行
 * 本身就是原因，而 JSON 的首行只是一个 `{`。
 */
export function summarizeDetail(detail: string): string {
  const text = detail.trim();
  if (text.startsWith('{')) {
    try {
      const parsed: unknown = JSON.parse(text);
      if (parsed !== null && typeof parsed === 'object' && !Array.isArray(parsed)) {
        const record = parsed as Record<string, unknown>;
        const message = typeof record.message === 'string' ? record.message.trim() : '';
        const port = typeof record.port === 'string' ? record.port.trim() : '';
        if (!message) return JSON.stringify(parsed);
        return port && !message.includes(port) ? `${port} · ${message}` : message;
      }
    } catch {
      // 不是 JSON，按纯文本处理
    }
  }
  return text.split('\n').find(line => line.trim())?.trim() ?? '';
}

export function addNotification(items: readonly Notification[], incoming: Omit<Notification, 'count'>): Notification[] {
  const successes = items.filter(item => item.kind === 'success');
  // 成功提示是单槽位的瞬时反馈：最新一条替换旧的，不计数，也不挤掉需要常驻的错误。
  if (incoming.kind === 'success') {
    return [...items.filter(item => item.kind !== 'success'), { ...incoming, count: 1 }];
  }
  const errors = items.filter(item => item.kind === 'error');
  const duplicate = errors.find(item => item.title === incoming.title && item.detail === incoming.detail);
  const next = duplicate
    ? { ...duplicate, count: Math.min(duplicate.count + 1, Number.MAX_SAFE_INTEGER) }
    : { ...incoming, count: 1 };
  return [next, ...errors.filter(item => item.id !== next.id)].slice(0, MAX_NOTIFICATIONS).concat(successes);
}
