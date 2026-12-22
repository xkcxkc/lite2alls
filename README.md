# Lite2alls

一款面向 Windows 的轻量级桌面效率工具，将应用启动台、全局鼠标手势、空格文件快速预览与全局快速搜索整合在同一个常驻托盘程序中。

名称取自 **Lite**（轻量）+ **All**（整合常用效率功能）+ **2alls**（谐音 *tools*）。

## 主要功能

### 应用启动台
- 分类收纳常用软件、快捷方式和文件夹，适合习惯隐藏桌面图标的用户随时呼出启动
- 支持拖拽添加项目、拼音首字母搜索、自定义排序与编辑
- 支持从 GeekDesk 导入现有分类和应用配置（仅读取原数据，不修改源目录）

### 全局鼠标手势
- 按住鼠标右键滑动即可触发预设动作，并提供实时轨迹与提示反馈
- 支持呼出启动台、快速预览选中文件、启动程序、模拟快捷键、打开设置等动作
- 内置手势录制与管理面板，可自由增删和调整手势

### 文件快速预览
- 在资源管理器或桌面选中文件后，按下 `Space`（支持自定义快捷键）即可直接预览，无需等待对应软件启动
- 支持常见文件与目录：
  - 图片、音频、视频、PDF
  - Markdown、HTML（支持渲染视图与源码切换）、纯文本、代码与 CSV
  - Office 文档（Word / Excel / PowerPoint）
  - CAD 图纸（`.dwg` 缩略图与版本信息、`.dxf` 矢量视图）
  - 文件夹（快速浏览目录内容与结构）
- 支持方向键快速切换同目录下的文件或子文件夹，窗口大小会按内容类型自动适配，也支持手动拖动缩放

### 全局快速搜索
- 连续轻按两次 `Ctrl` 呼出搜索框，支持多词组合、拼音首字母与路径片段，同时搜索本地文件、文件夹与启动台应用
- 资源管理器内直接键入字母或数字可在文件列表右下角呼出搜索栏，本文件夹内命中项支持悬停或方向键实时定位选中
- 打开或保存文件对话框时自动在底部悬挂搜索栏，支持一键跳转到已打开的资源管理器目录；在对话框与资源管理器间切回时支持自动快速切换目录（Quick Switch）
- 搜索结果支持 `Enter` 打开、`Ctrl+Enter` 定位、`Ctrl+P` / `Alt+Space` 直接调用快览预览

### 界面与配置
- 提供液态玻璃（Liquid Glass）与毛玻璃两种外观风格，可在设置中调整模糊、透明度等参数
- 单进程、单托盘图标运行，启动台、手势、快览与搜索共享统一设置界面
- 内置一键在线更新（设置页「系统与更新」或托盘菜单「检查更新」），支持系统代理与可选 GitHub 加速镜像，下载后自动校验 SHA-256 并安全重启替换，保留本地配置与缓存

## 下载使用

前往 [Releases](https://github.com/xkcxkc/lite2alls/releases) 下载最新便携压缩包，解压后直接运行 `Lite2alls.exe` 即可。

## 运行环境

- Windows 10 / 11（64 位）
- .NET Framework 4.8（系统通常已内置）
- Microsoft Edge WebView2 Runtime
- 预览 Excel / PowerPoint 原生视图需本机已安装 Microsoft Office

## 从源码构建

仓库仅包含源码与图标资源。构建前请先从 NuGet 包 `Microsoft.Web.WebView2`（版本 `1.0.2903.40`）中提取以下 3 个文件放入 `lib\webview2\` 目录：

- `Microsoft.Web.WebView2.Core.dll`
- `Microsoft.Web.WebView2.WinForms.dll`
- `WebView2Loader.dll`

然后使用 Windows 自带的 `.NET Framework 4.8` 编译器（`csc.exe`）直接编译，无需安装 Visual Studio：

```bat
git clone https://github.com/xkcxkc/lite2alls.git
cd lite2alls
build.cmd
```

编译完成后，可执行文件与运行所需依赖位于 `dist\Lite2alls\` 目录。

## 命令行参数

| 参数 | 说明 |
| --- | --- |
| `--show` | 打开启动台（默认） |
| `--background` | 后台静默启动到系统托盘 |
| `--toggle` | 切换启动台显示或隐藏 |
| `--settings` | 打开设置界面 |
| `--search` | 打开全局快速搜索 |
| `--preview <path>` | 直接预览指定文件或文件夹 |
| `--exit` | 退出当前运行中的实例 |

## 数据目录

配置文件、图标缓存与本地搜索索引保存在 `%LOCALAPPDATA%\Lite2alls\`。
