/**
 * 全面端到端测试：通过 CDP 附加到应用的 WebView2，模拟真实用户操作。
 * 覆盖：页面加载、主题、同步、供应商增删改查、卡片拖拽排序、高级配置（团队版条件字段）、
 * 调度（模板/chips 增改删/开关）、激活失败路径、额度查询成功+失败路径、
 * 支持性标记、开机自启、桌面小组件与额度自动刷新、自定义确认弹窗、审计日志。
 *
 * 运行前提：应用以 WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9222" 启动。
 * 用法：node scripts/e2e.mjs
 */
import { chromium } from "playwright-core";
import { mkdirSync } from "node:fs";
import { readFile } from "node:fs/promises";

const CDP = process.env.E2E_CDP ?? "http://127.0.0.1:9222";
const SHOT_DIR = "e2e-artifacts";
mkdirSync(SHOT_DIR, { recursive: true });

const TEST_NAME = "测试-勿动E2E";
const testCard = page => page.locator(`[data-testid="provider-card"][data-name="${TEST_NAME}"]`);
const zhipuCard = page => page.locator('[data-testid="provider-card"][data-name="智谱"]');
// chips 定位必须限定在测试卡内——其它卡片（如用户自己的智谱）也有各自的定时 chips
const testChips = page => testCard(page).locator('[data-testid="time-chips"] .chip');

/** 读日志文本。日志面板可收起（localStorage 持久化），收起时先展开再读 */
async function logText() {
  const toggle = page.getByTestId("logs-toggle");
  if ((await toggle.innerText()).includes("展开")) {
    await toggle.click();
    await page.waitForTimeout(150);
  }
  return page.getByTestId("log-list").innerText();
}

const results = [];
let page;

/** 步骤开始前清场：关掉遗留的弹窗 / 浮层（点左上角纯遮罩区域），避免点击被拦截 */
async function dismissOverlays() {
  for (let i = 0; i < 4; i++) {
    if (await page.locator(".tpl-backdrop").count()) {
      await page.mouse.click(8, 8);
      await page.waitForTimeout(250);
    }
    const mask = page.locator(".modal-mask");
    if (!(await mask.count())) break;
    const cancel = mask.getByRole("button", { name: /取消|关闭/ }).first();
    if (await cancel.count()) {
      await cancel.click().catch(() => {});
    } else {
      await page.mouse.click(8, 8);
    }
    await page.waitForTimeout(300);
  }
}

async function step(name, fn) {
  try {
    await dismissOverlays();
    await fn();
    results.push({ name, ok: true });
    console.log(`  ✓ ${name}`);
  } catch (e) {
    results.push({ name, ok: false, error: String(e).slice(0, 300) });
    console.log(`  ✗ ${name}: ${String(e).slice(0, 300)}`);
    try {
      await page.screenshot({ path: `${SHOT_DIR}/fail-${results.length}.png` });
    } catch {}
  }
}

const browser = await chromium.connectOverCDP(CDP);
const context = browser.contexts()[0];
/** 主窗口：URL 不带 window=widget（小组件是同一 dev 地址加 query，必须排除） */
const isMainPage = p => p.url().includes("localhost:1420") && !p.url().includes("window=widget");
const isWidgetPage = p => p.url().includes("window=widget");
page =
  context.pages().find(isMainPage) ??
  (await context.newPage().then(async p => {
    await p.goto("http://localhost:1420");
    return p;
  }));

console.log(`已连接：${page.url()}`);

/* ── 1. 页面基础 ─────────────────────────────────────────── */

await step("页面加载：品牌标题与供应商卡片渲染", async () => {
  await page.getByTestId("theme-toggle").waitFor({ timeout: 5000 });
  if (!(await page.locator("h1", { hasText: "额度火花" }).count())) throw new Error("标题缺失");
  const cards = await page.locator('[data-testid="provider-card"]').count();
  if (cards < 1) throw new Error("没有任何供应商卡片（请先确认已同步过 cc-switch）");
});

await step("【自清理】删除上次运行残留的测试供应商（如有）", async () => {
  for (let i = 0; i < 6; i++) {
    const leftovers = page.locator('[data-testid="provider-card"][data-name^="测试-"]');
    if (!(await leftovers.count())) return;
    await leftovers.first().getByTestId("delete-btn").click();
    await page.getByTestId("confirm-ok").click();
    await page.waitForTimeout(600);
  }
  if (await page.locator('[data-testid="provider-card"][data-name^="测试-"]').count())
    throw new Error("残留测试供应商清理失败");
});

