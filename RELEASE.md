# Windows 发布与应用更新

GitHub Actions 从当前 GitHub 仓库发布 Windows x64 安装包和更新清单。安装了该发布渠道版本的用户会在启动时自动检查更新，发现新版后会自动下载、验证签名并启动安装。失败时可在「设置」中重试。

## 首次配置

1. 在用于发布的公开 GitHub 仓库中保存项目。客户端通过公开的 GitHub Releases 下载文件。
2. 运行 `pnpm tauri signer generate -w <保存到仓库外的私钥路径>` 生成更新签名密钥。
3. 在仓库的 Actions variables 中设置 `TAURI_SIGNING_PUBLIC_KEY`，值为公钥文件内容。在 Actions secrets 中设置 `TAURI_SIGNING_PRIVATE_KEY`，值为私钥文件内容。私钥有密码时，再设置 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`。后续版本继续使用同一对签名密钥。

## 发布新版本

1. 更新 `src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml` 和 `package.json` 的版本。运行 `cargo check --manifest-path src-tauri/Cargo.toml` 同步 Cargo 锁文件。
2. 提交变更并推送与应用版本一致的标签，例如 `v0.1.1`。发布流程会生成包含签名安装包和 `latest.json` 的 GitHub Release 草稿。
3. 在 GitHub Releases 发布草稿。首次接入时，从该 Release 下载并安装一次。后续同渠道版本可在应用内更新。
