import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type ProviderCard, type QuotaTier } from "./api";
import { fmtRemainingShort, fmtTime } from "./time";
import { useThemeSync } from "./theme";
import "./Widget.css";

/**
 * 桌面小组件：只显示各供应商套餐的「五小时窗口」用量。
 *
 * 刻意做轻：一行一个供应商（名称 + 剩余时长 + 百分比），
 * 下面一条 2px 进度条，没有分隔线、没有底栏、没有逐行刷新按钮——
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

/** 取五小时窗口档；没有该档的供应商（按量计费）在小组件里不显示 */
export function fiveHourTier(card: ProviderCard): QuotaTier | null {
  return card.quota?.ok
    ? (card.quota.tiers.find((t) => t.name === "五小时窗口") ?? null)
    : null;
}

/**
 * 其余档位（本周额度 / 本月额度 / 本期额度）。
 *
 * 默认不显示，悬浮某一行时才在行内展开——小组件的定位是「瞟一眼五小时」，
 * 周/月是偶尔想确认的次要信息。按「排除五小时」而不是列举名称：不同供应商
 * 的档位组合不一样（智谱只有本周、火山有本周+本月、MiMo 是本期）。
 */
export function extraTiers(card: ProviderCard): QuotaTier[] {
  if (!card.quota?.ok) return [];
  return card.quota.tiers.filter((t) => t.name !== "五小时窗口");
}

function MoreRow({ tier }: { tier: QuotaTier }) {
  const pct = Math.min(100, Math.max(0, tier.utilization));
  const remaining =
    tier.resets_at_ts != null ? fmtRemainingShort(tier.resets_at_ts - Date.now() / 1000) : null;
  return (
    <div className="w-more-row">
      <span className="w-more-name">{tier.name.replace("额度", "")}</span>
      <span className="w-more-rest">{remaining ?? ""}</span>
      <span className={pct >= 90 ? "w-more-pct hot" : "w-more-pct"}>{pct.toFixed(0)}%</span>
    </div>
  );
}

function WidgetRow({ card }: { card: ProviderCard }) {
  const [hover, setHover] = useState(false);
  const tier = fiveHourTier(card);
  const extras = extraTiers(card);
  // 悬浮展开：只有真存在周/月档位才展开，否则保持安静（不显示“无”）
  const showMore = hover && extras.length > 0;
  const pct = tier ? Math.min(100, Math.max(0, tier.utilization)) : 0;
  const remaining =
    tier?.resets_at_ts != null ? fmtRemainingShort(tier.resets_at_ts - Date.now() / 1000) : null;
  const hot = pct >= 90;

  const open = () => {
    api.openMainWindow().catch(() => {});
  };

  // 百分比与剩余时长都拿不到时（查不到额度）给一句短提示，不占两行
  const status = tier
    ? remaining ?? "已重置"
    : card.quota?.ok
      ? "无窗口"
      : card.quota
        ? "查询失败"
        : "未查询";

  // 不再挂原生 title：浏览器提示框会盖住悬浮展开的周/月档，且现在悬浮本身
  // 已经给出了完整信息（主界面仍是点击打开）。无障碍用 aria-label。
  const aria = tier
    ? `${card.name}：五小时窗口已用 ${tier.utilization.toFixed(0)}%${
        tier.resets_at ? `，${tier.resets_at} 重置` : ""
      }`
    : `${card.name}：${status}`;

  return (
    <div
      className="w-row"
      data-testid="widget-row"
      data-name={card.name}
      role="button"
      tabIndex={0}
      aria-label={`${aria}（点击打开主界面）`}
      onClick={open}
      onMouseEnter={() => setHover(true)}
      onMouseLeave={() => setHover(false)}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          open();
        }
      }}
    >
      <div className="w-line">
        <span className="w-name">{card.name}</span>
        <span className={tier ? "w-rest" : "w-rest dim"}>{status}</span>
        <span className={hot ? "w-pct hot" : "w-pct"}>{tier ? `${pct.toFixed(0)}%` : "—"}</span>
      </div>
      {/* 有数据才画进度条：空轨道在无数据的行上会被误看成行分隔线 */}
      {tier && (
        <div className="w-track">
          <div className={hot ? "w-fill hot" : "w-fill"} style={{ width: `${pct}%` }} />
        </div>
      )}
      {showMore && (
        <div className="w-more" data-testid="widget-more">
          {extras.map((t) => (
            <MoreRow key={t.name} tier={t} />
          ))}
        </div>
      )}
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
  const shown = withWindow.filter((c) => fiveHourTier(c) !== null);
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