await step("【主题】跟随系统→深→浅循环，data-theme 实际变化并恢复原模式", async () => {
  const modeBefore = await page.evaluate(() => localStorage.getItem("qs-theme"));
  const themeBefore = await page.evaluate(() => document.documentElement.dataset.theme);
  let themeAfter = themeBefore;
  for (let i = 0; i < 3 && themeAfter === themeBefore; i++) {
    await page.getByTestId("theme-toggle").click();
    await page.waitForTimeout(350);
    themeAfter = await page.evaluate(() => document.documentElement.dataset.theme);
  }
  if (themeBefore === themeAfter) throw new Error("主题未变化");
  await page.screenshot({ path: `${SHOT_DIR}/01-theme-${themeAfter}.png` });
  for (let i = 0; i < 3; i++) {
    const mode = await page.evaluate(() => localStorage.getItem("qs-theme"));
    if (mode === modeBefore) break;
    await page.getByTestId("theme-toggle").click();
    await page.waitForTimeout(250);
  }
  if ((await page.evaluate(() => localStorage.getItem("qs-theme"))) !== modeBefore)
    throw new Error("模式未恢复");
});

await step("【日志面板】上缘拖动调高 → 双击复位 → 收起/展开，状态持久化", async () => {
  const panel = page.getByTestId("logs-panel");
  const rz = page.getByTestId("logs-resizer");
  // 日志面板默认收起（收起时拖动条不存在），先展开再做拖动测试
  const toggle0 = page.getByTestId("logs-toggle");
  if ((await toggle0.innerText()).includes("展开")) {
    await toggle0.click();
    await page.waitForTimeout(200);
  }
  const startH = (await panel.boundingBox()).height;
  const box = await rz.boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + 4);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2, box.y - 110, { steps: 10 });
  await page.mouse.up();
  await page.waitForTimeout(250);
  const draggedH = (await panel.boundingBox()).height;
  if (draggedH < startH + 60) throw new Error(`拖动未调高：${startH} → ${draggedH}`);
  if ((await page.evaluate(() => localStorage.getItem("qs-logs-h"))) !== String(Math.round(draggedH)))
    throw new Error("拖动后高度未持久化到 localStorage");

  // 拖动后面板上移，拖动条也跟着上移：双击必须重新取位置
  const moved = await rz.boundingBox();
  await page.mouse.dblclick(moved.x + moved.width / 2, moved.y + 4);
  await page.waitForTimeout(250);
  const resetH = (await panel.boundingBox()).height;
  if (Math.abs(resetH - 176) > 2) throw new Error(`双击未复位：${resetH}`);

  await page.getByTestId("logs-toggle").click();
  await page.waitForTimeout(200);
  if (await page.getByTestId("log-list").isVisible()) throw new Error("收起后日志列表仍可见");
  if ((await page.evaluate(() => localStorage.getItem("qs-logs-collapsed"))) !== "1")
    throw new Error("收起状态未持久化");
  const collapsedH = (await panel.boundingBox()).height;
  await page.screenshot({ path: `${SHOT_DIR}/01b-logs-collapsed.png` });

  await page.getByTestId("logs-toggle").click();
  await page.waitForTimeout(200);
  if (!(await page.getByTestId("log-list").isVisible())) throw new Error("展开后日志列表不可见");
  if ((await panel.boundingBox()).height <= collapsedH) throw new Error("展开后高度未恢复");
  if ((await page.evaluate(() => localStorage.getItem("qs-logs-collapsed"))) !== "0")
    throw new Error("展开状态未持久化");
});

await step("【同步】同步 cc-switch 配置 → 成功提示 + sync 日志", async () => {
  await page.getByTestId("sync-btn").click();
  await page.getByTestId("notice").waitFor({ timeout: 8000 });
  const t = await page.getByTestId("notice").innerText();
  if (!t.includes("同步完成")) throw new Error(`提示不对：${t}`);
  await page.waitForTimeout(400);
  if (!(await logText()).includes("同步 cc-switch"))
    throw new Error("日志缺 sync 记录");
});

await step("【支持性】小米 MiMo（Token Plan）支持查额度，出现查询入口", async () => {
  // cc-switch v4.0.36 起支持 MiMo：token-plan-cn 域名 + tp- Key 走套餐积分查询
  const mimo = page.locator('[data-testid="provider-card"][data-name="Xiaomi MiMo"]');
  if (!(await mimo.count())) throw new Error("找不到 Xiaomi MiMo 卡片（同步后应有）");
  await pollUntil(
    async () => ({
      ok:
        (await mimo.locator(".quota-unsupported").count()) === 0 &&
        ((await mimo.getByTestId("quota-btn").count()) > 0 ||
          (await mimo.getByTestId("quota-refresh").count()) > 0),
      value: "mimo-supported",
    }),
    "MiMo 卡片仍显示「不支持自动查额度」或没有查询入口",
    5000,
  );
});

