# FancyMumble 发版 SOP（云端优先 · 极简版）

支持三种方式触发自动发版：**GitHub 网页直接点（零环境）**、**美国 Debian 云端仓库（路线 1）**、或 **Windows 本地脚本**。

---

## 一、方式 A：GitHub 网页一键发版（推荐，零本地环境）

改完代码推上 `main` 后，手机或浏览器都能直接发版：
1. 打开仓库的 **Actions -> Release (Windows)**。
2. 点击右上角 **Run workflow**。
3. 在 `version` 输入框填新版本号（例如 `0.3.4`），点击绿色 **Run workflow** 按钮。
4. 云端会自动改齐全部 5 个版本号 + `Cargo.lock`、编译签名、提交打标签并发布 Release。

---

## 二、方式 B：美国 Debian 云端开发目录（路线 1）

将源码放在美国 Debian 服务器上，本地 Windows 可完全不留源码、不装 Rust/Node，只通过 Remote-SSH 编辑：

### 一次性初始化（在 Debian 上执行）
```bash
sudo apt-get update && sudo apt-get install -y git python3
git clone https://github.com/nikanshenme123-gif/FancyMumble.git ~/FancyMumble
cd ~/FancyMumble
chmod +x scripts/release.sh
```
> 注意：**不要在小内存 VPS 上直接跑 `cargo build` / `cargo tauri build`**，改完代码只需推送，让 GitHub Actions 云端打包即可。

### 从 Debian 一键发版
```bash
cd ~/FancyMumble
./scripts/release.sh 0.3.4
# 先演练不改动文件：./scripts/release.sh 0.3.4 --dry-run
```

---

## 三、方式 C：Windows 本地一键发版

在项目根目录的 PowerShell 中执行（把 `0.3.x` 换成新版本号）：
- 日常小修补丁发版（跑 `tsc` + `cargo check`）：
  ```powershell
  .\scripts\release.ps1 0.3.4
  ```
- 大改功能或音视频代码发版（加跑 ESLint、Vitest、Rust 全量测试）：
  ```powershell
  .\scripts\release.ps1 0.3.4 -FullCheck
  ```

---

## 四、发布后验证

等 GitHub Actions 的 **Release (Windows)** 变绿后，运行：
```bash
curl -4 -fsL https://turinxz.dadian.dpdns.org/fancymumble/releases/latest/download/latest.json
```
确认输出中的 `"version"` 已变为最新版本号即可（Nginx 与 CDN 对 `latest.json` 最多缓存 60 秒）。

---

## 五、美国 Debian 服务器 Nginx 一次性配置

只需要配置这一次，以后发新版不用再手动传安装包到服务器：

1. 创建缓存目录与全局缓存区配置：
   ```bash
   sudo mkdir -p /var/cache/nginx/fancymumble
   sudo chown -R www-data:www-data /var/cache/nginx/fancymumble
   echo 'proxy_cache_path /var/cache/nginx/fancymumble levels=1:2 keys_zone=fm_cache:10m max_size=500m inactive=30d use_temp_path=off;' | sudo tee /etc/nginx/conf.d/fancymumble-cache.conf
   ```
2. 将 `docs/nginx-fancymumble-updater.conf` 保存为 `/etc/nginx/conf.d/fancymumble-updater.conf`。
3. 校验配置并重启生效：
   ```bash
   sudo nginx -t && sudo systemctl restart nginx
   ```

---

## 六、常见问题速查

| 现象 | 原因 | 怎么处理 |
| :--- | :--- | :--- |
| GitHub Actions 已发版，但 `latest.json` 还是旧版本号 | Nginx / Cloudflare 最多有 60 秒短缓存 | 等 1 分钟再试；如仍旧，在 Debian 上执行 `sudo rm -rf /var/cache/nginx/fancymumble/*` 并到 Cloudflare 点 Purge Cache |
| 访问 `/fancymumble/...` 返回 `502` | `proxy_buffer_size` 未生效或旧 worker 未重启 | 确认使用 `sudo systemctl restart nginx`，并查看 `/var/log/nginx/error.log` |
| 需要查看哪些文件包含版本号 | — | 以 `scripts/release.ps1` / `scripts/release.sh` 更新的 5 处 + `Cargo.lock` 为准 |
