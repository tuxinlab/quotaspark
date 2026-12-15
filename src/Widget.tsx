import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type ProviderCard, type QuotaTier } from "./api";
import { fmtRemainingShort, fmtTime } from "./time";
import { useThemeSync } from "./theme";
import "./Widget.css";

/**
 * 桌面小组件：每个供应商一行，右侧用圆环显示各档位已用百分比。
 *
 * 一行里最多三个圆环（五小时窗口 = 5h、本周 = 周、本月 = 月），
 * 圆环中心是已用百分比数字、环下是档位短标签；鼠标悬停圆环看重置时间
 * 与剩余时长。没有进度条，也没有悬浮展开——所有档位一眼可见。
 * 刷新收进标题栏（一次刷全部），需要看细节就点开主界面。
 * 窗口高度随内容自适应（见底部的 ResizeObserver）。
 */

/** 每 30 秒重渲染：让「剩余多久重置」保持新鲜 */
function useTicker(active: boolean) {
  const [, setTick] = useState(0);
  useEffect(() => {
    if (!active) return;
    const id = window.setInterval(() => setTick((n) => n + 1), 30_000);
    return () => window.clearInterval(id);
  }, [active]);
}

/** 档位短标签：小组件里只放得下两三个字 */
const TIER_SHORT: Record<string, string> = {
  "五小时窗口": "5h",
  "本周额度": "周",
  "本月额度": "月",
  "本期额度": "期",
};

export function tierShortName(name: string): string {
  return TIER_SHORT[name] ?? name.replace("额度", "").slice(0, 2);
}

/** 圆环下方标签：明确写出「5h圆环」「周圆环」「月圆环」 */
export function tierRingLabel(name: string): string {
  return `${tierShortName(name)}圆环`;
}

/** 取五小时窗口档；没有该档的供应商（按量计费）在小组件里不显示 */
export function fiveHourTier(card: ProviderCard): QuotaTier | null {
  return card.quota?.ok
    ? (card.quota.tiers.find((t) => t.name === "五小时窗口") ?? null)
    : null;
}

/** 该供应商查到的全部档位（按后端给出的顺序：5h → 周 → 月） */
export function cardTiers(card: ProviderCard): QuotaTier[] {
  return card.quota?.ok ? card.quota.tiers : [];
}

const RING_R = 13;
const RING_C = 2 * Math.PI * RING_R;

/**
 * 圆环固定槽位：5h / 周 / 月。
 * 不同供应商档位数不同（有的只有 5h+周，有的 5h+周+月），固定槽位才能让
 * 同一档位在各行上下对齐；缺的档位留一个同宽空位占位（不画圆）。
 * 「本期额度」（MiMo，周期不定）放进「月」这一列。
 */
const RING_SLOTS: string[][] = [["五小时窗口"], ["本周额度"], ["本月额度", "本期额度"]];

/** 单个档位的圆环：已用比例画弧，中心是百分比，环下是短标签 */
function TierRing({ tier }: { tier: QuotaTier }) {
  const pct = Math.min(100, Math.max(0, tier.utilization));
  const hot = pct >= 90;
  const remaining =
    tier.resets_at_ts != null ? fmtRemainingShort(tier.resets_at_ts - Date.now() / 1000) : null;
  const hint = `${tier.name}：已用 ${tier.utilization.toFixed(0)}%${
    remaining ? `，剩余${remaining}` : ""
  }${tier.resets_at ? `，${tier.resets_at} 重置` : ""}`;
  return (
    <div
      className={hot ? "w-tier hot" : "w-tier"}
      data-testid="widget-tier"
      data-tier={tier.name}
      title={hint}
    >
      <div className="w-ring-wrap">
        <svg className="w-ring" viewBox="0 0 32 32" aria-hidden>
          <circle className="w-ring-bg" cx="16" cy="16" r={RING_R} />
          {pct > 0 && (
            <circle
              className="w-ring-fg"
              cx="16"
              cy="16"
              r={RING_R}
              strokeDasharray={RING_C}
              strokeDashoffset={RING_C * (1 - pct / 100)}
            />
          )}
        </svg>
        <span className="w-ring-pct">{pct.toFixed(0)}</span>
      </div>
      <span className="w-tier-label">{tierRingLabel(tier.name)}</span>
    </div>
  );
}