await step("【查额度·MiMo】真实查询路由到 Token Plan 接口（成功或业务错误均可）", async () => {
  // 只验证识别与路由：不接受「不支持自动查额度」，其余成功档位 / 明确业务错误都算通过
  const mimo = page.locator('[data-testid="provider-card"][data-name="Xiaomi MiMo"]');
  await triggerQuota(mimo);
  await pollUntil(
    async () => {
      const unsupported = await mimo.locator(".quota-unsupported").count();
      const panel = await mimo.locator(".quota").innerText();
      return {
        ok:
          unsupported === 0 &&
          ((await mimo.locator(".tier").count()) > 0 ||
            (await mimo.locator(".quota-err").count()) > 0),
        value: panel.slice(0, 120),
      };
    },
    "MiMo 查询 15 秒内没有产生任何结果（档位或错误）",
    20000,
  );
  const text = await mimo.locator(".quota").innerText();
  if (text.includes("不支持自动查额度")) throw new Error(`识别失败：${text.slice(0, 120)}`);
  await page.screenshot({ path: `${SHOT_DIR}/11-mimo-quota.png` });
});

/* ── 2. 供应商增改查 + 高级配置 ──────────────────────────── */

await step("【增】手动添加：团队版条件字段按需出现 + 保存 + 审计日志", async () => {
  await page.getByTestId("add-btn").click();
  await page.getByLabel("名称", { exact: true }).fill(TEST_NAME);
  await page.getByLabel("Base URL", { exact: true }).fill("https://open.bigmodel.cn/api/anthropic");
  await page.getByLabel("API Key", { exact: true }).fill("sk-test-invalid");
  await page.getByLabel("激活用模型", { exact: true }).fill("glm-5.3-flash");
  // 展开「高级配置」折叠区
  await page.locator(".advanced summary").click();
  await page.waitForTimeout(200);
  // 勾选前：团队版字段不显示
  if (await page.getByTestId("team-org-input").count()) throw new Error("未勾选时不应显示组织 ID");
  await page.getByTestId("plan-team-checkbox").check();
  await page.getByTestId("team-org-input").waitFor({ timeout: 2000 });
  await page.getByTestId("team-org-input").fill("fake-org-123");
  await page.getByTestId("team-project-input").fill("fake-project-456");
  await page.screenshot({ path: `${SHOT_DIR}/02-add-form-team.png` });
  await page.getByRole("button", { name: "保存" }).click();
  await testCard(page).waitFor({ timeout: 5000 });
  await page.waitForTimeout(400);
  if (!(await logText()).includes("已添加供应商"))
    throw new Error("新增未写日志");
});

await step("【查改】编辑回显（勾选/组织 ID 持久化）+ 改名往返", async () => {
  await testCard(page).getByTestId("edit-btn").click();
  await page.locator(".advanced summary").click();
  await page.waitForTimeout(200);
  if (!(await page.getByTestId("plan-team-checkbox").isChecked())) throw new Error("勾选未持久化");
  const org = await page.getByTestId("team-org-input").inputValue();
  if (org !== "fake-org-123") throw new Error(`组织 ID 未回显：${org}`);
  await page.screenshot({ path: `${SHOT_DIR}/03-edit-echo.png` });
  await page.getByLabel("名称", { exact: true }).fill(TEST_NAME + "X");
  await page.getByRole("button", { name: "保存" }).click();
  await page.locator(`[data-testid="provider-card"][data-name="${TEST_NAME}X"]`).waitFor({ timeout: 5000 });
  await page.locator(`[data-testid="provider-card"][data-name="${TEST_NAME}X"]`).getByTestId("edit-btn").click();
  await page.getByLabel("名称", { exact: true }).fill(TEST_NAME);
  await page.getByRole("button", { name: "保存" }).click();
  await testCard(page).waitFor({ timeout: 5000 });
});

await step("【排序】拖拽手柄把测试卡移到相邻卡位置，刷新后顺序保持", async () => {
  const names = () =>
    page.evaluate(() => [...document.querySelectorAll('[data-testid="provider-card"]')].map(el => el.dataset.name));
  const before = await names();
  if (before.length < 2) throw new Error("卡片少于 2 张，无法测试排序");
  const srcIdx = before.indexOf(TEST_NAME);
  if (srcIdx < 0) throw new Error("找不到测试卡");
  // 落点取相邻卡：测试卡插到落点卡当前位置（落点卡顺延）
  const target = srcIdx > 0 ? before[srcIdx - 1] : before[1];
  const expectOrder = () => {
    const want = [...before];
    want.splice(srcIdx, 1);
    const tIdx = before.indexOf(target);
    want.splice(tIdx < srcIdx ? tIdx : tIdx - 1, 0, TEST_NAME);
    return want;
  };
  // HTML5 DnD 无法用鼠标事件模拟，走页面内派发 DragEvent（React 在根节点监听，能收到）。
  // 拖拽源是手柄自身：dragstart / dragend 都派发到手柄上，与真实拖拽的事件路径一致
  await page.evaluate(({ srcName, dstName }) => {
    const byName = n => document.querySelector(`[data-testid="provider-card"][data-name="${n}"]`);
    const fire = (el, type, dt) =>
      el.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }));
    return (async () => {
      const d = byName(dstName);
      const handle = byName(srcName).querySelector('[data-testid="drag-handle"]');
      const dt = new DataTransfer();
      fire(handle, "dragstart", dt);
      // dragstart 里 setDragId 是异步刷的，等一帧再落点，模拟真实拖拽节奏
      await new Promise(r => setTimeout(r, 120));
      fire(d, "dragover", dt);
      await new Promise(r => setTimeout(r, 60));
      fire(d, "drop", dt);
      fire(handle, "dragend", dt);
    })();
  }, { srcName: TEST_NAME, dstName: target });
  const want = expectOrder();
  await pollUntil(
    async () => {
      const after = await names();
      return { ok: JSON.stringify(after) === JSON.stringify(want), value: after };
    },
    `拖拽后顺序不符，期望 ${JSON.stringify(want)}`,
    5000,
  );
  // 刷新验证持久化（config.json 的 providers 顺序）
  await page.reload();
  await page.locator('[data-testid="provider-card"]').first().waitFor({ timeout: 8000 });
  const persisted = await names();
  if (JSON.stringify(persisted) !== JSON.stringify(want))
    throw new Error(`刷新后顺序未保持，期望 ${JSON.stringify(want)}，实际 ${JSON.stringify(persisted)}`);
  await page.screenshot({ path: `${SHOT_DIR}/10-reorder.png` });
});

