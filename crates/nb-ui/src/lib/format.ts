// Numbers and times as the pages show them.

/** "just now", "4 min", "2 h 5 min". */
export function duration(ms: number): string {
  const m = Math.floor(ms / 60_000);
  if (m < 1) return "just now";
  if (m < 60) return `${m} min`;
  return `${Math.floor(m / 60)} h ${m % 60} min`;
}

/** "just now", "4 min ago", "at 14:05" for anything older than an hour. */
export function ago(t_ms: number, now = Date.now()): string {
  const d = now - t_ms;
  if (d < 45_000) return "just now";
  if (d < 3_600_000) return `${Math.round(d / 60_000)} min ago`;
  return "at " + new Date(t_ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

/** "42 B", "56 KB", "1.4 MB". */
export function size(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  if (bytes < 1_000_000) return `${Math.round(bytes / 1000)} KB`;
  return `${(bytes / 1_000_000).toFixed(1)} MB`;
}
