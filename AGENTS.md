# AGENTS.md

额度火花 QuotaSpark：Windows 托盘工具（Tauri 2 · Rust · React 19 · TypeScript），
定时向 Coding Plan 供应商发送 `max_tokens=1` 的最小请求，"点燃"滚动 5 小时额度窗口。
仅面向 Windows（WebView2）。仓库目录名 `cc-activator`，产品/包名 `quotaspark`，Rust crate 名 `cc-activator`。

## 文档索引

- `README.md` —— 功能与使用说明
- `CONTRIBUTING.md` —— 贡献规范（命令、代码规范、提交格式）
- `docs/RELEASING.md` —— 维护者发版与签名流程
- `scripts/e2e.mjs` —— 端到端测试（`data-testid` 锚点以该文件为准）

## 常用命令

```bash
npm install                 # 前置：Node ≥ 20.19、Rust stable（MSVC 工具链）
npm run tauri dev           # 开发调试（前端热更新，改 Rust 自动重编重启）
npm run tauri build         # 打包安装程序（签名需 TAURI_SIGNING_PRIVATE_KEY，见 docs/RELEASING.md）
npx tsc --noEmit            # 前端类型检查（严格模式，提交前须零错误）
cd src-tauri && cargo test  # Rust 单测
cd src-tauri && cargo fmt && cargo clippy -- -D warnings   # 须零警告
```

端到端测试真实驱动 UI：先以
`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9222" npm run tauri dev`
启动应用，再另开终端跑 `npm run e2e`（scripts/e2e.mjs，经 CDP 附加 WebView2；截图落 e2e-artifacts/）。

## 结构与分层

- `src/`：React 前端。App.tsx（顶栏 + 供应商卡片）、ProviderForm.tsx（编辑表单）、
  Widget.tsx（桌面小组件界面）、ExtrasPanel.tsx（顶栏「小组件／刷新」设置浮层）、
  UpdateButton.tsx、api.ts（Tauri invoke 封装）、theme.ts / time.ts（主题与时间格式，
  主窗口与小组件共用）。样式只写在 `src/App.css` 与 `src/Widget.css`。
- `src-tauri/src/`：
  - `commands.rs` — Tauri 命令层（前端 invoke 入口），保持薄，业务逻辑放对应模块
  - `engine.rs` — 激活引擎；模型名会剥掉 cc-switch 的 `[1M]` 后缀；请求结果三分
  - `activation.rs` — 激活前后判定：上层额度耗尽预检、结果三分（超时不重试）、
    后置确认（Confirmed/Pending/NotLit）、空窗自动点燃判定
  - `quota.rs` — 15 家供应商额度/余额查询（端点与解析移植自 cc-switch，含 Command Code、小米 MiMo、Ollama Cloud；识别按域名边界匹配）
  - `net_err.rs` — 网络错误分类（防火墙 / 拒连 / 超时 / DNS / TLS）与文案，错误里去掉 URL
  - `scheduler.rs` — 30s tick 调度 + 触发去重（去重键持久化在配置，重启不重发）
  - `refresh.rs` — 额度自动刷新（默认关闭，可设 5~1440 分钟间隔）
  - `widget.rs` — 桌面小组件窗口生命周期（按需创建/销毁、置顶、位置持久化）；
    窗口操作命令必须是 async（见下方陷阱）
  - `cc_sync.rs` — 同步 `~/.cc-switch/cc-switch.db`
  - `store.rs` / `state.rs` — `~/.cc-activator/config.json` 持久化（原子写入）与全局状态
  - `lib.rs` — 插件注册与托盘；关闭事件里只对 `main` 窗口 prevent_close，
    `widget` 窗口要真正销毁

## 硬性规则

- **cc-switch 数据库只读**：任何改动不得写入 `~/.cc-switch/`
- **不得新增网络请求**：联网行为仅限激活、额度查询、更新检查三类；要加先开 Issue 讨论
- 配置含 API Key：只存本机、原子写入，不上传、不写日志
- `lib.rs` 中 single-instance 插件必须保持第一个注册（防双实例争写 config.json）
- UI 的 `data-testid` 是 e2e 定位锚点（`provider-card`、`time-chips`、`sched-toggle` 等），
  改 UI 时保留或同步更新 scripts/e2e.mjs
