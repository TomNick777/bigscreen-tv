<div align="center">
  <img src="src-tauri/icons/128x128.png" alt="BigScreen TV Logo" width="112" height="112" />
  <h1>BigScreen TV</h1>
  <p><strong>面向 Windows 客厅大屏的 PS5 / Apple TV 风格 10-foot 启动器与手柄控制中心</strong></p>

  <p>
    <a href="https://github.com/TomNick777/bigscreen-tv/releases"><img src="https://img.shields.io/badge/version-v0.1.9-blue.svg" alt="Version" /></a>
    <img src="https://img.shields.io/badge/platform-Windows%20x64-0078D6.svg" alt="Windows x64" />
    <img src="https://img.shields.io/badge/Tauri-2.x-24C8DB.svg" alt="Tauri 2" />
    <img src="https://img.shields.io/badge/React-18%20%2B%20TypeScript-61DAFB.svg" alt="React 18 + TypeScript" />
    <img src="https://img.shields.io/badge/Rust-2021-DEA584.svg" alt="Rust" />
    <a href="https://github.com/TomNick777/bigscreen-tv/releases"><img src="https://img.shields.io/badge/Download-GitHub%20Releases-2ea44f.svg" alt="GitHub Releases" /></a>
  </p>
</div>

---

**BigScreen TV** 基于 **Tauri 2 + React + Rust** 构建，将接入电视或投影仪的 Windows 主机转变为开箱即用的客厅娱乐终端。支持手柄优先的 10-foot 空间焦点导航、全局透明控制中心、Steam / 自定义游戏启动、Moonlight 局域网串流、NAS / 媒体服务器影视刮削与播放、Bilibili 浏览、电视音视频环境自动切换以及手机扫码遥控。

## 核心特性

### 1. 客厅大屏体验与影院暗色视觉
- **10-foot 交互设计**：无边框全屏主界面，内置二维空间焦点导航算法与 UI 交互音效，支持手柄、键盘与鼠标无缝切换。
- **影院暗色视觉**：深色高对比度大屏排版，提供 PS5 沉浸布局与经典横向货架布局，随焦点海报实时切换动态背景与暗角遮罩。

### 2. 全场景手柄 & 键鼠双模控制
- 底层基于 `gilrs` 与 XInput 轮询手柄输入，结合 Win32 `SendInput` 实现多模式切换：
  - **UI 导航模式（`UiNav`）**：主界面、列表、详情页、设置页与控制中心的空间焦点移动与确认，支持方向键长按连发。
  - **虚拟鼠标模式（`VirtualMouse`）**：在第三方应用或网页界面中用摇杆模拟光标移动、点击与滚轮。
  - **播放器模式（`BiliPlayer` / `MediaPlayer`）**：为 B 站网页播放器与内置影视播放器提供手柄控制。
  - **直通模式（`PassThrough`）**：运行本地游戏或串流时自动直通手柄输入，不误触后台主界面。

### 3. 全局浮层控制中心
- 独立的透明置顶窗口（`overlay`），在主界面按下手柄 **Start / Home** 或键盘 **F1 / M**（游戏/串流中按 **Home** 或 **LB+RB+Start**）即可随时呼出：
  - 实时调整 Windows 主音量。
  - 显示当前运行的应用或游戏。可从浮层关闭网页查看器或结束已跟踪的外部进程。Steam 游戏从游戏内退出后，启动器会自动回到前台。
  - 快捷控制内置播放器的播放、暂停、快进、快退和字幕切换。
  - 内置手柄虚拟键盘与常用快捷词条（`4K`、`HDR`、`电影`、`番剧`、`音乐`），方便在电视端输入文字。
  - 恢复桌面环境，以及带二次确认防误触的系统休眠与关机。

