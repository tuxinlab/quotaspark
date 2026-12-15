# 发版与签名流程

应用内置 Tauri 官方更新器（`tauri-plugin-updater`）。发新版固定六步：

## 0. 签名密钥

- 私钥：`~/.tauri/quotaspark.key`（公钥已写入 `src-tauri/tauri.conf.json`）
- **私钥丢失则无法再发布更新，务必备份**；私钥绝不入库（.gitignore 已排除 `*.key`）

## 0b. 文档与截图自检（每次发版必做）

仓库页的 README 是实时读取的，不随版本打包，因此**容易忘记同步**。发版前逐项核对：

- **界面截图**：`docs/screenshot-dark.png` / `docs/screenshot-light.png` 是否反映
  **当前**界面。截图不随代码变化自动更新，界面改过就必须重拍：
  ```bash
  WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9222" npm run tauri dev
  node scripts/take-screenshots.mjs     # 查一轮额度后抓深浅两色 + 桌面小组件
  ```
  脚本会做三件事：
  - 用真实顶栏按钮切主题（直接改 localStorage 会被 React 重渲染打回去）
  - 收尾校验两张主题图**字节数必须不同**（相同说明主题没切成功）
  - 抓一张 `docs/screenshot-widget.png`（自动开关小组件，抓完复原用户设置；
    截图前把鼠标移到窗口外，否则第一行会被动悬浮展开、拍出周/月档）
- **术语一致性**：README 里的功能名必须与界面上出现的文案一致
  （例如界面叫「自动」，文档就不能写成「空窗即点燃」）。
- **功能清单**：新增/删除触发方式、供应商、开关时同步 README 的功能列表
  与 `AGENTS.md`、`CONTRIBUTING.md` 的结构说明。
- **新增模块**：`src-tauri/src/` 下新增文件时，补进 `CONTRIBUTING.md` 的结构清单
  与 `AGENTS.md` 的分层说明。

历史教训：v0.2.0 发版时功能清单写对了，但截图仍是两周前的界面（没有当时的
新下拉、日志也还默认展开），发布后才补——这类问题在这一步就能避免。

## 1. 改版本号（三处同步）

`package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`

## 2. 打包并签名

```bash
TAURI_SIGNING_PRIVATE_KEY=$(cat ~/.tauri/quotaspark.key) \
TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" \
npm run tauri build
```

产物在 `src-tauri/target/release/bundle/`，安装包旁会生成同名 `.sig` 签名文件
（NSIS 的 `QuotaSpark_x.y.z_x64-setup.exe` 是发给用户的那个；`.msi` 是企业部署备用格式）。

## 3. 更新 latest.json

项目根目录的 `latest.json`：改 `version`、`notes`、`pub_date`，
`signature` 填 `.sig` 文件的完整内容，`url` 指向本次 Release 的安装包地址：

```json
{
  "version": "0.2.0",
  "notes": "更新说明",
  "pub_date": "2026-09-29T12:00:00Z",
  "platforms": {
    "windows-x86_64": {
      "signature": "（.sig 文件的内容）",
      "url": "https://github.com/tuxinlab/quotaspark/releases/download/v0.2.0/QuotaSpark_0.2.0_x64-setup.exe"
    }
  }
}
```

## 4. 提交推送代码

```bash
git add -A && git commit -m "release: v0.2.0" && git push
```

## 5. GitHub Release

仓库页 → Releases → Draft a new release → 新建 tag `v0.2.0` → 上传三件套
（安装包 + `.sig` + `latest.json`，附件本身的 label 留空）→
**Release label 选 Latest** → Publish。

注意：新 UI 的 Release label 是发布级选项（None / Pre-release / Latest），
必须选 Latest——更新器端点是 `releases/latest/download/latest.json`，
选 None 会让所有用户收不到新版本。

## 6. 用户端的更新流程

应用启动时静默检查一次，之后每 6 小时复查一次，顶栏按钮也可手动检查。发现新版本
只把按钮变成「下载并安装 vX」并提示一次，不会自动安装。

用户点「下载并安装」后：下载安装包，用 `tauri.conf.json` 里的公钥验签，启动 NSIS
安装器，应用随即退出；安装器关闭残留进程、覆盖安装，并自动重新打开新版本。
没有单独的「重启」步骤。

维护者需要知道的几点：

- 签名里记录了被签安装包的版本号（本项目 0.1.0 起的签名都带），更新器会校验它与
  `latest.json` 宣告的 `version` 一致，不一致就拒绝安装。所以 `latest.json` 的
  `version` 必须和上传的安装包是同一个版本，不能只改数字；打包也请始终用
  `npm run tauri build`，不要用别的工具代签。
- 参与比较的「当前版本」取自 `tauri.conf.json` 的 `version`，发版时它必须和
  `latest.json` 的 `version` 一起改。
- 更新端点在 `src-tauri/tauri.conf.json` 的 `plugins.updater.endpoints`，仓库归属是
  `tuxinlab`。旧组织名 `tuxin-labs` 目前靠 GitHub 的 301 重定向还能访问，但不要再
  写回旧名字；0.1.7 及更早的版本编译进去的是旧名字，只能靠这个重定向。
