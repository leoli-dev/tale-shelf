export function batchChars(n: number, approx = false) {
  return n < 10000
    ? (approx ? "约 " : "") + n.toLocaleString() + " 字"
    : "约 " + Number((n / 10000).toFixed(1)) + " 万字";
}
export function batchTime(s: number) {
  const m = Math.max(1, Math.ceil(s / 60)),
    h = Math.floor(m / 60),
    d = Math.floor(h / 24);
  return d
    ? "约 " + d + " 天 " + (h % 24) + " 小时"
    : h
      ? "约 " + h + " 小时 " + (m % 60) + " 分钟"
      : "约 " + m + " 分钟";
}
export function exclusions(v: { skipped: number; already_queued: number }) {
  return [
    v.skipped ? "已有当前版本音频的 " + v.skipped + " 节跳过" : "",
    v.already_queued
      ? "已在生成队列中的 " + v.already_queued + " 节不重复排队"
      : "",
  ]
    .filter(Boolean)
    .join("；");
}
