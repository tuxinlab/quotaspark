# 额度火花 QuotaSpark

一个 Windows 托盘小工具，用于**定时激活 Coding Plan / Token Plan 的五小时额度窗口**。

很多 Coding Plan（智谱 GLM、Kimi For Coding 等）的额度窗口从"第一次请求"开始计算，
滚动 5 小时后刷新。本工具在指定时刻向各供应商发送一条 `max_tokens=1` 的最小请求
（内容为 `"hi"`），把窗口"点火"到你想要的时间点——例如 05:30 / 10:30 / 15:30 / 20:30
四连发，窗口就会首尾相接、全天可用。

[![Release](https://img.shields.io/github/v/release/tuxinlab/quotaspark)](https://github.com/tuxinlab/quotaspark/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
![Platform](https://img.shields.io/badge/platform-Windows%2010%2B-blue)
![Built with Tauri 2](https://img.shields.io/badge/built%20with-Tauri%202-orange)

<p align="center">
  <img src="docs/screenshot-dark.png" width="49.5%" alt="深色主题" />
  <img src="docs/screenshot-light.png" width="49.5%" alt="浅色主题" />
</p>
<p align="center">
  <img src="docs/screenshot-widget.png" width="220" alt="桌面小组件：只显示五小时额度" />
  <br />
  <sub>桌面小组件：默认只显示五小时额度，鼠标悬浮某行展开周/月档；点一下打开主界面</sub>
</p>

## 下载安装

从 [Releases](https://github.com/tuxinlab/quotaspark/releases/latest) 下载
`QuotaSpark_x.y.z_x64-setup.exe` 双击安装（Windows 10+）。已安装的用户可通过顶栏
「检查更新」一键升级，应用常驻期间每 6 小时自动检查一次新版本。

## 快速上手

1. **导入供应商**：点「同步 cc-switch 配置」一键导入（需本机装有
   [cc-switch](https://github.com/farion1231/cc-switch) 并添加过供应商），
   或「＋ 手动添加」填 Base URL / API Key / 激活用模型
2. **设定时**：勾选卡片上的「定时」，添加触发时间，或点「模板」套用
   「全天接力」——时间点间隔设为 5 小时，窗口即可全天首尾相接
3. **查额度**：点「查额度」查看套餐窗口占用，「↻ 刷新」可重查；
   不支持查额度的供应商不显示查询入口，激活不受影响
4. **常驻运行**：开启顶栏「开机自启」；关闭窗口即隐藏到托盘，调度持续生效
5. **瞟一眼额度**（可选）：顶栏「小组件／刷新」→ 开启桌面小组件，桌面右上角会出现
   只含五小时额度的小窗；同一面板里可开启「额度自动刷新」并设定刷新间隔
## 功能

- **同步 cc-switch 配置**：一键读取 `~/.cc-switch/cc-switch.db`（只读），导入全部
  Claude 类供应商；cc-switch 里配置的额度查询凭据（火山 AK/SK、智谱团队
  组织/项目 ID、ZenMux 用量端点）一并带过来
- **手动添加供应商**：支持 Anthropic Messages 与 OpenAI Chat Completions 两种接口格式
- **两种激活方式**（卡片上的「设定激活」下拉，每张卡片单独切换，随时启停）：
  - **按时间**（默认）：设多个每日触发时刻（HH:MM），到点主动发，把五小时窗口挪到你
    想要的位置（如 05:30 / 10:30 / 15:30 / 20:30，窗口首尾相接覆盖全天）。适合按作息安排
  - **自动**：不等指定时刻，五小时窗口一空出来就自动发一次最小请求，不让额度闲着。
    上层额度（周/月）耗尽时自动跳过，两次之间至少间隔 5 小时。适合有空就用。
    需要能查到额度才会触发（查不到就不动）；**按量计费的供应商没有五小时窗口，
    只能用「按时间」**，界面上会注明原因
- **多供应商并发激活**：卡片单独"激活"，或托盘 / 顶栏"全部激活"
- **额度查询（15 家，与 cc-switch 对齐）**：Kimi For Coding、智谱 GLM（个人版/团队版）、
  MiniMax、ZenMux、OpenCode Go、Command Code、小米 MiMo Token Plan、Ollama Cloud、
  火山方舟 Agent/Coding Plan；余额类：DeepSeek、StepFun、SiliconFlow、OpenRouter、
  Novita AI、小米 MiMo
- **托盘常驻**：关闭窗口 = 隐藏到托盘，调度持续运行；托盘菜单可"立即全部激活"
- **桌面小组件**（顶栏「小组件／刷新」开启，默认关闭）：桌面右上角浮现一个无边框小窗，
  **一行一个供应商**：只显示**五小时窗口**（名称 · 剩余时长 · 已用百分比，行底一条
  细进度条）；窗口高度随内容自适应，不留空。
  - **鼠标悬浮某一行** → 行内展开该供应商的周/月档（本周额度、本月额度等你没在
    默认视图里看到的其他档位），移开即收起；没有额外档位的行悬浮不展开
  - 点任意一行或标题栏 ⤢ → 打开并聚焦主窗口
  - 标题栏 ↻ → 刷新全部供应商额度（一次刷完，不用逐行点）
  - 按住标题条可拖动，位置自动记住；可开关置顶，拖丢时面板里有「重置位置」
  - 按量计费（只有余额、没有窗口）的供应商不显示；查不到额度的收进标题栏
    「N 未查到」角标，不占行位（点开主界面看原因）
- **额度自动刷新**（同一面板，默认关闭）：按设定间隔（5~1440 分钟，默认 30 分钟）
  后台重查所有支持额度的供应商；开启瞬间立刻刷一轮。会周期性请求供应商接口，
  所以默认关闭，需要时再开
- **小功能**：开机自启、深浅主题、激活方式说明、激活/查询审计日志（默认收起，
  展开后可拖动上缘调高、双击复位）

## 工作原理

- **激活**：向 `base_url + /v1/messages`（Anthropic 格式）或 `/v1/chat/completions`
  （OpenAI 格式）发送 `model + max_tokens=1` 的最小请求，HTTP 2xx 即视为窗口已点燃；
  模型名自动剥掉 cc-switch 的 `[1M]` 上下文标记后缀
- **调度**：每 30 秒检查一次触发时间；触发窗口为目标时刻起 10 分钟内（应用晚开
  也能补发），去重键持久化在配置里，重启不会重复发送
- **额度**：按 `base_url` 识别供应商并路由到对应端点；启动时预取一次支持的额度，
  激活成功后自动刷新。开启「额度自动刷新」后另按设定间隔周期性重查
- **桌面小组件**：用代码按需创建的独立 WebView 窗口（无边框、透明、默认置顶、
  不进任务栏），不写进 `tauri.conf.json`——默认关闭时不该占一个 WebView2 实例。
  只渲染五小时窗口档（`Widget.tsx`），开关/置顶/位置存在 `config.json`
- **触发判定**：按时间模式到点即发（上一窗口未过期会推迟到过期后，避免被旧窗口吞掉）；
  自动模式**依赖额度查询**——用量 ≤1% 且窗口已不活跃才算「空着」，查不到额度就不动
  （宁可不动也不瞎发）。查询有节流：五小时窗口何时空出来是确定的（上次点燃 + 5 小时），
  只在到期前 15 分钟才开始观测，不会每 30 秒打一次接口；查询失败会记日志，不会静默失效。
  激活前若上层额度（周/月）已耗尽会跳过；请求超时等「结果不确定」的情况不自动重试——
  请求可能已被上游受理并记账，重发会造成重复消耗

## 数据与安全

- 配置（含 API Key）只保存在本机 `~/.cc-activator/config.json`，原子写入，不上传
- 对 cc-switch 数据库**只读不写**，删除本工具不影响 cc-switch
- 应用为单实例：重复启动只唤起已有窗口，不会出现两份调度器争写同一配置
- 更新包经 Tauri updater 签名校验后才会安装
- 激活请求本身会计入套餐用量（一条 `hi`、1 个 token 的成本，可忽略不计）

> ⚠️ 部分厂商的服务条款对"自动化客户端"有约定，请自行评估；官方订阅
> （Claude/OpenAI 官方账号）建议不要用于此类自动化。

## 开发与测试

前置：Node.js ≥ 20.19（Vite 8 要求）、Rust stable（MSVC 工具链）、WebView2 运行时。

```bash
npm install
npm run tauri dev     # 开发调试
npm run tauri build   # 打包安装程序
```

- Rust 单测：`cd src-tauri && cargo test`
- 前端类型检查：`npx tsc --noEmit`
- 端到端（真实驱动 UI 的增删改查/调度/主题/更新入口）：应用以
  `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9222" npm run tauri dev`
  启动后执行 `npm run e2e`

技术栈：Tauri 2 · Rust · React 19 · TypeScript。

打版与签名发布流程见 [docs/RELEASING.md](docs/RELEASING.md)。

## 贡献

欢迎 Issue 反馈问题和建议（请用 Issue 模板），PR 请先阅读
[CONTRIBUTING.md](CONTRIBUTING.md) 中的环境搭建与规范。参与讨论请遵守
[行为准则](CODE_OF_CONDUCT.md)。

## 致谢

- [cc-switch](https://github.com/farion1231/cc-switch)（MIT）—— 额度查询的端点与解析逻辑移植自该项目

## 许可证

[MIT](LICENSE)