/* ── 3. 调度 ─────────────────────────────────────────────── */

await step("【调度】模板菜单只有「全天接力」一项，套用 → 4 个 chips + 定时中", async () => {
  await testCard(page).getByTestId("tpl-btn").click();
  const items = await page.getByTestId("tpl-menu").getByRole("button").count();
  if (items !== 1) throw new Error(`模板应为 1 项，实际 ${items}`);
  await page.getByTestId("tpl-menu").getByRole("button", { name: /全天接力/ }).click();
  await testChips(page).first().waitFor({ timeout: 5000 });
  await pollUntil(
    async () => {
      const chips = await testChips(page).count();
      return { ok: chips === 4, value: chips };
    },
    "期望测试卡上有 4 个 chips",
  );
  await testCard(page).locator(".badge.on").waitFor({ timeout: 3000 });
  await page.screenshot({ path: `${SHOT_DIR}/04-template-applied.png` });
});

await step("【调度】新增时间 01:30 → 5 个 chips", async () => {
  await testCard(page).getByTestId("chip-add").click();
  await page.getByTestId("time-input").fill("01:30");
  await page.getByTestId("time-input").press("Enter");
  await pollUntil(
    async () => {
      const n = await testChips(page).count();
      return { ok: n === 5, value: n };
    },
    "chips 数不为 5",
  );
});

/** 轮询等待条件成立（默认最多 3 秒），失败抛出 last 值 */
async function pollUntil(fn, desc, timeoutMs = 3000) {
  const deadline = Date.now() + timeoutMs;
  let last;
  while (Date.now() < deadline) {
    last = await fn();
    if (last.ok) return last.value;
    await page.waitForTimeout(250);
  }
  throw new Error(`${desc}（最后值：${JSON.stringify(last?.value)}）`);
}

/** 失败时的现场取证：当前有哪些卡、测试卡的 chips 是什么状态 */
async function dumpState() {
  const cards = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="provider-card"]')].map(el => el.dataset.name),
  );
  const chips = await page.evaluate(() => {
    const card = document.querySelector(
      '[data-testid="provider-card"][data-name="测试-勿动E2E"]',
    );
    if (!card) return "（测试卡不在 DOM 里）";
    const row = card.querySelector('[data-testid="time-chips"]');
    if (!row) return "（测试卡没有 time-chips 行）";
    return {
      chips: [...row.querySelectorAll(".chip")].map(c => c.textContent.trim()),
      inputs: row.querySelectorAll("input").length,
      html: row.innerHTML.slice(0, 400),
    };
  });
  return { cards, chips };
}

await step("【调度】修改 01:30 → 06:00（键盘真实键入，改后排序正确）", async () => {
  // chips 排序显示，01:30 排在第一位；定位要按内容而非位置
  const target = testChips(page)
    .filter({ hasText: "01:30" })
    .first()
    .locator(".chip-time");
  if (!(await target.count())) {
    throw new Error(`找不到 01:30 的 chip，现场：${JSON.stringify(await dumpState())}`);
  }
  await target.click();
  const input = page.getByTestId("time-input");
  await input.pressSequentially("0600");
  await input.press("Enter");
  await pollUntil(
    async () => {
      const chips = await testChips(page).allInnerTexts();
      const want = ["05:30", "06:00", "10:30", "15:30", "20:30"];
      const got = chips.map(t => t.replace(/\n×$/, "").trim());
      return { ok: JSON.stringify(got) === JSON.stringify(want), value: got };
    },
    "修改 01:30→06:00 后时间集合不符",
  );
});

