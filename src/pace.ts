/**
 * 额度消耗节奏：把「已用百分比」和「时间已经过去多少」放在同一把尺子上比。
 *
 * 进度条上画一条按时间算的基准刻度，用户一眼能看出是不是烧得比时间快：
 * 刻度在进度条右边 = 消耗偏快，左边 = 还宽裕。
 *
 * 算法与分级沿用 cc-switch（MIT，#10388）：±2 个百分点内算持平（5 小时窗口
 * 每 3 分钟就会跳一档，不设缓冲会来回闪），+3~+19 偏快，≥+20 极快。
 */

export type QuotaPaceStatus = "behind" | "on_pace" | "ahead" | "fast";

export interface QuotaPace {
  /** 基准刻度在进度条上的位置（0-100，与已用百分比同向） */
  markerPercent: number;
  /** 取整后的刻度位置，用于文案 */
  markerRounded: number;
  /** 周期已过时间比例（0-100，浮点） */
  elapsedPercent: number;
  /** 周期已过时间取整百分比 */
  elapsedRounded: number;
  /** 已用百分比 − 已过时间百分比：>0 超出时间进度，<0 落后 */
  deltaPercent: number;
  status: QuotaPaceStatus;
}

const HOUR_MS = 60 * 60 * 1000;
const DAY_MS = 24 * HOUR_MS;

/** 持平缓冲：用量与时间进度相差在此百分点内视为正常 */
const PACE_ON_PACE_TOLERANCE = 2;
/** 超出时间进度达到此百分点视为「极快」 */
const PACE_FAST_THRESHOLD = 20;

/**
 * 按档位名推导周期总时长（毫秒）；无法确定时返回 null（不画刻度）。
 *
 * 本工具的档位名是固定几种：
 * - 五小时窗口 → 5 小时
 * - 本周额度 → 7 天
 * - 本月额度 → 自然月（由重置时间倒推，天数 28~31）
 * - 本期额度 → 周期不定（MiMo 月付/年付都有），不画刻度
 */
export function tierWindowMs(tierName: string, resetMs: number): number | null {
  if (tierName === "五小时窗口") return 5 * HOUR_MS;
  if (tierName === "本周额度") return 7 * DAY_MS;
  if (tierName === "本月额度") {
    if (!Number.isFinite(resetMs)) return null;
    // 重置时间是本月某天：上个月同期到本期重置的间隔即周期长度
    const reset = new Date(resetMs);
    const year = reset.getFullYear();
    const month = reset.getMonth();
    const day = reset.getDate();
    const daysThisMonth = new Date(year, month + 1, 0).getDate();
    const daysPrevMonth = new Date(year, month, 0).getDate();
    // 月末续期（如 2 月 28 日）：起始日可能是上月 28~31 号任一天，无法确定
    if (day === daysThisMonth && day < daysPrevMonth) return null;
    return Math.max(daysPrevMonth, day) * DAY_MS;
  }
  return null;
}

/**
 * 计算时间基准刻度。返回 null 表示不该画刻度：
 * - 已用百分比非法
 * - 没有重置时间 / 重置时间已过 / 剩余时间超过整个周期（数据异常）
 * - 周期无法确定（见 tierWindowMs）
 * - 周期刚开始或已完全结束（0%/100%，刻度没有信息量）
 *
 * `now` 与 `queriedAt`：查询结果可能是几分钟前的快照。已过时间算到
 * min(now, queriedAt)，避免旧快照随时间漂移把「超出」慢慢变成「低于」。
 */
export function computeQuotaPace(
  tier: { name: string; utilization: number; resets_at_ts: number | null },
  opts: { now?: number; queriedAt?: number } = {},
): QuotaPace | null {
  const used = tier.utilization;
  if (!Number.isFinite(used) || used < 0) return null;
  const resetMs = (tier.resets_at_ts ?? 0) * 1000;
  if (!resetMs) return null;

  const now = opts.now ?? Date.now();
  if (resetMs <= now) return null;

  const windowMs = tierWindowMs(tier.name, resetMs);
  if (!windowMs || !Number.isFinite(windowMs) || windowMs <= 0) return null;

  const asOf =
    opts.queriedAt && Number.isFinite(opts.queriedAt) && opts.queriedAt > 0
      ? Math.min(now, opts.queriedAt)
      : now;
  const remainingMs = resetMs - asOf;
  if (remainingMs <= 0 || remainingMs >= windowMs) return null;

  const elapsedPercent = ((windowMs - remainingMs) / windowMs) * 100;
  if (!Number.isFinite(elapsedPercent) || elapsedPercent <= 0 || elapsedPercent >= 100) {
    return null;
  }

  const usedRounded = Math.max(0, Math.min(100, Math.round(used)));
  const elapsedRounded = Math.max(0, Math.min(100, Math.round(elapsedPercent)));
  const deltaPercent = usedRounded - elapsedRounded;
  const status: QuotaPaceStatus =
    Math.abs(deltaPercent) <= PACE_ON_PACE_TOLERANCE
      ? "on_pace"
      : deltaPercent >= PACE_FAST_THRESHOLD
        ? "fast"
        : deltaPercent > 0
          ? "ahead"
          : "behind";

  return {
    markerPercent: elapsedPercent,
    markerRounded: elapsedRounded,
    elapsedPercent,
    elapsedRounded,
    deltaPercent,
    status,
  };
}

/** 徽标文案：两三个字，hover 里有完整说明 */
export function paceLabel(status: QuotaPaceStatus): string {
  switch (status) {
    case "behind":
      return "宽裕";
    case "on_pace":
      return "正常";
    case "ahead":
      return "偏快";
    case "fast":
      return "极快";
  }
}

/** 悬停/标题文案：说明时间已过多少、用量偏了多少 */
export function paceHint(pace: QuotaPace): string {
  const elapsed = pace.elapsedRounded;
  switch (pace.status) {
    case "fast":
      return `消耗极快：周期已过 ${elapsed}%，用量超出 ${pace.deltaPercent} 个百分点`;
    case "ahead":
      return `消耗偏快：周期已过 ${elapsed}%，用量超出 ${pace.deltaPercent} 个百分点`;
    case "behind":
      return `消耗宽裕：周期已过 ${elapsed}%，用量落后 ${Math.abs(pace.deltaPercent)} 个百分点`;
    case "on_pace":
      return `消耗正常：周期已过 ${elapsed}%，与时间进度基本持平`;
  }
}
