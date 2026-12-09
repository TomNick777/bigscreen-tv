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

**BigScreen TV** 基于 **Tauri 2 + React + Rust** 构建，将接入电视或投影仪的 Windows 主机转变为开箱即用的客厅娱乐终端。支持手柄优先的 10-foot 空间焦点导航、全局透明控制中心、Steam / 自定义游戏启动、Moonlight 局域网与 Tailscale 跨网串流、NAS / 媒体服务器影视刮削与播放、Bilibili 浏览、电视音视频环境自动切换以及手机扫码遥控。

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

### 5. 游戏串流与多机互信
- **托管串流主机与一键开播**：内置托管 **Apollo** 主机引擎与 **Moonlight** 客户端（随安装包分发），在串流页开启「允许被串流」即可自动配置本机主机环境与防火墙；支持一键串流虚拟桌面，或在「串流 → 查看应用」中选择「当前屏幕（`Current Display`）」直接串流主机正在显示的画面。
- **局域网发现、mTLS 互信与配置同步**：通过 mDNS 自动发现局域网内其他 BigScreen TV 设备，基于自签名证书与 mTLS 双向认证建立互信；支持完整互信（自动同步共享影视源与设置）或仅授权串流的「仅串流」模式，也支持手动添加主机、**Wake-on-LAN** 远程唤醒、在线检测与自定义分辨率、帧率（FPS）及码率（kbps）。
- **连接阶段反馈与断线自动恢复**：从首页或串流页启动时会实时显示连接阶段，失败后可查看排查提示与可用 Moonlight 日志并直接重试；已建立的串流遇传输中断或主机引擎退出时会自动等待恢复并重连一次。
- **Tailscale 跨网串流**：两台 Windows 电脑安装 Tailscale 并加入同一网络后，在 BigScreen TV 的串流页分别开启「跨网串流」。选择发现的设备，首次在主机上确认，即可自动配对和启动。设备列表显示局域网或 Tailscale 的直连、中继状态。Tailscale 负责跨网传输，路由器无需做端口转发。
- **智能多路径探测与画质自适应**：同一台已互信主机同时存在局域网和 Tailscale 地址时，客户端先探测局域网，250 毫秒内无答复则并行探测 Tailscale，并在核验主机身份与权限后开播；起播超时或无视频时可自动切换备用已互信地址并沿用已有配对。自动画质档在局域网与 Tailscale 直连下按屏幕适配，中继时最高 720p / 60 FPS / 8 Mbps，连接类型暂未知时 Tailscale 最高 1080p / 60 FPS / 12 Mbps（手动设置始终生效）。
- **iPhone 串流配对**：iPhone 使用 [Moonlight Game Streaming](https://apps.apple.com/app/moonlight-game-streaming/id1000551566) 接收画面。在 Windows 主机启动本机串流，打开「串流 → 配对 iPhone」，在 Moonlight 添加面板显示的地址，再在 BigScreen TV 输入四位 PIN。跨网时两端连接同一 Tailscale 网络，蜂窝网络优先使用面板显示的 IPv6 地址。首次开启跨网串流时，若主机已启动，请重启一次本机串流。如果 Moonlight 要求在局域网添加主机，先在同一 Wi-Fi 配对，再添加跨网地址。

### 6. 本地与 NAS 影视中心
- **多源聚合**：支持连接 **Jellyfin / Emby / Plex** 媒体服务器，以及直接挂载 **SMB / WebDAV** 网络共享目录。
- **自动刮削与手动校正**：后台自动扫描共享目录并结合 TMDB API 刮削影视海报、背景图与剧集详情，支持在详情页手动搜索修正匹配结果。SMB 剧集缺少可用剧照时，可通过 FFmpeg 自动抽帧。详情页显示媒体服务器提供的分辨率，或通过 FFprobe 读取共享文件的分辨率。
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

# 运行 Rust 单元测试与控制面集成测试
cargo test --manifest-path src-tauri/Cargo.toml

# 打包 Windows 安装包
pnpm tauri build

# 重新打包 NSIS 安装包并更新本机「BigScreen TV」桌面快捷方式指向的安装
pnpm install:desktop
```

> 关于 GitHub Actions 签名构建与发布新版本的详细说明，请参阅 [RELEASE.md](RELEASE.md)。

---

## 技术栈与项目结构

- **前端**：React 18、TypeScript、Vite 5、Lucide Icons、`qrcode.react`
- **后端（Rust / Tauri 2）**：`gilrs`（手柄）、`windows`（Win32 显示/音频/进程/模拟输入）、`axum`（手机遥控、mTLS 节点服务与验收控制面）、`rustls` / `rcgen` / `mdns-sd`（局域网设备发现与双向认证）、`libloading`（libVLC 播放引擎）、`reqwest` / `roxmltree`（媒体服务器与 TMDB 刮削）、`tauri-plugin-updater`

```text
├── src/                        # React 前端源码
│   ├── api/                    # Tauri IPC 调用封装与缓存
│   ├── hooks/                  # 手柄/键鼠输入、二次导航、二次确认、串流与自动更新 Hooks
│   ├── overlay/                # 全局透明浮层控制中心 (overlay.html)
│   ├── styles/                 # 客厅大屏与手机遥控样式
│   ├── utils/                  # 空间焦点导航、音效、影视库与活动记录
│   ├── views/                  # 首页、游戏、串流、iPhone 配对、影视、手动刮削、详情页、B站、设置与手机配对页面
│   └── mobileRemote.tsx        # 手机扫码遥控页面 (mobile-remote.html)
├── src-tauri/                  # Tauri / Rust 后端源码
│   ├── src/
│   │   ├── config.rs           # 配置读写与多端合并
│   │   ├── gamepad.rs          # 手柄监听与多模式键鼠模拟
│   │   ├── games.rs            # Steam / 自定义游戏扫描与进程守护
│   │   ├── host_engine.rs      # 托管 Apollo 串流主机引擎与防火墙配置
│   │   ├── streaming.rs        # Moonlight 串流、自动重连与 Wake-on-LAN
│   │   ├── peer.rs             # mDNS 发现、设备互信、权限校验与配置同步
│   │   ├── peer_tls.rs         # 自签名证书与 mTLS 双向认证
│   │   ├── tailscale.rs        # Tailscale 状态检测与跨网节点发现
│   │   ├── media_server.rs     # Jellyfin / Emby / Plex 客户端
│   │   ├── nas_media.rs        # SMB / WebDAV 浏览与 WebDAV 播放转发
│   │   ├── smb_connection.rs   # SMB 会话复用与连接管理
│   │   ├── smb_library.rs      # 网络共享媒体扫描与抽帧
│   │   ├── media_player.rs     # 内置播放会话、音轨/字幕记忆与续播记录
│   │   ├── libvlc_engine.rs    # libVLC 播放引擎绑定
│   │   ├── media_scrape.rs     # 后台媒体刮削调度与手动匹配
│   │   ├── media_artwork.rs    # TMDB 海报查找与缓存
│   │   ├── media_details.rs    # 影视与剧集详情解析
│   │   ├── mobile_remote.rs    # 局域网手机扫码遥控服务
│   │   ├── web_viewer.rs       # Bilibili 信息流与内嵌网页查看器
│   │   ├── tools_manager.rs    # Moonlight / Apollo 工具检测与下载
│   │   ├── windows_sys.rs      # 显示器、音频、音量、电源与浮层管理
│   │   └── acceptance.rs       # 隔离验收模式与本地控制面接口
│   └── tauri.conf.json         # Tauri 窗口、打包与更新配置
├── scripts/                    # 构建打包、本机安装与自动化验收脚本
│   ├── install-desktop.ps1     # 本机 NSIS 打包与桌面快捷方式安装验证
│   ├── prepare-player.ps1      # 准备内置 libVLC 播放组件
│   ├── prepare-streaming.ps1   # 准备内置 Moonlight / Apollo 组件
│   ├── AcceptanceCommon.ps1    # 验收脚本公共模块（Win32/截帧/节点互信）
│   └── acceptance-*.ps1        # 桌面、本机回环与跨机局域网/Tailscale 验收脚本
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

SSH 主机名解析不稳定时，可传入 `-RemoteAddress <IP>`，脚本仍使用 SSH 别名原有的主机密钥校验。报告记录 Moonlight 启动、窗口就绪和首次采到非黑画面的耗时。画面采样从视频窗口可见时开始。可加 `-VerifyPairingRepair`，检查已有配对能直接开播，并在隔离主机中移除媒体配对后验证自动补配对。

可加 `-VerifyIphonePairing`。脚本通过独立的 Moonlight PC 配置发起与 iPhone 相同的 PIN 配对，并验证关闭本机串流后拒绝提交 PIN。iPhone 的显示、触控和手柄仍需真机验收。

已建立的串流遇到传输中断时，BigScreen 会等待主机恢复并自动重连一次。新版主机通过已认证的状态请求报告串流引擎退出，客户端可以提前开始恢复。GameStream 端口连续两次明确拒绝连接也会触发恢复。回环与跨机验收会终止隔离的主机引擎，记录恢复窗口的时间，并检查原串流请求能否恢复画面。

本机回环报告在首次开播、自动恢复和手动重连三个阶段分别记录 `window_ready_ms` 和 `first_verified_frame_ms`。计时从发起串流请求或终止隔离引擎开始，到接收窗口第一次采到预先绘制的主机色块为止。采样间隔约为 100 毫秒，结果用于比较本机串流的启播和恢复耗时。

主机已有活动显示器时，可在「串流 → 查看应用」选择「当前屏幕」，直接串流主机正在显示的画面。Moonlight 应用列表中显示为 `Current Display`。一键「串流桌面」仍使用虚拟桌面。回环验收可加 `-AppName 'Current Display'` 验证当前屏幕。

### 串流输入到画面测量

在本机双实例回环验收中，可增加 `-MeasureInput` 测量 16 次按键到画面的耗时。

```powershell
pwsh -NoProfile -File scripts/acceptance-streaming-loopback.ps1 -MeasureInput
```

跨机比较时，先用被测软件打开远端桌面。在主机的交互式桌面运行下面的标记。在客户端运行第二条命令，将 `-WindowHandle` 换成接收窗口的句柄，并在四秒内把焦点切到接收窗口。两机都需要 PowerShell 7 以及 `scripts/measure-streaming-input.ps1` 和 `scripts/StreamingInputProbe.cs`。

```powershell
pwsh -NoProfile -File scripts/measure-streaming-input.ps1 -Target
pwsh -NoProfile -File scripts/measure-streaming-input.ps1 -WindowHandle $receiverHwnd -Samples 30
```

计时从客户端发出按键开始，到客户端屏幕采样首次看到主机色块变化为止。JSON 保留逐次结果、中位数、P95、最大值和超时数。与其他软件比较时，两边使用同一对设备、线路、分辨率和帧率，并使用跨机的 `foreground_keyboard` 模式。回环验收的 `window_message` 模式用于本机回归。

### 跨网真机串流验收

两端需登录同一 Tailscale 网络且拥有 IPv4 地址。保留跨机局域网验收的 Windows 与 SSH 条件，使用 `-RemoteHost` 指定远端 SSH 别名。脚本让隔离实例只通过 Tailscale 发现并连接，验证互信、配对、出流截帧、重连和撤销授权。报告记录串流时的直连地址或中继区域。同一局域网可先验收 Tailscale 通道，异地网络可进一步实测公网环境。

```powershell
pnpm acceptance:streaming:wan
```