function WidgetRow({ card }: { card: ProviderCard }) {
  const tiers = cardTiers(card);
  const five = fiveHourTier(card);
  const pct = five ? Math.min(100, Math.max(0, five.utilization)) : 0;
  const remaining =
    five?.resets_at_ts != null ? fmtRemainingShort(five.resets_at_ts - Date.now() / 1000) : null;
  const hot = pct >= 90;

  const open = () => {
    api.openMainWindow().catch(() => {});
  };

  // 五小时窗口的重置倒计时放在名称下方；没有该档就没有这行小字
  const status = five ? (remaining ?? "已重置") : "";

  const aria =
    tiers.length > 0
      ? `${card.name}：${tiers
          .map(t => `${tierShortName(t.name)}已用 ${t.utilization.toFixed(0)}%`)
          .join("，")}`
      : `${card.name}：无额度数据`;

  return (
    <div
      className="w-row"
      data-testid="widget-row"
      data-name={card.name}
      role="button"
      tabIndex={0}
      aria-label={`${aria}（点击打开主界面）`}
      onClick={open}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          open();
        }
      }}
    >
      <div className="w-main">
        <span className="w-name">{card.name}</span>
        {status && <span className={hot ? "w-sub hot" : "w-sub"}>{status}</span>}
      </div>
      <div className="w-tiers">
        {RING_SLOTS.map((names, i) => {
          const tier = tiers.find((t) => names.includes(t.name));
          return tier ? (
            <TierRing key={i} tier={tier} />
          ) : (
            // 固定槽位占位：保持同档位在各行纵向对齐
            <span key={i} className="w-tier-slot" aria-hidden />
          );
        })}
        {/* 兜底：新增的未知档位不吞掉，接在固定槽位后面 */}
        {tiers
          .filter((t) => !RING_SLOTS.some((names) => names.includes(t.name)))
          .map((t) => (
            <TierRing key={t.name} tier={t} />
          ))}
      </div>
    </div>
  );
}