### 4. 游戏库与自动回切
- **自动扫描与自定义**：自动读取 Windows 注册表与 Steam 库中的已安装游戏，支持添加/编辑自定义 EXE 游戏（含封面与启动参数）、收藏与排序并记录最近游玩历史。
- **进程守护与自动回切**：启动游戏后自动切换为手柄直通模式并持续追踪进程状态；游戏退出时自动恢复 UI 导航模式并重新聚焦 BigScreen TV 主窗口。

### 5. 局域网串流
- 集成 **Moonlight** 串流管理：支持配置多台串流主机、**Wake-on-LAN** 远程唤醒与主机在线状态检测。
- 支持拉取远程主机应用列表，并自定义串流分辨率、帧率（FPS）与码率（kbps）。
- 从首页或串流页启动时会显示连接阶段。失败后可查看排查提示和可用的 Moonlight 日志，并直接重试同一主机和应用。

### 6. 本地与 NAS 影视中心
- **多源聚合**：支持连接 **Jellyfin / Emby / Plex** 媒体服务器，以及直接挂载 **SMB / WebDAV** 网络共享目录。
- **自动刮削与详情页**：后台自动扫描共享目录并结合 TMDB API 刮削影视海报、背景图与剧集详情。SMB 剧集缺少可用剧照时，可通过 FFmpeg 自动抽帧。详情页显示媒体服务器提供的分辨率，或通过 FFprobe 读取共享文件的分辨率。
- **内置播放器**：随安装包分发的 libVLC 支持播放本地或网络视频。手柄 X、Y 打开字幕和音轨列表，选择会按剧集或影片记住。长按方向键可以加速定位。看剧时按 LT 打开选集，左右切季，上下选集，按 A 播放。RT 跳过已有标记的片头或片尾。自动连播默认开启，播完有 5 秒倒计时，按 B 可取消本次连播。

### 7. 在线视频（Bilibili）
- 支持热门、推荐、关注动态浏览、关键词搜索与账号登录。
- 点击视频会打开内置 WebView 网页播放器，支持手柄与手机遥控播放、快进/快退、音量与弹幕切换。

### 8. 电视显示与音频环境自动切换
- 可在设置中指定电视显示器与电视音频输出设备。
- 支持**启动时自动切换**至电视屏幕与音频通道，并在**退出或关闭主窗口时自动恢复**原有桌面显示器与音频设置。

### 9. 手机扫码遥控
- 在「设置 → 常规与配对 → 手机遥控」显示二维码。手机和电脑连接同一个局域网，用手机浏览器扫码后即可在 **15 分钟**内遥控。
- 可以用方向键、确定和返回操作 BigScreen TV，切换首页、游戏、串流、影视和在线视频页面，调节音量，控制内置播放器与 B 站视频播放。输入片名后，电视会打开影视页并筛选片库。
- 切换电视页面后会话继续有效。回到设置页点击「结束遥控」或隐藏至托盘时可立即关闭会话。

### 10. 生态工具管理与签名自动更新
- **外部工具管理**：自动检测本地 **Moonlight** 与托管 **Apollo** 主机环境，支持在应用内便捷准备。
- **签名自动更新**：基于 `tauri-plugin-updater` 与 GitHub Releases，启动时静默检查新版本并在顶部状态栏提示，可随时在设置页手动确认安装，不打断当前使用。

---

## 快捷键与手柄操作

### 手柄操作
| 按键 | 功能 |
| :--- | :--- |
| `方向键 / 左摇杆` | 移动焦点（支持长按连发） |
| `A` | 确认 / 启动 |
| `B` | 返回上一级 / 关闭浮层 |
| `LB / RB` | 切换顶部主页面 |
| `LT / RT` | 切换页内栏目 |
| `Start / Home` | 呼出或关闭全局控制中心（游戏/串流中用 `Home` 或 `LB+RB+Start`） |

