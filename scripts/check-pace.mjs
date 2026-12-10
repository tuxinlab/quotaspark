// 校验 src/pace.ts 的纯函数（项目无前端测试运行器，用 vite 自带的 esbuild 转译后跑断言）
import { transformWithOxc } from "vite";
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const out = mkdtempSync(join(tmpdir(), "pace-"));
const js = join(out, "pace.mjs");
const ts = readFileSync("src/pace.ts", "utf8");
const { code } = await transformWithOxc(ts, "pace.ts", { lang: "ts" });
writeFileSync(js, code);
const m = await import(pathToFileURL(js).href + `?t=${Date.now()}`);

let failed = 0;
const eq = (name, got, want) => {
  const ok = JSON.stringify(got) === JSON.stringify(want);
  if (!ok) failed++;
  console.log(`${ok ? "✓" : "✗"} ${name}${ok ? "" : `  期望 ${JSON.stringify(want)}，实际 ${JSON.stringify(got)}`}`);
};

const H = 3600_000;
const now = Date.parse("2026-12-10T10:00:00+08:00");

// ── 周期推导 ──
eq("五小时窗口 → 5h", m.tierWindowMs("五小时窗口", now), 5 * H);
eq("本周额度 → 7d", m.tierWindowMs("本周额度", now), 7 * 24 * H);
eq("本期额度 → 不画", m.tierWindowMs("本期额度", now), null);
eq("未知档位 → 不画", m.tierWindowMs("其他", now), null);
// 本月额度：重置在 2026-12-25 → 上月 11-25 到 12-25 = 30 天
eq("本月额度(12-25) → 30 天", m.tierWindowMs("本月额度", Date.parse("2026-12-25T12:00:00+08:00")), 30 * 24 * H);
// 3 月 1 日重置：上月 2 月只有 28 天 → 28 天
eq("本月额度(03-01) → 2 月 28 天", m.tierWindowMs("本月额度", Date.parse("2027-03-01T02:00:00+08:00")), 28 * 24 * H);

// ── 节奏计算：五小时窗口，已过 50%（2.5h 后重置）──
const five = (used, hoursLeft) => ({
  name: "五小时窗口",
  utilization: used,
  resets_at_ts: Math.floor((now + hoursLeft * H) / 1000),
});
eq("50% 时间 + 50% 用量 → 正常", m.computeQuotaPace(five(50, 2.5), { now })?.status, "on_pace");
eq("50% 时间 + 52% 用量 → 仍正常(±2 缓冲)", m.computeQuotaPace(five(52, 2.5), { now })?.status, "on_pace");
eq("50% 时间 + 60% 用量 → 偏快", m.computeQuotaPace(five(60, 2.5), { now })?.status, "ahead");
eq("50% 时间 + 70% 用量 → 极快(≥+20)", m.computeQuotaPace(five(70, 2.5), { now })?.status, "fast");
eq("50% 时间 + 20% 用量 → 宽裕", m.computeQuotaPace(five(20, 2.5), { now })?.status, "behind");
eq("刻度位置 = 已过时间 50%", Math.round(m.computeQuotaPace(five(50, 2.5), { now }).markerPercent), 50);

// ── 边界：不该画刻度 ──
eq("重置时间已过 → null", m.computeQuotaPace(five(50, -1), { now }), null);
eq("无重置时间 → null", m.computeQuotaPace({ name: "五小时窗口", utilization: 50, resets_at_ts: null }, { now }), null);
eq("周期刚开始(剩余=5h) → null", m.computeQuotaPace(five(1, 5), { now }), null);
eq("剩余超过周期(数据异常) → null", m.computeQuotaPace(five(1, 9), { now }), null);
eq("本期额度不画刻度 → null", m.computeQuotaPace({ name: "本期额度", utilization: 15, resets_at_ts: Math.floor((now + 100 * H) / 1000) }, { now }), null);
eq("用量非法 → null", m.computeQuotaPace({ name: "五小时窗口", utilization: NaN, resets_at_ts: Math.floor((now + 2 * H) / 1000) }, { now }), null);

// ── 旧快照不漂移：查询于 1 小时前，此后时间又走了 1 小时 ──
const old = m.computeQuotaPace(five(60, 2.5), { now, queriedAt: now - H });
const fresh = m.computeQuotaPace(five(60, 2.5), { now: now - H });
eq("旧快照按查询时刻算基准", old.elapsedRounded, fresh.elapsedRounded);

// ── 文案 ──
eq("徽标：宽裕", m.paceLabel("behind"), "宽裕");
eq("徽标：极快", m.paceLabel("fast"), "极快");
eq("提示含超出百分点", m.paceHint(m.computeQuotaPace(five(70, 2.5), { now })), "消耗极快：周期已过 50%，用量超出 20 个百分点");

rmSync(out, { recursive: true, force: true });
console.log(`\n${failed ? `✗ ${failed} 项失败` : "全部通过"}`);
process.exit(failed ? 1 : 0);