export default function Widget() {
  const [cards, setCards] = useState<ProviderCard[]>([]);
  const [error, setError] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const cardRef = useRef<HTMLDivElement>(null);
  useTicker(cards.length > 0);
  useThemeSync();

  const refresh = useCallback(async () => {
    try {
      setCards(await api.getProviders());
      setError("");
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    refresh();
    const un = api.onChanged(refresh);
    return () => {
      un.then((f) => f());
    };
  }, [refresh]);

  // 只列「有五小时窗口」的供应商：supports_auto_empty 正是这个判定
  // （按量计费只能查到余额、没有窗口，列出来只会显示「无五小时窗口」）。
  // 注意不能用 supports_quota：它对按量计费也为 true。
  const withWindow = cards.filter((c) => c.supports_auto_empty);
  // 查不到额度的（接口临时失败 / Key 不对）不进列表：小窗只有几行的空间，
  // 半屏都是「查询失败」纯属噪音。数量放进标题栏角标，点开主界面看详情。
  // 有档位就显示（极少数只有月档的供应商也让它出现，给一个圆环）。
  const shown = withWindow.filter((c) => cardTiers(c).length > 0);
  const failedCount = withWindow.length - shown.length;
  const latest = shown.reduce<number>((acc, c) => Math.max(acc, c.quota?.ts ?? 0), 0);

  // 一次刷全部（标题栏的 ↻）：并发查，结果由后端 emit 回来
  const refreshAll = async () => {
    if (refreshing) return;
    setRefreshing(true);
    try {
      await Promise.allSettled(withWindow.map((c) => api.queryQuota(c.id)));
    } finally {
      setRefreshing(false);
    }
  };

  // 拖动结束保存位置：用窗口的 onMoved 事件（原生拖动期间 WebView 收不到
  // mousemove，靠 DOM 事件会漏）。保存节流到最多每 500ms 一次。
  useEffect(() => {
    const win = (() => {
      try {
        return getCurrentWindow();
      } catch {
        return null;
      }
    })();
    if (!win) return;
    let lastSave = 0;
    let saving = false;
    let un: (() => void) | undefined;
    win
      .onMoved(() => {
        if (saving || Date.now() - lastSave < 500) return;
        saving = true;
        lastSave = Date.now();
        api
          .saveWidgetPos()
          .catch(() => {})
          .finally(() => {
            saving = false;
          });
      })
      .then((f) => {
        un = f;
      })
      .catch(() => {});
    return () => un?.();
  }, []);

  // 高度自适应：卡片是 auto 高度，窗口跟着内容伸缩。
  // 宽度固定（268 逻辑 px，见 widget.rs）——按内容测宽在多语言/字体回退下
  // 容易算偏（canvas 与 DOM 的字体解析不一致，实测会一路撑到上限），
  // 而小窗本来就不该随名字长短变化。
  // 内容区有 max-height，行太多时内部滚动而不是把窗口拉满屏幕。
  useEffect(() => {
    const el = cardRef.current;
    if (!el) return;
    let lastH = 0;
    let timer: number | undefined;
    const apply = () => {
      // root 上下 padding 各 6px = 12；card 自成一块，量它即可
      const wantH = Math.ceil(el.getBoundingClientRect().height + 12);
      if (Math.abs(wantH - lastH) < 1) return;
      lastH = wantH;
      window.clearTimeout(timer);
      // 等布局稳定一帧再改窗口，避免拖动/滚动时抖动
      timer = window.setTimeout(
        () => api.resizeWidget(wantH).catch(() => {}),
        80,
      );
    };
    const ro = new ResizeObserver(apply);
    ro.observe(el);
    return () => {
      ro.disconnect();
      window.clearTimeout(timer);
    };
  }, []);

  return (
    <div className="w-root" data-testid="widget-root">
      <div className="w-card" ref={cardRef}>
        {/* 标题条就是拖动区（data-tauri-drag-region 由 Tauri 注入脚本处理；
            按钮是 clickable 元素，不会被误当作拖动区） */}
        <div className="w-head" data-tauri-drag-region>
          <svg className="w-mark" viewBox="0 0 24 24" fill="none" aria-hidden>
            <path
              d="M12.2 2c.4 3.4-.9 5.2-2.6 7C7.9 10.8 6 12.8 6 15.7a6 6 0 0 0 12 0c0-2.3-1-4.1-2.3-5.7-.6 1.1-1.4 1.9-2.4 2.3.4-3.5-.2-7-1.1-10.3z"
              fill="currentColor"
            />
          </svg>
          <span className="w-title" data-tauri-drag-region>
            五小时额度
          </span>
          {failedCount > 0 && (
            <span
              className="w-warn"
              data-testid="widget-failed-count"
              title={`${failedCount} 家供应商查不到额度，点开主界面查看原因`}
            >
              {failedCount} 未查到
            </span>
          )}
          <button
            className="w-icon"
            data-testid="widget-refresh"
            title={latest > 0 ? `刷新额度（上次 ${fmtTime(latest)}）` : "刷新额度"}
            disabled={refreshing}
            onClick={refreshAll}
          >
            {refreshing ? "·" : "↻"}
          </button>
          <button
            className="w-icon"
            data-testid="widget-open"
            title="打开额度火花主窗口"
            onClick={() => api.openMainWindow().catch(() => {})}
          >
            ⤢
          </button>
        </div>

        <div className="w-body">
          {error && <div className="w-empty">{error}</div>}
          {!error && !withWindow.length && (
            <div className="w-empty">还没有可查询额度的供应商</div>
          )}
          {!error && withWindow.length > 0 && !shown.length && (
            <div className="w-empty">额度查询失败，点标题栏 ↻ 重试</div>
          )}
          {shown.map((c) => (
            <WidgetRow key={c.id} card={c} />
          ))}
        </div>
      </div>
    </div>
  );
}
