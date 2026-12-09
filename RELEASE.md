# Windows 发布与应用更新

GitHub Actions 从当前 GitHub 仓库发布 Windows x64 安装包和更新清单。应用会在启动时静默检查更新，发现新版后在顶部状态栏提示，可随时前往「设置 → 常规与配对 → 软件更新」手动确认下载、验证签名并安装，不打断当前使用。

## 首次配置

1. 在用于发布的公开 GitHub 仓库中保存项目。客户端通过公开的 GitHub Releases 下载文件。
2. 运行 `pnpm tauri signer generate -w <保存到仓库外的私钥路径>` 生成更新签名密钥。
3. 在 `src-tauri/tauri.conf.json` 的 `plugins.updater` 中设置公钥和公开更新地址。本机安装包和 GitHub 发布包共用这份配置。在 Actions secrets 中设置 `TAURI_SIGNING_PRIVATE_KEY`，值为私钥文件内容。私钥有密码时，再设置 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`。后续版本继续使用同一对签名密钥。

## 发布新版本

1. 更新 `src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml` 和 `package.json` 的版本。运行 `cargo check --manifest-path src-tauri/Cargo.toml` 同步 Cargo 锁文件。
2. 提交变更并推送与应用版本一致的标签，例如 `v0.1.1`。发布流程会生成包含签名安装包和 `latest.json` 的 GitHub Release 草稿。
3. 在 GitHub Releases 发布草稿，使客户端能从公开地址读取新版本的更新清单。旧本机安装包若没有配置更新渠道，需要先安装一个已配置的版本。