await step("【调度】删除 06:00 chip → 回到 4 个", async () => {
  await testChips(page)
    .filter({ hasText: "06:00" })
    .first()
    .locator(".chip-x")
    .click();
  await pollUntil(
    async () => {
      const n = await testChips(page).count();
      return { ok: n === 4, value: n };
    },
    "chips 数不为 4",
  );
});

await step("【调度】定时开关 off → 定时中徽标消失；on → 恢复", async () => {
  const tg = testCard(page).getByTestId("sched-toggle");
  await tg.click();
  await pollUntil(
    async () => ({ ok: (await testCard(page).locator(".badge.on").count()) === 0, value: "off" }),
    "关闭后徽标仍在",
  );
  await tg.click();
  await pollUntil(
    async () => ({ ok: (await testCard(page).locator(".badge.on").count()) === 1, value: "on" }),
    "重新开启后徽标缺失",
  );
});

await step("【调度说明】ⓘ 按钮 → 弹出说明浮层（含五小时/补发规则）", async () => {
  await testCard(page).getByTestId("sched-info").click();
  await page.getByTestId("sched-info-pop").waitFor({ timeout: 2000 });
  const t = await page.getByTestId("sched-info-pop").innerText();
  if (!t.includes("五小时") || !t.includes("补发")) throw new Error(`说明内容缺失：${t.slice(0, 60)}`);
  await page.screenshot({ path: `${SHOT_DIR}/08-sched-info.png` });
  // 点外面关闭（真实用户路径，走 document mousedown 监听）
  await page.mouse.click(8, 8);
  await pollUntil(
    async () => ({ ok: !(await page.getByTestId("sched-info-pop").count()), value: "closed" }),
    "浮层未关闭",
  );
});

/* ── 4. 激活与额度（失败路径用假 Key，成功路径用真实智谱）── */

await step("【激活·失败】假 Key 打真实端点 → 401 失败落到卡片与日志", async () => {
  await testCard(page).getByTestId("activate-btn").click();
  await testCard(page).locator(".last.fail").waitFor({ timeout: 20000 });
  const detail = await testCard(page).locator(".last.fail").innerText();
  if (!/40[13]/.test(detail)) throw new Error(`期望 401/403，实际：${detail}`);
  await page.waitForTimeout(400);
  if (!(await logText()).includes(TEST_NAME))
    throw new Error("日志缺该供应商记录");
});

async function triggerQuota(card) {
  // 已查询过的卡片显示「↻ 刷新」，未查过的显示「查额度」
  if (await card.getByTestId("quota-refresh").count()) {
    await card.getByTestId("quota-refresh").click();
  } else {
    await card.getByTestId("quota-btn").click();
  }
}

await step("【查额度·失败】团队版假组织 ID → 明确错误展示", async () => {
  await triggerQuota(testCard(page));
  await testCard(page).locator(".quota-err").waitFor({ timeout: 15000 });
  const text = await testCard(page).locator(".quota-err").innerText();
  if (!text.trim()) throw new Error("错误内容为空");
  await page.screenshot({ path: `${SHOT_DIR}/05-quota-error.png` });
});

await step("【查额度·成功】真实智谱 → 五小时窗口/本周额度进度条渲染", async () => {
  await triggerQuota(zhipuCard(page));
  await zhipuCard(page).locator(".tier").first().waitFor({ timeout: 15000 });
  const tiers = await zhipuCard(page).locator(".tier").count();
  if (tiers < 1) throw new Error("没有额度档位");
  const text = await zhipuCard(page).locator(".quota").innerText();
  if (!text.includes("五小时窗口")) throw new Error(`缺少五小时窗口：${text.slice(0, 80)}`);
  await page.screenshot({ path: `${SHOT_DIR}/06-zhipu-quota.png` });
});

await step("【额度刷新】↻ 刷新按钮可用且查询时间更新", async () => {
  await zhipuCard(page).getByTestId("quota-refresh").click();
  await page.waitForTimeout(2500);
  const after = await zhipuCard(page).locator(".quota-ts").innerText();
  if (!after.includes("查询于")) throw new Error("刷新后查询时间缺失");
});

/* ── 5. 设置 ─────────────────────────────────────────────── */

await step("【自启】dev 下点击开关 → 拒绝写入并提示（防止 debug 路径注册进系统）", async () => {
  const btn = page.getByTestId("autostart-btn");
  const before = (await btn.innerText()).includes("✓");
  await btn.click();
  await pollUntil(
    async () => {
      const notice = await page.getByTestId("notice").innerText();
      const unchanged = (await btn.innerText()).includes("✓") === before;
      // dev/debug 构建下 set_autostart 必须拒绝写入（注册 debug 路径会导致
      // 开机黑框 + 白屏），UI 提示失败且按钮状态不变
      return { ok: unchanged && /失败|开发/.test(notice), value: notice.slice(0, 60) };
    },
    "dev 下自启开关应拒绝修改并提示失败",
  );
});

