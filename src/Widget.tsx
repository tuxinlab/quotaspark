import { useCallback, useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type ProviderCard, type QuotaTier } from "./api";
import { fmtRemaining, fmtTime } from "./time";
import { useThemeSync } from "./theme";
import "./Widget.css";

/**
 * 桌面小组件：只显示各供应商套餐的「五小时窗口」用量。
 *
 * 交互约定：
 * - 点行 → 打开主窗口；右上角「主界面」同效
 * - 行内 ↻ → 单独刷新该供应商额度
 * - 标题条可拖动移动窗口，位置由后端持久化
 *
 * 刻意不显示周/月档与余额：小组件的定位是「瞟一眼五小时窗口还剩多少」，
 * 信息一多就失去扫视价值。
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

function WidgetRow({ card }: { card: ProviderCard }) {
  const [busy, setBusy] = useState(false);
  const tier = fiveHourTier(card);
  const pct = tier ? Math.min(100, Math.max(0, tier.utilization)) : 0;
  const remaining =
    tier?.resets_at_ts != null ? fmtRemaining(tier.resets_at_ts - Date.now() / 1000) : null;
  const hot = pct >= 90;

  const open = () => {
    api.openMainWindow().catch(() => {});
  };

  const refresh = async (e: React.MouseEvent) => {
    e.stopPropagation();
    if (busy) return;
    setBusy(true);
    try {
      await api.queryQuota(card.id);
    } catch {
      /* 失败由后端写日志，小组件不弹错误 */
    } finally {
      setBusy(false);
    }
  };

  const status = tier
    ? remaining
      ? `剩余${remaining}`
      : "窗口已重置"
    : card.quota?.ok
      ? "无五小时窗口"
      : card.quota
        ? "查询失败"
        : "未查询";

  return (
    <div
      className="w-row"
      data-testid="widget-row"
      data-name={card.name}
      role="button"
      tabIndex={0}
      title={`${card.name}：点击打开主窗口`}
      onClick={open}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          open();
        }
      }}
    >
      <div className="w-row-head">
        <span className="w-name">{card.name}</span>
        <span className={hot ? "w-pct hot" : "w-pct"}>
          {tier ? `${tier.utilization.toFixed(0)}%` : "—"}
        </span>
      </div>
      <div className="w-bar">
        <div className={hot ? "w-fill hot" : "w-fill"} style={{ width: `${pct}%` }} />
      </div>
      <div className="w-sub">
        <span>{status}</span>
        <button
          className="w-refresh"
          data-testid="widget-refresh"
          title="刷新该供应商额度"
          disabled={busy}
          onClick={refresh}
        >
          {busy ? "···" : "↻"}
        </button>
      </div>
    </div>
  );
}

export default function Widget() {
  const [cards, setCards] = useState<ProviderCard[]>([]);
  const [error, setError] = useState("");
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

  // 只列「有五小时窗口」的供应商：supports_auto_empty 正是这个判定
  // （按量计费只能查到余额、没有窗口，列出来只会显示「无五小时窗口」）。
  // 注意不能用 supports_quota：它对按量计费也为 true。
  const shown = cards.filter((c) => c.supports_auto_empty);
  const latest = shown.reduce<number>((acc, c) => Math.max(acc, c.quota?.ts ?? 0), 0);

  return (
    <div className="w-root" data-testid="widget-root">
      <div className="w-card">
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
          <button
            className="w-open"
            data-testid="widget-open"
            title="打开额度火花主窗口"
            onClick={() => api.openMainWindow().catch(() => {})}
          >
            主界面
          </button>
        </div>

        <div className="w-body">
          {error && <div className="w-empty">{error}</div>}
          {!error && !shown.length && <div className="w-empty">还没有可查询额度的供应商</div>}
          {shown.map((c) => (
            <WidgetRow key={c.id} card={c} />
          ))}
        </div>

        <div className="w-foot">
          <span>{latest > 0 ? `更新于 ${fmtTime(latest)}` : "尚无额度数据"}</span>
        </div>
      </div>
    </div>
  );
}
