import { useEffect, useRef, useState } from "react";
import { api, type ExtrasSettings } from "./api";

/**
 * 顶栏「小组件与刷新」设置面板。
 *
 * 两块设置：
 * 1. 桌面小组件——开启后在桌面右上角出现一个只显示五小时额度的小窗，
 *    可置顶、可拖到任意位置；关掉即销毁窗口。
 * 2. 额度自动刷新——默认关闭。开启后按设定间隔（5~1440 分钟）后台重查所有
 *    支持额度的供应商，避免默认产生周期性请求。
 *
 * 浮层沿用 SchedRow 的「document 级 mousedown 点外关闭」，不用 fixed 遮罩
 * （卡片区有 transform 曾把 fixed 包含块劫持，见 AGENTS.md）。
 */

const PRESET_MINUTES = [10, 15, 30, 60, 120, 240];

export default function ExtrasPanel({ onNotice }: { onNotice: (msg: string) => void }) {
  const [open, setOpen] = useState(false);
  const [s, setS] = useState<ExtrasSettings | null>(null);
  const [busy, setBusy] = useState(false);
  const [draftMinutes, setDraftMinutes] = useState("30");
  const wrapRef = useRef<HTMLDivElement>(null);

  const load = () =>
    api
      .getExtrasSettings()
      .then((v) => {
        setS(v);
        setDraftMinutes(String(v.auto_refresh_minutes));
      })
      .catch(() => {});

  useEffect(() => {
    load();
  }, []);

  useEffect(() => {
    if (!open) return;
    load();
    const onDown = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [open]);

  const toggleWidget = async () => {
    if (!s || busy) return;
    const next = !s.widget_enabled;
    setBusy(true);
    try {
      await api.setWidgetEnabled(next);
      setS({ ...s, widget_enabled: next });
      onNotice(
        next
          ? "桌面小组件已开启：桌面右上角显示五小时额度，点击可打开主界面"
          : "桌面小组件已关闭",
      );
    } catch (e) {
      onNotice(`小组件设置失败：${e}`);
    } finally {
      setBusy(false);
    }
  };

  const togglePinned = async () => {
    if (!s || busy) return;
    const next = !s.widget_pinned;
    setBusy(true);
    try {
      await api.setWidgetPinned(next);
      setS({ ...s, widget_pinned: next });
    } catch (e) {
      onNotice(`置顶设置失败：${e}`);
    } finally {
      setBusy(false);
    }
  };

  const toggleAutoRefresh = async () => {
    if (!s || busy) return;
    const next = !s.auto_refresh_enabled;
    const minutes = Number(draftMinutes) || s.auto_refresh_minutes;
    setBusy(true);
    try {
      const applied = await api.setAutoRefresh(next, minutes);
      setS({ ...s, auto_refresh_enabled: next, auto_refresh_minutes: applied });
      setDraftMinutes(String(applied));
      onNotice(next ? `额度自动刷新已开启：每 ${applied} 分钟刷新一次` : "额度自动刷新已关闭");
    } catch (e) {
      onNotice(`自动刷新设置失败：${e}`);
    } finally {
      setBusy(false);
    }
  };

  /** 改间隔：已开启时立即生效（后端会清掉上次时刻，下一 tick 就刷） */
  const applyMinutes = async (minutes: number) => {
    if (!s || busy) return;
    const clamped = Math.min(s.refresh_max_minutes, Math.max(s.refresh_min_minutes, minutes));
    setDraftMinutes(String(clamped));
    if (clamped === s.auto_refresh_minutes) return;
    setBusy(true);
    try {
      const applied = await api.setAutoRefresh(s.auto_refresh_enabled, clamped);
      setS({ ...s, auto_refresh_minutes: applied });
      setDraftMinutes(String(applied));
    } catch (e) {
      onNotice(`自动刷新间隔设置失败：${e}`);
    } finally {
      setBusy(false);
    }
  };

  const enabledCount = s?.auto_refresh_enabled ? 1 : 0;

  return (
    <div className="extras-wrap" ref={wrapRef}>
      <button
        className={s?.widget_enabled || enabledCount ? "toggle-on" : ""}
        data-testid="extras-btn"
        title="桌面小组件与额度自动刷新"
        onClick={() => setOpen((v) => !v)}
      >
        小组件／刷新
      </button>
      {open && (
        <div className="tpl-menu extras-pop" data-testid="extras-pop">
          {!s ? (
            <div className="extras-loading">读取设置…</div>
          ) : (
            <>
              <section className="extras-sec">
                <div className="extras-sec-head">
                  <h4>桌面小组件</h4>
                  <button
                    className={"mini-toggle" + (s.widget_enabled ? " on" : "")}
                    data-testid="widget-toggle"
                    disabled={busy}
                    onClick={toggleWidget}
                  >
                    {s.widget_enabled ? "已开启" : "已关闭"}
                  </button>
                </div>
                <p className="extras-desc">
                  桌面右上角显示一个只含五小时额度的小窗，点击可打开主界面、右上角 ↻
                  刷新额度。按量计费（只有余额）的供应商不显示。
                </p>
                {s.widget_enabled && (
                  <div className="extras-row">
                    <label className="switch">
                      <input
                        type="checkbox"
                        checked={s.widget_pinned}
                        data-testid="widget-pinned"
                        onChange={togglePinned}
                      />
                      窗口置顶
                    </label>
                    <button
                      className="mini-btn"
                      data-testid="widget-reset-pos"
                      onClick={() =>
                        api
                          .resetWidgetPos()
                          .then(() => onNotice("小组件已挪回桌面右上角"))
                          .catch((e) => onNotice(`移动失败：${e}`))
                      }
                    >
                      重置位置
                    </button>
                  </div>
                )}
              </section>

              <section className="extras-sec">
                <div className="extras-sec-head">
                  <h4>额度自动刷新</h4>
                  <button
                    className={"mini-toggle" + (s.auto_refresh_enabled ? " on" : "")}
                    data-testid="auto-refresh-toggle"
                    disabled={busy}
                    onClick={toggleAutoRefresh}
                  >
                    {s.auto_refresh_enabled ? "已开启" : "已关闭"}
                  </button>
                </div>
                <p className="extras-desc">
                  后台按间隔重查所有供应商额度，主界面与小组件都会跟着更新。
                  会周期性请求供应商接口，默认关闭，需要时再开。
                </p>
                <div className="extras-row">
                  <span className="sched-label">刷新间隔</span>
                  <select
                    className="sched-select"
                    data-testid="refresh-interval"
                    value={PRESET_MINUTES.includes(Number(draftMinutes)) ? draftMinutes : "custom"}
                    onChange={(e) => {
                      if (e.target.value === "custom") return;
                      applyMinutes(Number(e.target.value));
                    }}
                  >
                    {PRESET_MINUTES.map((m) => (
                      <option key={m} value={m}>
                        {m < 60 ? `${m} 分钟` : `${m / 60} 小时`}
                      </option>
                    ))}
                    <option value="custom">自定义…</option>
                  </select>
                  <input
                    className="extras-minutes"
                    data-testid="refresh-minutes"
                    type="number"
                    min={s.refresh_min_minutes}
                    max={s.refresh_max_minutes}
                    value={draftMinutes}
                    onChange={(e) => setDraftMinutes(e.target.value)}
                    onBlur={() => applyMinutes(Number(draftMinutes) || s.auto_refresh_minutes)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") applyMinutes(Number(draftMinutes) || s.auto_refresh_minutes);
                    }}
                  />
                  <span className="extras-unit">分钟</span>
                </div>
                <p className="extras-note">
                  可设 {s.refresh_min_minutes}~{s.refresh_max_minutes} 分钟；
                  上次刷新结果见活动日志。
                </p>
              </section>
            </>
          )}
        </div>
      )}
    </div>
  );
}