await step("【检查更新】顶栏按钮 → 有反馈（未配置更新源时报错属预期）", async () => {
  await page.getByTestId("check-update-btn").click();
  await pollUntil(
    async () => {
      const t = await page.getByTestId("notice").innerText();
      return { ok: /已是最新|检查更新失败|发现新版本/.test(t), value: t.slice(0, 60) };
    },
    "检查更新没有产生反馈",
    10000,
  );
  await page.screenshot({ path: `${SHOT_DIR}/07-update-check.png` });
});

/* ── 5b. 桌面小组件与额度自动刷新 ─────────────────────────── */

/** 打开「小组件／刷新」面板（已开则不动） */
async function openExtras() {
  if (!(await page.getByTestId("extras-pop").count())) {
    await page.getByTestId("extras-btn").click();
    await page.getByTestId("extras-pop").waitFor({ timeout: 3000 });
  }
}

/** 等小组件窗口出现（CDP target 里带 window=widget） */
async function waitWidgetTarget(timeoutMs = 6000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const list = await (await fetch(`${CDP}/json/list`)).json();
    const t = list.find(x => x.url.includes("window=widget"));
    if (t) return t;
    await page.waitForTimeout(300);
  }
  throw new Error("小组件窗口未创建");
}

await step("【小组件】面板默认关闭 → 开启后出现只读小组件窗口（仅五小时额度）", async () => {
  await openExtras();
  const tog = page.getByTestId("widget-toggle");
  // 上次运行可能留着开启状态：先归零，验证「从关到开」
  if ((await tog.innerText()).includes("已开启")) {
    await tog.click();
    await page.waitForTimeout(1200);
  }
  const before = (await (await fetch(`${CDP}/json/list`)).json()).filter(x =>
    x.url.includes("window=widget"),
  );
  if (before.length) throw new Error("关闭状态下不应存在小组件窗口");

  await tog.click();
  const target = await waitWidgetTarget();
  if (!target.url.includes("window=widget")) throw new Error("小组件 URL 未带分流参数");

  // 小组件是新开的 WebView：等它出现在 playwright 的 context.pages() 里再断言
  let widgetPage;
  await pollUntil(
    async () => {
      widgetPage = context.pages().find(isWidgetPage);
      return { ok: !!widgetPage, value: context.pages().map(p => p.url()) };
    },
    "playwright 未识别到小组件窗口",
    8000,
  );
  await widgetPage.getByTestId("widget-root").waitFor({ timeout: 8000 });
  const text = await widgetPage.getByTestId("widget-root").innerText();
  if (!text.includes("五小时额度")) throw new Error(`小组件标题不对：${text.slice(0, 60)}`);
  // 窗口刚创建时 getProviders 还没返回：轮询等首行渲染。
  // 行只显示「查到了五小时窗口」的供应商，查询失败的收进标题栏角标；
  // 所以这里等的是「有行或有失败角标」，两者都没有才算异常。
  await pollUntil(
    async () => {
      const n = await widgetPage.getByTestId("widget-row").count();
      const warn = await widgetPage.getByTestId("widget-failed-count").count();
      return { ok: n > 0 || warn > 0, value: `${n} rows / ${warn} warn` };
    },
    "小组件既没有供应商行也没有失败提示",
    10000,
  );
  // 窗口必须透明（圆角面板以外的区域不能有底色）
  const bg = await widgetPage.evaluate(
    () => getComputedStyle(document.documentElement).backgroundColor,
  );
  if (bg !== "rgba(0, 0, 0, 0)") throw new Error(`小组件窗口不透明：${bg}`);
  // 只列「有五小时窗口」的供应商：按量计费（只有余额）的一律不出现。
  // 回归点：过滤条件曾误用 supports_quota（对按量计费也为 true），
  // 导致 DeepSeek / StepFun 等以「无五小时窗口 / 查询失败」混进小组件。
  const unpinned = await page.evaluate(async () => {
    const { api } = await import("/src/api.ts");
    const cards = await api.getProviders();
    return {
      noWindow: cards.filter(c => !c.supports_auto_empty).map(c => c.name),
      withWindow: cards.filter(c => c.supports_auto_empty).map(c => c.name),
    };
  });
  const shownNames = await widgetPage
    .locator('[data-testid="widget-row"]')
    .evaluateAll(els => els.map(e => e.dataset.name));
  const leaked = shownNames.filter(n => unpinned.noWindow.includes(n));
  if (leaked.length)
    throw new Error(`小组件混入了没有五小时窗口的供应商：${leaked.join("、")}`);
  // 圆环视图：每行右侧的圆环数与后端返回的档位数一致，
  // 环心是百分比数字，环下是短标签（5h / 周 / 月 / 期）
  const ringCheck = await widgetPage.evaluate(() => {
    const rows = [...document.querySelectorAll('[data-testid="widget-row"]')];
    const bad = [];
    for (const row of rows) {
      const rings = [...row.querySelectorAll('[data-testid="widget-tier"]')];
      const pcts = [...row.querySelectorAll(".w-ring-pct")].map(e => e.textContent.trim());
      const labels = [...row.querySelectorAll(".w-tier-label")].map(e => e.textContent.trim());
      if (!rings.length) bad.push(`${row.dataset.name}: 没有圆环`);
      if (pcts.some(t => !/^\d+$/.test(t))) bad.push(`${row.dataset.name}: 环心不是数字 ${pcts}`);
      if (labels.some(t => !/^(5h|周|月|期)圆环$/.test(t))) bad.push(`${row.dataset.name}: 标签异常 ${labels}`);
    }
    return { bad, rows: rows.length };
  });
  if (ringCheck.bad.length) throw new Error(`圆环渲染异常：${ringCheck.bad.join("；")}`);
  await widgetPage.screenshot({ path: `${SHOT_DIR}/12-widget.png` });
});