- 主题色用 CSS 变量（`--accent` 等），不写死颜色

## 已知陷阱（前人踩过的坑，勿重蹈）

- **Mutex 不可跨 await**：`state.0.lock()` 的 guard 绝不能跨 `.await` 持有（会卡死全部命令）。
  既定模式：锁内取数据 → 释放 → await → 再锁写回（参考 commands.rs 的 `spawn_activation` /
  `fetch_and_store_quota`）
- **单实例锁**：exe 已在运行时再启动会被拦截，表现为"启动了但没窗口"（第二个进程直接退出）。
  dev 调试前先清旧实例：`taskkill //IM cc-activator.exe //F`
- **Vite 监听已改轮询**（vite.config.ts `usePolling: true`）：若前端改动"没生效"，
  多半是 dev 实例太旧（改 Rust 会重启应用但不会重启前端缓存之外的问题），重启 dev 即可
- **卡片不做 hover transform**（视觉改版后已去掉）：卡片内 `position: fixed` 元素的包含块会被
  transform 劫持——弹层/浮窗**不要用 fixed 全屏遮罩**做点外关闭，用 document 级 mousedown 监听
  （SchedRow 的既定写法）。别再给卡片加 transform，否则这个坑会回来
- **e2e 的 chips/时间断言按内容定位**：chips 排序显示，且用户自己的卡片也有 chips，
  必须用 `testChips(page)` + `filter({ hasText })`，不要按位置取
- **创建/操作窗口的命令必须是 async**：Tauri 同步命令跑在主线程，而
  `WebviewWindowBuilder::build()` 在 Windows 上要等主线程处理窗口消息——同步命令里
  调用会自己等自己，命令永不返回、整个界面卡死（小组件功能踩过）。所有涉及窗口的
  命令都写成 `pub async fn`，并让 `state` 用 `tauri::State<'_, AppState>`
- **窗口关闭事件要按 label 分流**：`on_window_event` 里只对 `main` 做
  prevent_close + hide；`widget` 直接让它关，才能销毁 WebView（否则只是隐藏，
  target 一直占着，"关闭小组件"看起来没生效）
- **e2e 选窗口必须排除小组件**：小组件与主界面是同一份前端资源
  （`index.html?window=widget`），`context.pages().find(p => p.url().includes("localhost:1420"))`
  可能选中小组件。用 `isMainPage` / `isWidgetPage` 两个判定（scripts/e2e.mjs 已内置）
- **改版本号后 Cargo.lock 会跟着变**（build 时），记得一并提交
- **改应用图标**：改 `public/favicon.svg` 同款设计 → 渲染 1024×1024 的 `app-icon.png` →
  `npx tauri icon app-icon.png` 重新生成全套（打包后生效）

## 发版注意

版本号须三处同步：`package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`，
并更新根目录 `latest.json`（version/signature/url）。完整流程与签名密钥说明见
`docs/RELEASING.md`——更新私钥（`~/.tauri/quotaspark.key`，不入库）丢失则无法再发更新。

**发版前必须做文档自检**（`docs/RELEASING.md` 第 0b 步）：README 截图是否反映当前界面
（界面改过就重拍，用 `scripts/take-screenshots.mjs`）、文档术语是否与界面文案一致、
功能清单与新增模块是否已补进 README / AGENTS / CONTRIBUTING。README 是实时读取的、
不随版本打包，最容易漏。

## 其他

- 提交信息用 Conventional Commits，描述可中文（如 `feat(quota): …`）
- 行为改动补测试：Rust 逻辑加单测；UI 流程改动跑 `npm run e2e` 确认不回归
- 运行日志在 `~/.cc-activator/logs/activator.log`
- 改敏感区域（quota.rs、cc_sync.rs、更新器）前先读 CONTRIBUTING.md 与 docs/RELEASING.md
