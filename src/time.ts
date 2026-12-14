/** 时间展示：主界面与桌面小组件共用，避免两处格式不一致。 */

/** 本地时间 "HH:MM:SS" */
export function fmtTime(ts: number) {
  return new Date(ts).toLocaleTimeString("zh-CN", { hour12: false });
}

/**
 * 剩余时长：3天2小时 / 3小时12分 / 12分钟 / 不到1分钟；已过返回 null。
 * 秒级时间戳入参，与额度接口的 resets_at_ts 同源。
 */
export function fmtRemaining(sec: number): string | null {
  if (!(sec > 0)) return null;
  const d = Math.floor(sec / 86400);
  const h = Math.floor((sec % 86400) / 3600);
  const m = Math.floor((sec % 3600) / 60);
  if (d > 0) return `${d}天${h}小时`;
  if (h > 0) return `${h}小时${m}分`;
  if (m > 0) return `${m}分钟`;
  return "不到1分钟";
}

/**
 * 紧凑剩余时长（桌面小组件用）：4h42m / 42m / 3d2h。
 * 小组件一行要放下「名称 + 剩余 + 百分比」，中文单位太占宽度。
 */
export function fmtRemainingShort(sec: number): string | null {
  if (!(sec > 0)) return null;
  const d = Math.floor(sec / 86400);
  const h = Math.floor((sec % 86400) / 3600);
  const m = Math.floor((sec % 3600) / 60);
  if (d > 0) return `${d}d${h}h`;
  if (h > 0) return `${h}h${m}m`;
  return `${Math.max(1, m)}m`;
}
