# FancyMumble 项目底层开发与发版规则

本文件为 FancyMumble 仓库的强制性底层约定。无论开启新会话还是延续旧会话，只要涉及本项目的开发、修改、测试或发布，都必须严格遵守以下规则。

---

## 1. 版本号分级与发版规则

本项目采用语义化版本号 `Major.Minor.Patch`（例如 `0.3.7` / `0.4.0`）：

- **大改（提升大/次版本号：优先升 `0.X.0`，即 Minor 归零 Patch；若为整体架构推翻重做经用户确认可升 `X.0.0` Major）**：
  - 底层核心机制大改：音频管线、降噪引擎、通信协议、持久化存储、窗口/托盘生命周期重构等；
  - UI 大规模改动或新增核心独立功能模块：如全新页面/模式、游戏内独立悬浮窗体系、整体界面/交互重做等。
- **小更新（提升小版本号：`0.X.Y` → `0.X.(Y+1)`）**：
  - Bug 修复、回归修复；
  - 现有功能的参数、坐标、配色、间距、提示文案微调；
  - 单个小开关/小按钮增删、构建脚本或更新器细节优化。
- **发版同步要求**：
  1. 修改版本号时必须同步更新 6 处清单文件：
     - `crates/mumble-tauri/tauri.conf.json`
     - `crates/mumble-tauri/Cargo.toml`
     - `crates/mumble-protocol/Cargo.toml`
     - `Cargo.lock`（`mumble-protocol` 与 `mumble-tauri` 条目）
     - `crates/mumble-tauri/ui/package.json`
     - `crates/mumble-tauri/ui/package-lock.json`
  2. 每次发版必须在根目录 `RELEASE_NOTES.md` 新增对应 `## vX.Y.Z` **中文更新公告**（`.github/workflows/release.yml` 会自动读取并同步到应用内更新弹窗和 GitHub Release 页面）。
  3. **只有用户明确要求发布/编译新版本时才打 `v*` tag**；平时改动仅提交并推送到 `main`，不擅自触发 CI 编译。

---

## 2. 最小改动原则（只改该改的，不浪费时间）

- **精准落刀**：严格围绕用户当前明确提出的需求改动，**只修改应该改的功能代码与最小关联文件**。
- **禁止多余动作**：
  - 严禁未经允许顺手重构无关模块、重命名现有符号或大规模格式化无关文件；
  - 严禁擅自“加戏”堆砌用户没有要求的新功能、新页面或额外配置项；
  - 若发现周边代码有顺带可改进之处，仅在回复中简洁提示，由用户决定是否要改，绝不私自修改。

---

## 3. UI 预览必须通过域名真实渲染（禁止画图）

- **严禁调用生图/画图工具**（如 `image-generator`）：只要用户要求查看 UI 渲染、界面预览或视觉效果，**绝不能画概念图或假效果图**。
- **必须构建真实前端并通过域名预览**：
  1. 在 `crates/mumble-tauri/ui` 执行 `npx vite build --base=/fancymumble-preview/ --outDir /tmp/fancymumble-preview-dist --emptyOutDir` 编译当前真实代码；
  2. 向产出的 `index.html` 注入浏览器端 Tauri IPC Mock Shim（完整模拟当前主界面 `/chat` 已连接语音频道、`liquid-glass` 等真实主题、开黑悬浮窗 `?voice-overlay=1` 竖/横排切换、连接页、设置页与更新弹窗）；
  3. 部署至 `/var/www/html/fancymumble-preview/`，并直接向用户提供可访问的实时渲染域名 `https://turinxz.dadian.dpdns.org/fancymumble-preview/`。

---

## 4. 工程约定与本机避坑规范

- **回复语言**：始终使用简洁、直接的中文回复，引用本地文件使用 `file://` 链接。
- **默认语音与功能基准**：
  - 默认 AI 降噪保持 `RNNoise`（含防闷声高频清晰度调音）；**不要轻易改动 `DeepFilterNet`**。
  - 前端默认开启开黑清爽模式（`gamingCleanMode: true`），悬浮窗默认左侧居中（1080p 约 `(80, 605)` 等比适配）且默认锁定鼠标穿透。
- **Rust 代码红线**（根 `Cargo.toml` 严格检查，CI 必报错项）：
  - 禁止 `.unwrap()`（`unwrap_used = "deny"`），禁止忽略返回值（`unused_results = "deny"`），新增项补全 `///` 文档注释（`missing_docs = "deny"`）与 `#[derive(Debug)]`（`missing_debug_implementations = "deny"`），控制函数行数与嵌套深度。
- **前端 / TypeScript 规范**：
  - `tsconfig.json` 为严格浏览器 DOM + ES2021 环境，**禁止在源码或测试中使用 Node 专属全局对象（如 `Buffer`、`process`）**，避免引入未使用的局部变量/参数（`noUnusedLocals`、`noUnusedParameters`）。
- **低配 VPS 构建限制**（当前机器 1 vCPU / 1.9 GiB RAM，无 `rustc`/`cargo`/`gh`）：
  - Windows 安装包统一交由 GitHub Actions 编译，严禁在本机尝试 `cargo` / `tauri build`。
  - 禁止在本机运行全量 `tsc --noEmit`（会导致内存换页卡死）或并发运行多个 Node 构建/测试进程；提交前端改动前顺序执行定向 `npx vitest run <相关测试>` 和 `npx vite build` 即可。
