# FancyMumble 发版 SOP（3 步极简版）

以后每次改完代码想给朋友发布新版本，只需要按下面 3 步操作。

---

## 一、平时发版 3 步走

### 第 1 步：把你的代码改好并提交到 `main`
- 确保本地工作区没有未提交的零散改动（`git status` 干净），且当前分支是 `main`。

### 第 2 步：运行一键发版脚本
在项目根目录（`H:\FancyMumble-0.3.0_fixed\FancyMumble-0.3.0\FancyMumble-0.3.0`）的 PowerShell 中执行（把 `0.3.x` 换成新版本号）：

- **日常小修补丁发版**（跑快速检查 `tsc` + `cargo check`，约 1 分钟）：
  ```powershell
  .\scripts\release.ps1 0.3.3
  ```
- **大改功能或音视频代码发版**（额外跑 ESLint、Vitest 前端单测、Rust 全量测试）：
  ```powershell
  .\scripts\release.ps1 0.3.3 -FullCheck
  ```
- 如果只是想先演练看看脚本会改哪些文件（不会真修改/提交/推送）：
  ```powershell
  .\scripts\release.ps1 0.3.3 -DryRun
  ```

脚本会自动完成以下全部工作，**不需要你手动一个个改文件**：
1. 同步更新全仓库 5 处版本号（`tauri.conf.json`、两个 `Cargo.toml`、`package.json`、`package-lock.json`）并通过 `cargo check` 更新 `Cargo.lock`。
2. 跑完发版前检查。
3. 自动提交 `release: v0.3.x`，打上 `v0.3.x` 标签并推送到 GitHub。

### 第 3 步：等云端打包完成并验证更新清单
1. 到 GitHub 仓库的 **Actions -> Release (Windows)** 等构建变绿（有缓存时通常约 10–20 分钟）。
2. 验证更新清单是否已经生效（返回里能看到新版本号即可）：
   ```powershell
   curl.exe -4 -fsL https://turinxz.dadian.dpdns.org/fancymumble/releases/latest/download/latest.json
   ```
3. 让朋友打开客户端即可自动弹出更新窗口（下载支持断点续传，失败 3 次自动停止保护）。

---

## 二、美国 Debian 服务器 Nginx 一次性配置

只需要配置这一次，以后发新版不用再手动传安装包到服务器：

1. 创建缓存目录与全局缓存区配置：
   ```bash
   sudo mkdir -p /var/cache/nginx/fancymumble
   sudo chown -R www-data:www-data /var/cache/nginx/fancymumble
   echo 'proxy_cache_path /var/cache/nginx/fancymumble levels=1:2 keys_zone=fm_cache:10m max_size=500m inactive=30d use_temp_path=off;' | sudo tee /etc/nginx/conf.d/fancymumble-cache.conf
   ```
2. 打开你 `turinxz.dadian.dpdns.org` 的站点配置文件（通常在 `/etc/nginx/sites-enabled/` 下），把 `docs/nginx-fancymumble-updater.conf` 里的 `location` 和 `@fm_github_redirect_*` 几段粘贴进它的 HTTPS `server { ... }` 块里。
3. 校验配置并平滑重载：
   ```bash
   sudo nginx -t && sudo systemctl reload nginx
   ```
4. 验收两条命令（预期分别是 `HTTP 200` 和 `HTTP 206` 断点续传响应）：
   ```powershell
   curl.exe -4 -fsL https://turinxz.dadian.dpdns.org/fancymumble/releases/latest/download/latest.json
   curl.exe -4 -sI -r 0-1023 https://turinxz.dadian.dpdns.org/fancymumble/releases/download/v0.3.1/FancyMumble_0.3.1_x64-setup.exe
   ```

---

## 三、常见问题速查

| 现象 | 原因 | 怎么处理 |
| :--- | :--- | :--- |
| GitHub Actions 已发版，但 `latest.json` 还是旧版本号 | Nginx / Cloudflare 最多有 60 秒短缓存 | 等 1 分钟再试；如仍旧，在 Debian 上执行 `sudo rm -rf /var/cache/nginx/fancymumble/*` 并到 Cloudflare 面板点 Purge Cache |
| 访问 `/fancymumble/...` 返回 `502` | 美国服务器访问 GitHub 临时失败或 Nginx `resolver` 未生效 | 看 `/var/log/nginx/error.log`，确认服务器能解析 `1.1.1.1` / `github.com` |
| 需要查看哪些文件包含版本号 | — | 以 `scripts/release.ps1` 更新的 5 处 + `Cargo.lock` 为准 |
