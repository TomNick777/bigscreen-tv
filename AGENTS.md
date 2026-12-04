# 本机安装

每次仓库修改通过验证后，在任务结束前运行 `pnpm install:desktop`。此命令重新打包并更新「BigScreen TV」桌面快捷方式指向的 Windows 安装。以脚本验证安装文件和快捷方式成功作为完成条件。

# 自动测试

- **Rust 单元测试与控制面集成测试**：`cargo test --manifest-path src-tauri/Cargo.toml`
- **双实例本机回环串流端到端验收**（无需人工交互，自动完成 mTLS 互信、权限拦截、配置同步、Apollo 启动、Moonlight 配对、真实出流截帧非黑校验与干净退出）：
  - `pnpm acceptance:streaming`
  - 如需保留截帧（`frame1.png`、`frame2.png`）与 `sunshine.log` 供检查，运行：
    `pwsh -NoProfile -File scripts/acceptance-streaming-loopback.ps1 -ArtifactsDir <dir>`
  - **运行条件**：需要在已登录且未锁屏的 Windows 桌面非沙箱环境中执行（允许启动本地进程与访问 `127.0.0.1`），且运行前无已打开的 `bigscreen-tv` 进程及占用 `47990` 端口的系统级 Apollo/Sunshine 服务。
  - **结果判定**：标准输出为单行 JSON，退出码 `0` 为 `PASS`，`1` 为 `FAIL`，`2` 为 `NOT_RUN`。
- **跨机局域网真机串流验收（本机 + Ramas）**：
  - `pnpm acceptance:streaming:lan`（若需先将本机安装包静默部署到 Ramas，加 `-Deploy`；保留截帧与远端 `sunshine.log` 加 `-ArtifactsDir <dir>`）
  - **运行条件**：Ramas 已开机、处于已登录且未锁屏的交互式桌面、SSH 免密可达（默认主机别名 `ramas`），且双端均无运行中的 `bigscreen-tv` 及 `47990` 端口占用。
  - **结果判定**：标准输出为单行 JSON，退出码 `0` 为 `PASS`，`1` 为 `FAIL`，`2` 为 `NOT_RUN`。

