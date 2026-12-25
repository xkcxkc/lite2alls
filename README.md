# Lite2allsRust (v2.0.0)

独立分支为 [xkcxkc/lite2alls 的 `rust` 分支](https://github.com/xkcxkc/lite2alls/tree/rust)。发布包 `Lite2allsRust-v2.0.0-win-x64.zip` 共 1,378,418 B。

本次复核了 Rust 版文件大小、75 项 Cargo 测试及设置页 JS 语法。C# 基线、运行时自检和性能数据沿用 v1.2.5 历史记录。

基于 Rust 完整重写的 **Lite2alls v1.2.5**（Windows x64 GNU 原生宿主 + 动态 `WebView2Loader.dll` COM 绑定），沿用原版零依赖 `web/`（HTML / CSS / JS / WebGL2 液态玻璃）界面，彻底移除 C#、.NET Framework 4.8、WinForms 与托管 WebView2 程序集（`Microsoft.Web.WebView2.Core.dll`、`Microsoft.Web.WebView2.WinForms.dll`）。

## 运行环境要求

- Windows 10 / 11 x64
- **Microsoft Edge WebView2 Runtime**（本机已验证 `159.0.4402.78`）
- **无需 .NET Framework 4.8**，分发目录仅包含 `Lite2allsRust.exe`、`WebView2Loader.dll` 与 `web/`

## 与原版 C# Lite2alls (v1.2.5) 实测对比

| 指标 | C# Lite2alls v1.2.5 | Lite2allsRust v2.0.0 |
| --- | --- | --- |
| 运行时依赖 | .NET Framework 4.8 + WebView2 Runtime | 仅 WebView2 Runtime |
| 主程序体积 | `Lite2alls.exe` 735,744 B (0.70 MiB) | `Lite2allsRust.exe` 2,124,288 B (2.03 MiB, LTO + strip) |
| 托管/原生附带 DLL | Core 603,712 B + WinForms 38,488 B + Loader 165,968 B | 仅 `WebView2Loader.dll` 165,968 B |
| `dist/` 总体积 | 35 文件，1.69 MiB | 33 文件，2,522,418 B (2.41 MiB) |
| PE 资源内嵌 | WinForms/csc 资源 | 纯 Rust COFF `.rsrc` 生成器（无 `windres.exe` 依赖） |
| 单元 / 兼容测试 | 53 项 | 75 项（67 项核心兼容 + 8 项原生 Win32 测试），0 警告 |
| 桌面自检 (`--test`) | — | 10/10 通过（含实机 WebView2 COM 与 `getState` RPC 往返） |
| 200k 索引 Top-K 查询 | — | **8.80 ms** |
| 真实 `search.idx` (937,786 条) | 42,760,613 B (889,028 文件 + 48,758 目录) | 加载 **359.0 ms**，查询 **31.0 ms**，字节级读写一致 |
| 真实 `config.json` (Schema v3) | 3 分类 / 9 规则 / 8 模板 / 32 排除目录 | 只读往返 0 缺失 / 0 偏差 |
| 前端静态校验 (`validate.mjs`) | 通过 | settingsView.js 已通过 node --check |

完整 25 项功能与性能对比见 [comparison.csv](comparison.csv)。

## 目录结构

```text
Lite2allsRust/
├── Lite2allsRust.exe          # 根目录便携可执行文件（Release, LTO + strip）
├── WebView2Loader.dll         # WebView2 原生加载器（165,968 B）
├── dist/
│   └── Lite2allsRust/         # 完整发布目录（exe + WebView2Loader.dll + web/）
├── src/
│   ├── core/                  # 纯 Rust 核心层（配置/迁移/搜索索引/拼音/DTW/DOCX/CAD/更新逻辑）
│   ├── native/                # Win32/COM/钩子/后台扫描/拖放/HUD/背景采样/Range 流/更新器
│   ├── host/                  # WebView2 COM 绑定、资源服务、托盘、三大宿主窗口、控制器与自检
│   ├── lib.rs
│   └── main.rs
├── tests/
│   ├── parity_tests.rs        # 67 项 C# 行为等价与边界兼容测试
│   └── native_tests.rs        # 8 项原生 Win32/COM/流/扫描测试
├── assets/                    # 应用图标、托盘图标、清单与 WebView2Loader.dll
├── web/                       # 含 Rust 版设置页的 31 个前端静态文件
├── build.rs                   # 纯 Rust x86_64 COFF .rsrc 内嵌资源生成器
├── build.py / build.cmd       # 可复现构建脚本（自动复用或按需下载校验 GNU 1.85.0）
├── Cargo.toml / Cargo.lock
└── comparison.csv             # 25 项功能与性能对比清单
```

## 使用方式

> **重要提示**：Rust 版与 C# 版共享单实例互斥体 `Local\Lite2alls.v1.<SID>` 与用户数据目录 `%LOCALAPPDATA%\Lite2alls\`。启动 `Lite2allsRust.exe` 前，请先退出正在运行的 C# 版 `Lite2alls.exe`。

直接运行：

```powershell
.\dist\Lite2allsRust\Lite2allsRust.exe
```

（或根目录便携副本 `.\Lite2allsRust.exe`，两者二进制完全一致，需同目录存在 `WebView2Loader.dll` 与 `web/`。）

### 命令行参数

| 参数 | 说明 |
| --- | --- |
| `--show` | 启动或唤醒主启动器面板 |
| `--background` | 后台静默启动至托盘 |
| `--toggle` | 切换启动器显隐 |
| `--settings` | 打开主设置页 |
| `--peek-settings` | 打开快速预览设置页 |
| `--search` | 唤起全局快速搜索 |
| `--search-settings` | 打开搜索设置页 |
| `--preview <path>` | 直接使用快速预览打开指定文件 |
| `--exit` | 通知正在运行的实例退出 |
| `--relaunch` | 通知实例重启 |
| `--data-dir <dir>` | 指定隔离的数据目录（不影响默认 `%LOCALAPPDATA%\Lite2alls\`） |
| `--screenshot <dir>` | 初始化预览模式截图目录 |
| `--test` | 运行 10 项实机自检（隔离临时目录，只读校验真实配置与索引） |
| `--help` / `-h` | 显示版本与帮助 |

## 自检与验证

```powershell
.\dist\Lite2allsRust\Lite2allsRust.exe --test
```

包含 10 项校验：PE 内嵌资源（`RT_MANIFEST`/`RT_GROUP_ICON`/`RT_RCDATA`）、Shell 图标提取、LNK `SLDF_RUNAS_USER` 标记、单实例 IPC 命名管道与 DACL、目录索引扫描与监听、200k Top-K 查询基准、手势轨迹/HUD 分层窗口、背景采样 BMP 与亮度、真实用户 `config.json`/`search.idx` 只读兼容、以及真实 WebView2 Runtime COM 初始化与 `getState` RPC 往返。

## 在线更新安全保护

Rust 版更新逻辑校验 5 个必需载荷文件（`Lite2allsRust.exe`、`WebView2Loader.dll`、`web/index.html`、`web/peek.html`、`web/search.html`），并主动过滤包含 `rust` 且以 `-win-x64.zip` 结尾的 Release 资产，显式拒绝包含 `Lite2alls.exe` 的旧 C# 压缩包，避免误覆盖。

## 从源码重新构建

仓库已清理 `target/`、`.build/` 与 `vendor/` 中间文件，仅保留干净源码与锁定的 `Cargo.lock`。如需重新编译：

```cmd
build.cmd
```

或使用参数：

```powershell
python build.py              # 自动使用本机 rustc/cargo，否则下载并校验 GNU 1.85.0 到 .build-tmp\
python build.py --portable   # 强制使用隔离的 GNU 1.85.0 工具链
python build.py --offline    # 离线构建（需自备 vendor/ 或 CARGO_HOME 缓存）
python build.py --clean      # 构建并自检通过后自动清理 target/ 与 .build-tmp/
```