### 键盘与鼠标快捷键
| 按键 | 功能 |
| :--- | :--- |
| `方向键 / WASD` | 移动焦点 |
| `Enter / 空格 / 鼠标左键` | 确认 / 启动 |
| `Esc / Backspace / 鼠标侧键返回` | 返回上一级 / 返回首页 |
| `Q / E` 或 `1 - 6` | 切换主页面（也可直接点击顶部导航） |
| `[ / ]` | 切换页内栏目 |
| `/ 或 Ctrl+F` | 聚焦当前页搜索框 |
| `F1 / M` | 呼出或关闭全局控制中心 |
| `?` | 打开或关闭快捷键说明弹窗 |

---

## 下载与安装

1. 前往 [GitHub Releases](https://github.com/TomNick777/bigscreen-tv/releases) 下载最新的 Windows x64 安装包（`BigScreen TV_<version>_x64-setup.exe`）。
2. 运行安装程序完成安装；同发布渠道的后续版本将在启动时静默检查并提示签名更新。

---

## 本地开发与构建

### 环境要求
- **操作系统**：Windows 10 / 11 (x64)
- **Node.js** & **pnpm**
- **Rust** 工具链（MSVC）与 **Microsoft Edge WebView2 Runtime**

### 常用命令

```powershell
# 安装前端依赖
pnpm install

# 启动开发环境（Vite + Tauri 热重载）
pnpm tauri dev

# 仅构建并校验前端 TypeScript
pnpm build

# 打包 Windows 安装包
pnpm tauri build

# 重新打包 NSIS 安装包并更新本机「BigScreen TV」桌面快捷方式指向的安装
pnpm install:desktop
```

> 关于 GitHub Actions 签名构建与发布新版本的详细说明，请参阅 [RELEASE.md](RELEASE.md)。

---

## 技术栈与项目结构

- **前端**：React 18、TypeScript、Vite 5、Lucide Icons、`qrcode.react`
- **后端（Rust / Tauri 2）**：`gilrs`（手柄）、`windows`（Win32 显示/音频/进程/模拟输入）、`axum`（手机遥控服务）、`reqwest` / `roxmltree`（媒体服务器与 TMDB 刮削）、`tauri-plugin-updater`

```text
├── src/                        # React 前端源码
│   ├── api/                    # Tauri IPC 调用封装
│   ├── hooks/                  # 手柄/键鼠输入、二次导航、串流与自动更新 Hooks
│   ├── overlay/                # 全局透明浮层控制中心 (overlay.html)
│   ├── styles/                 # 客厅大屏与手机遥控主题样式
│   ├── utils/                  # 空间焦点导航、音效、影视库与活动记录
│   ├── views/                  # 首页、游戏、串流、影视、详情页、B站、设置与手机配对页面
│   └── mobileRemote.tsx        # 手机扫码遥控页面 (mobile-remote.html)
├── src-tauri/                  # Tauri / Rust 后端源码
│   ├── src/
│   │   ├── config.rs           # 配置读写与多端合并
│   │   ├── gamepad.rs          # 手柄监听与多模式键鼠模拟
│   │   ├── games.rs            # Steam / 自定义游戏扫描与进程守护
│   │   ├── streaming.rs        # Moonlight 串流与 Wake-on-LAN
│   │   ├── media_server.rs     # Jellyfin / Emby / Plex 客户端
│   │   ├── nas_media.rs        # SMB / WebDAV 浏览与 WebDAV 播放转发
│   │   ├── media_player.rs     # 内置播放窗口、会话与续播记录
│   │   ├── smb_library.rs      # 网络共享媒体扫描与抽帧
│   │   ├── media_scrape.rs     # 后台媒体刮削调度
│   │   ├── media_artwork.rs    # TMDB 海报查找与缓存
│   │   ├── media_details.rs    # 影视与剧集详情解析
│   │   ├── mobile_remote.rs    # 局域网手机扫码遥控服务
│   │   ├── web_viewer.rs       # Bilibili 信息流与内嵌网页查看器
│   │   ├── tools_manager.rs    # Moonlight 检测与下载
│   │   └── windows_sys.rs      # 显示器、音频、音量、电源与浮层管理
│   └── tauri.conf.json         # Tauri 窗口、打包与更新配置
├── scripts/install-desktop.ps1 # 本机 NSIS 打包与桌面快捷方式安装验证脚本
└── RELEASE.md                  # Windows 签名发布与自动更新指南
```

---

## 配置与数据目录

应用配置与托管工具默认保存在 Windows 漫游配置目录下：
- **配置文件**：`%APPDATA%\BigScreen\config.json`
- **托管工具目录**：`%APPDATA%\BigScreen\tools\`

## Windows 桌面验收（Otto / Ramas）

在已登录且解锁的 Windows 桌面，用 PowerShell 7 和仓库的 pnpm 运行。先正常退出正在使用的 BigScreen TV。默认命令解析当前用户及公共桌面的 BigScreen TV 快捷方式，也可以明确指定要验证的常规程序文件。

```powershell
pnpm acceptance:desktop
pnpm acceptance:desktop -Exe .\src-tauri\target\release\bigscreen-tv.exe -ExpectedVersion 0.1.9
```

验收正式交付物时，加上 `-ExpectedSha256 <发布时记录的程序文件SHA256>`。安装器的哈希与程序文件不同。若构建时显式设置了 `BIGSCREEN_BUILD_COMMIT`，还可用 `-ExpectedCommit <提交号>` 核对。缺少该信息时报告为 null。

命令输出 JSON，退出码 0 表示主窗口已完成渲染、位于前台且程序正常退出，1 表示失败，2 表示未运行。使用 pnpm 时可能附带包管理器日志。只需 JSON 的调用方可直接运行 `pwsh -NoProfile -File scripts/acceptance-desktop.ps1` 并读取标准输出。每次运行使用临时配置和 WebView2 目录，跳过设备切换、后台设备发现及更新。缺少隔离能力的旧程序会在启动前报告未运行。

Ramas 关机时没有本机验收结果。待其开机、用户登录并解锁后，在仓库目录运行上述命令。如果快捷方式还指向旧版，可以用 `-Exe` 指定已交付的兼容程序。服务会话、锁屏和已存在的 BigScreen 实例都会阻止验收。此命令只验收本机首页及退出。

同一正常程序的回归命令（包含版本不符及成功两条路径）：

```powershell
pwsh -NoProfile -File scripts/test-acceptance-desktop.ps1 -Exe .\src-tauri\target\release\bigscreen-tv.exe
```

### 双实例本机回环串流验收

在已登录且解锁的 Windows 桌面，且 `47990` 端口未被系统级 Apollo/Sunshine 占用时，可在单机上同时拉起两个隔离实例（Node B 为主机端，Node A 为客户端）自动完成「互信握手 → 未开允许被串流时的权限拦截 → 共享配置同步 → 启用 Apollo 主机端 → 自动配对拉取应用列表 → Moonlight 串流启动与窗口截帧非黑检验 → 干净退出」：

```powershell
pnpm acceptance:streaming
pwsh -NoProfile -File scripts/acceptance-streaming-loopback.ps1 -Exe .\src-tauri\target\release\bigscreen-tv.exe -ArtifactsDir .\tmp-streaming-artifacts
```

### 跨机局域网真机串流验收（本机 + Ramas）

当远端主机（默认 `~/.ssh/config` 中的 `ramas`）已开机、登录并解锁桌面且 SSH 免密可达时，可一键由本机发起跨局域网真机 GPU 编码串流验收（加 `-Deploy` 可自动同步安装本机最新 NSIS 安装包）：

```powershell
pnpm acceptance:streaming:lan
pwsh -NoProfile -File scripts/acceptance-streaming-lan.ps1 -Deploy -ArtifactsDir .\tmp-lan-artifacts
```