await step("【小组件】圆环数量与档位数一致（最多三个：5h / 周 / 月）", async () => {
  const widgetPage = context.pages().find(isWidgetPage);
  if (!widgetPage) throw new Error("小组件窗口不存在");
  // 从后端拿每个供应商的真实档位列表，和小组件里的圆环逐个对齐
  const cards = await page.evaluate(async () => {
    const { api } = await import("/src/api.ts");
    return (await api.getProviders()).map(c => ({
      name: c.name,
      supportsWindow: c.supports_auto_empty,
      tiers: c.quota?.ok ? c.quota.tiers.map(t => t.name) : [],
    }));
  });
  const ringRows = await widgetPage.evaluate(() =>
    [...document.querySelectorAll('[data-testid="widget-row"]')].map(row => ({
      name: row.dataset.name,
      rings: [...row.querySelectorAll('[data-testid="widget-tier"]')].map(e => e.dataset.tier),
    })),
  );
  if (!ringRows.length) throw new Error("小组件没有供应商行");
  let maxRings = 0;
  for (const r of ringRows) {
    const card = cards.find(c => c.name === r.name);
    if (!card) throw new Error(`未知供应商行：${r.name}`);
    if (r.rings.length !== card.tiers.length)
      throw new Error(
        `「${r.name}」圆环数 ${r.rings.length} 与档位数 ${card.tiers.length} 不一致（${card.tiers.join(",")}）`,
      );
    // 顺序也要一致：5h 在最左，其次周、月
    if (JSON.stringify(r.rings) !== JSON.stringify(card.tiers))
      throw new Error(`「${r.name}」圆环顺序不对：${r.rings.join(",")} vs ${card.tiers.join(",")}`);
    maxRings = Math.max(maxRings, r.rings.length);
  }
  if (maxRings > 3) throw new Error(`单行圆环超过 3 个：${maxRings}`);
});

await step("【小组件】标题栏 ↻ 刷新真实触发额度查询（活动日志出现 quota 记录）", async () => {
  const widgetPage = context.pages().find(isWidgetPage);
  if (!widgetPage) throw new Error("小组件窗口不存在");
  const cutoff = Date.now();
  await widgetPage.getByTestId("widget-refresh").first().click();
  await pollUntil(
    async () => {
      const logs = await page.evaluate(async () => {
        const { api } = await import("/src/api.ts");
        return await api.getLogs();
      });
      const hit = logs.find(l => l.kind === "quota" && l.ts >= cutoff);
      return { ok: !!hit, value: hit ? `${hit.provider_name} ${hit.ok}` : "none" };
    },
    "小组件刷新没有产生额度查询日志",
    15000,
  );
});

await step("【小组件】位置持久化：移动窗口后配置记下坐标，重启沿用", async () => {
  const widgetPage = context.pages().find(isWidgetPage);
  if (!widgetPage) throw new Error("小组件窗口不存在");
  await widgetPage.evaluate(async () => {
    const { getCurrentWindow, PhysicalPosition } = await import(
      "/node_modules/.vite/deps/@tauri-apps_api_window.js"
    );
    await getCurrentWindow().setPosition(new PhysicalPosition(420, 260));
  });
  await page.waitForTimeout(1400);
  const pos = await widgetPage.evaluate(async () => {
    const { getCurrentWindow } = await import("/node_modules/.vite/deps/@tauri-apps_api_window.js");
    return await getCurrentWindow().outerPosition();
  });
  if (pos.x !== 420 || pos.y !== 260) throw new Error(`窗口未移动：${JSON.stringify(pos)}`);
  // 前端 onMoved → save_widget_pos 是节流的，等坐标真正写进 config.json
  const cfgPath = `${process.env.USERPROFILE}/.cc-activator/config.json`;
  await pollUntil(
    async () => {
      const cfg = JSON.parse(await readFile(cfgPath, "utf8"));
      return { ok: JSON.stringify(cfg.widget_pos) === "[420,260]", value: JSON.stringify(cfg.widget_pos) };
    },
    "小组件位置未持久化到配置",
    6000,
  );
});

