export interface LoggingStatusLike {
  port?: string | null;
  active: boolean;
  path: string | null;
  error?: string | null;
}

export function resolveLoggingPort(args: {
  windowPort: string | null;
  autoPort: string | null;
  selectedPort: string;
}): string | null {
  const candidate = args.windowPort ?? args.autoPort ?? args.selectedPort;
  const trimmed = candidate?.trim() ?? '';
  return trimmed.length > 0 ? trimmed : null;
}

export function sanitizePortForFilename(port: string | null): string | null {
  if (!port) return null;
  const trimmed = port.trim();
  if (!trimmed) return null;
  const base = trimmed.split(/[\\/]/).filter(Boolean).at(-1) ?? trimmed;
  const safe = base.replace(/[^A-Za-z0-9_-]/g, '_').replace(/^_+|_+$/g, '');
  return safe.length > 0 ? safe : null;
}

export function buildDefaultLogFileName(port: string | null, now: Date = new Date()): string {
  const pad = (value: number) => String(value).padStart(2, '0');
  const date = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}`;
  const time = `${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
  const safePort = sanitizePortForFilename(port);
  return safePort ? `neoserial_${safePort}_${date}_${time}.log` : `neoserial_${date}_${time}.log`;
}

export function shouldApplyLoggingStatus(incoming: LoggingStatusLike, targetPort: string | null): boolean {
  if (incoming.port == null) return true;
  return targetPort != null && incoming.port === targetPort;
}
