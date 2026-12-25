export function formatBytes(bytes: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${unit === 0 ? value : value.toFixed(1)} ${units[unit]}`;
}

export function formatTimestamp(iso: string): string {
  return iso.slice(0, 16).replace('T', ' ');
}

export function formatTimeOnly(iso: string): string {
  return iso.slice(11, 16);
}

export function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}
