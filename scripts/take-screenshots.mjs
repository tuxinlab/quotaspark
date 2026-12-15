// 抓 README 用的界面截图：先查一轮额度让卡片有数据，再分别抓深色与浅色主题，
// 最后抓一张桌面小组件（只显示五小时额度）。
//
// 主题切换走真实的顶栏按钮（点一下循环 auto→dark→light），不直接改
// localStorage + dataset：后者绕过了 React 状态，任何一次重渲染都可能把主题
// 打回去（v0.2.0 时吃过亏——两张图字节数一模一样）。
import { chromium } from "playwright-core";
import { statSync } from "node:fs";

const browser = await chromium.connectOverCDP("http://127.0.0.1:9222");
const pages = browser.contexts()[0].pages();
// 小组件与主界面是同一份前端资源（index.html?window=widget），必须排除
const isMain = p => p.url().includes("localhost:1420") && !p.url().includes("window=widget");
const page = pages.find(isMain);
if (!page) throw new Error("找不到应用页面");

// 视口放大一点，两列卡片网格更出效果
await page.setViewportSize({ width: 1240, height: 820 });

// 主题模式先记下来，收尾还原
const modeBefore = await page.evaluate(() => localStorage.getItem("qs-theme"));

// 查一轮额度（真实数据；个别卡片报错也是真实状态）
await page.getByTestId("refresh-all-btn").click();

// 等主卡片（智谱）出档位、查询时间落定
await page
  .locator('[data-testid="provider-card"][data-name="智谱"] .tier')
  .first()
  .waitFor({ timeout: 30000 });
await page.waitForTimeout(4000); // 其余卡片陆续落定，进度条动画走完

// 等顶部的临时提示条自动消失（5 秒），别让它出现在截图里
await page.locator(".notice").waitFor({ state: "detached", timeout: 10000 }).catch(() => {});
await page.waitForTimeout(200);

/** 点顶栏主题按钮，一直点到实际生效的主题等于目标值 */
async function setTheme(target) {
  for (let i = 0; i < 4; i++) {
    const cur = await page.evaluate(() => document.documentElement.dataset.theme);
    if (cur === target) return;
    await page.getByTestId("theme-toggle").click();
    await page.waitForTimeout(350);
  }
  const cur = await page.evaluate(() => document.documentElement.dataset.theme);
  if (cur !== target) throw new Error(`主题未切到 ${target}（当前 ${cur}）`);
}

await setTheme("dark");
await page.screenshot({ path: "docs/screenshot-dark.png" });
console.log("dark ✓");

await setTheme("light");
await page.screenshot({ path: "docs/screenshot-light.png" });
console.log("light ✓");

// ── 桌面小组件截图 ─────────────────────────────────────
// 记录当前开关状态，抓完复原：截图脚本不该改变用户配置。
const wasEnabled = await page.evaluate(async () => {
  const { api } = await import("/src/api.ts");
  return (await api.getExtrasSettings()).widget_enabled;
});
await setTheme("dark");
await page.evaluate(async () => {
  const { api } = await import("/src/api.ts");
  await api.setWidgetEnabled(true);
});
let widgetPage;
for (let i = 0; i < 40; i++) {
  widgetPage = browser.contexts()[0].pages().find(p => p.url().includes("window=widget"));
  if (widgetPage) break;
  await page.waitForTimeout(250);
}
if (!widgetPage) throw new Error("小组件窗口没有出现");
await widgetPage.getByTestId("widget-root").waitFor({ timeout: 8000 });
await widgetPage.waitForTimeout(2500); // 等额度数据与主题同步
// 鼠标移到窗口外：不然后台鼠标恰好停在组件上，第一行会被动进入悬浮态，
// 拍出「周/月档展开」的图，不是 README 要展示的默认视图。
await page.mouse.move(2, 2);
// 文档自检：默认视图只应出现五小时额度，周/月档要等悬浮才展开
const widgetText = await widgetPage.getByTestId("widget-root").innerText();
if (widgetText.includes("本周") || widgetText.includes("本月")) {
  console.warn("提示：小组件默认视图出现了周/月档，可能鼠标停在行上");
}
await widgetPage.screenshot({ path: "docs/screenshot-widget.png" });
console.log("widget ✓");
if (!wasEnabled) {
  await page.evaluate(async () => {
    const { api } = await import("/src/api.ts");
    await api.setWidgetEnabled(false);
  });
}

// 两张主题图必须不同：字节数相同说明主题没切成功（历史事故）
const darkBytes = statSync("docs/screenshot-dark.png").size;
const lightBytes = statSync("docs/screenshot-light.png").size;
if (darkBytes === lightBytes) {
  throw new Error(`深浅两张截图字节数相同（${darkBytes}），主题没切成功`);
}
console.log(`dark ${darkBytes} B / light ${lightBytes} B`);

// 还原主题模式
if (modeBefore && ["auto", "dark", "light"].includes(modeBefore)) {
  const restore = await page.evaluate(m => {
    localStorage.setItem("qs-theme", m);
    return m;
  }, modeBefore);
  await setTheme(
    restore === "auto"
      ? (await page.evaluate(() =>
          window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark",
        ))
      : restore,
  );
}

await browser.close();
console.log("截图完成");
