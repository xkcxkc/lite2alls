using System;
using System.Drawing;
using System.Windows.Forms;

namespace Lite2alls.App
{
    internal sealed class TrayController : IDisposable
    {
        private readonly NotifyIcon tray;
        private readonly ContextMenuStrip menu = new ContextMenuStrip();
        private readonly Icon icon = Win32Interop.LoadTrayIcon();
        private readonly Lite2allsController app;
        private bool balloonOpensUpdate;

        internal TrayController(Lite2allsController app, MouseHookService gestures)
        {
            this.app = app;
            menu.Items.Add("打开启动台", null, delegate { app.ShowLauncherView("launcher"); });
            menu.Items.Add("快速搜索 (双击 Ctrl)", null, delegate { app.OpenQuickSearch(); });
            menu.Items.Add("最近文件快览", null, delegate { app.OpenQuickPeekRecent(); });
            menu.Items.Add("手势工坊", null, delegate { app.ShowLauncherView("gestures"); });
            menu.Items.Add(new ToolStripSeparator());
            var pauseGesture = menu.Items.Add("暂停鼠标手势", null, delegate { gestures.Paused = !gestures.Paused; });
            var togglePeek = menu.Items.Add("暂停文件快览", null, delegate { app.TogglePeekEnabled(); });
            var toggleSearch = menu.Items.Add("暂停快速搜索", null, delegate { app.ToggleSearchEnabled(); });
            var checkUpdate = menu.Items.Add("检查更新", null, delegate
            {
                app.ShowLauncherView("settings", "system");
                if (app.Updater != null && app.Updater.GetStatus().Phase != "available")
                {
                    System.Threading.Tasks.Task ignore = app.Updater.CheckForUpdateAsync(false);
                    GC.KeepAlive(ignore);
                }
            });
            menu.Opening += delegate
            {
                pauseGesture.Text = gestures.Paused ? "恢复鼠标手势" : "暂停鼠标手势";
                togglePeek.Text = app.State.Peek.Enabled ? "暂停文件快览" : "启用文件快览";
                toggleSearch.Text = app.State.Search.Enabled ? "暂停快速搜索" : "启用快速搜索";
                UpdateStatusDto status = app.Updater != null ? app.Updater.GetStatus() : null;
                checkUpdate.Text = status != null && status.Phase == "available"
                    ? "发现新版本 " + status.LatestVersion + " · 立即更新"
                    : "检查更新";
            };
            menu.Items.Add("偏好设置", null, delegate { app.ShowLauncherView("settings"); });
            menu.Items.Add(new ToolStripSeparator());
            menu.Items.Add("退出 Lite2alls", null, delegate { app.Quit(); });
            tray = new NotifyIcon { Text = "Lite2alls · 启动台 / 手势 / 快览 / 搜索", Icon = icon, ContextMenuStrip = menu, Visible = true };
            tray.MouseClick += delegate(object sender, MouseEventArgs e)
            {
                if (e.Button == MouseButtons.Left) app.ToggleLauncher();
            };
            tray.BalloonTipClicked += delegate
            {
                if (balloonOpensUpdate)
                {
                    balloonOpensUpdate = false;
                    app.ShowLauncherView("settings", "system");
                }
            };
        }

        internal void ShowUpdateAvailable(string version)
        {
            balloonOpensUpdate = true;
            tray.ShowBalloonTip(5000, "Lite2alls 有新版本", "发现 " + version + "，点击打开设置一键更新。", ToolTipIcon.Info);
        }

        internal void ShowUpdatedNotice(string version)
        {
            balloonOpensUpdate = false;
            tray.ShowBalloonTip(4000, "Lite2alls 已更新", "当前已成功升级到 v" + version + "。", ToolTipIcon.Info);
        }

        public void Dispose()
        {
            tray.Visible = false;
            tray.Dispose();
            menu.Dispose();
            if (icon != null) icon.Dispose();
        }
    }
}