await step("【小组件】点行 / ⤢ → 打开并聚焦主窗口", async () => {
  const widgetPage = context.pages().find(isWidgetPage);
  if (!widgetPage) throw new Error("小组件窗口不存在");
  // 先把主窗口藏起来
  await page.evaluate(async () => {
    await window.__TAURI_INTERNALS__.invoke("plugin:window|hide", { label: "main" });
  });
  await page.waitForTimeout(600);
  const hidden = await page.evaluate(async () => {
    const { getCurrentWindow } = await import(
      "/node_modules/.vite/deps/@tauri-apps_api_window.js"
    );
    return await getCurrentWindow().isVisible();
  });
  if (hidden) throw new Error("主窗口未能隐藏，无法验证打开行为");

  // 优先点行（这是日常用法）；全部供应商都查询失败时没有行，退化成点标题栏 ⤢
  if (await widgetPage.getByTestId("widget-row").count()) {
    await widgetPage.getByTestId("widget-row").first().click();
  } else {
    await widgetPage.getByTestId("widget-open").click();
  }
  await pollUntil(
    async () => {
      const vis = await page.evaluate(async () => {
        const { getCurrentWindow } = await import(
          "/node_modules/.vite/deps/@tauri-apps_api_window.js"
        );
        return await getCurrentWindow().isVisible();
      });
      return { ok: vis === true, value: String(vis) };
    },
    "点击小组件后主窗口未显示",
    8000,
  );
});

await step("【小组件】关闭开关 → 窗口被真正销毁（不是只隐藏）", async () => {
  await openExtras();
  await page.getByTestId("widget-toggle").click();
  await page.waitForTimeout(1500);
  const left = (await (await fetch(`${CDP}/json/list`)).json()).filter(x =>
    x.url.includes("window=widget"),
  );
  if (left.length) throw new Error("关闭后小组件 target 仍存在（窗口没销毁）");
  // 复原为关闭状态并收起面板，避免影响其它步骤
  await page.keyboard.press("Escape").catch(() => {});
  await page.mouse.click(8, 8);
});

await step("【自动刷新】默认关闭 → 开启后立刻刷新一轮（间隔可设）", async () => {
  await openExtras();
  const tog = page.getByTestId("auto-refresh-toggle");
  if ((await tog.innerText()).includes("已开启")) {
    await tog.click();
    await page.waitForTimeout(800);
  }
  const cutoff = Date.now();
  await tog.click();
  await pollUntil(
    async () => {
      const logs = await page.evaluate(async () => {
        const { api } = await import("/src/api.ts");
        return await api.getLogs();
      });
      const hit = logs.find(l => l.kind === "quota" && l.ts >= cutoff);
      return { ok: !!hit, value: hit ? hit.provider_name : "none" };
    },
    "开启自动刷新后没有立刻刷新额度",
    15000,
  );
  // 间隔：改成 60 分钟并确认回写（后端夹范围）
  const sel = page.getByTestId("refresh-interval");
  await sel.selectOption("60");
  await page.waitForTimeout(700);
  const minutes = await page.getByTestId("refresh-minutes").inputValue();
  if (minutes !== "60") throw new Error(`刷新间隔未生效：${minutes}`);
  // 关掉，恢复默认关闭状态
  await tog.click();
  await page.waitForTimeout(500);
  if (!(await tog.innerText()).includes("已关闭")) throw new Error("自动刷新未关闭");
  await page.mouse.click(8, 8);
});

/* ── 6. 删除 ─────────────────────────────────────────────── */

await step("【删】应用内确认弹窗 → 确认删除 → 卡片消失 + 审计日志", async () => {
  await testCard(page).getByTestId("delete-btn").click();
  await page.getByTestId("confirm-dialog").waitFor({ timeout: 3000 });
  await page.screenshot({ path: `${SHOT_DIR}/08-confirm-dialog.png` });
  await page.getByTestId("confirm-ok").click();
  await page.waitForTimeout(600);
  if (await testCard(page).count()) throw new Error("卡片仍存在");
  const logs = await logText();
  if (!logs.includes("已删除供应商")) throw new Error("删除未写审计日志");
});

await step("【日志】真实供应商的历史记录未被误伤", async () => {
  const logs = await logText();
  if (!logs.includes("智谱")) throw new Error("智谱的历史日志丢失");
});

await page.screenshot({ path: `${SHOT_DIR}/09-final.png` });

const failed = results.filter(r => !r.ok);
console.log(`\n========== 结果：${results.length - failed.length}/${results.length} 通过 ==========`);
if (failed.length) {
  console.log("失败项：", JSON.stringify(failed, null, 2));
  process.exit(1);
}
await browser.close();
