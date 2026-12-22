using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows.Forms;

namespace Lite2alls.App
{
    internal sealed class TrayController : IDisposable
    {
        private readonly NotifyIcon tray;
        private readonly ContextMenuStrip menu = new ContextMenuStrip();
        private readonly Icon icon = CreateIcon();

        internal TrayController(Lite2allsController app, MouseHookService gestures)
        {
            menu.Items.Add("打开启动台", null, delegate { app.ShowLauncherView("launcher"); });
            menu.Items.Add("最近文件快览", null, delegate { app.OpenQuickPeekRecent(); });
            menu.Items.Add("手势工坊", null, delegate { app.ShowLauncherView("gestures"); });
            menu.Items.Add(new ToolStripSeparator());
            var pauseGesture = menu.Items.Add("暂停鼠标手势", null, delegate { gestures.Paused = !gestures.Paused; });
            var togglePeek = menu.Items.Add("暂停文件快览", null, delegate { app.TogglePeekEnabled(); });
            menu.Opening += delegate
            {
                pauseGesture.Text = gestures.Paused ? "恢复鼠标手势" : "暂停鼠标手势";
                togglePeek.Text = app.State.Peek.Enabled ? "暂停文件快览" : "启用文件快览";
            };
            menu.Items.Add("偏好设置", null, delegate { app.ShowLauncherView("settings"); });
            menu.Items.Add(new ToolStripSeparator());
            menu.Items.Add("退出 Lite2alls", null, delegate { app.Quit(); });
            tray = new NotifyIcon { Text = "Lite2alls · 启动台 / 手势 / 快览", Icon = icon, ContextMenuStrip = menu, Visible = true };
            tray.MouseClick += delegate(object sender, MouseEventArgs e)
            {
                if (e.Button == MouseButtons.Left) app.ToggleLauncher();
            };
        }

        private static Icon CreateIcon()
        {
            using (var bmp = new Bitmap(64, 64))
            using (var g = Graphics.FromImage(bmp))
            using (var path = new GraphicsPath())
            using (var glass = new LinearGradientBrush(new Rectangle(0, 0, 64, 64),
                Color.FromArgb(245, 58, 128, 224), Color.FromArgb(250, 22, 34, 72), 55f))
            using (var border = new Pen(Color.FromArgb(180, 255, 255, 255), 2.5f))
            using (var dot = new SolidBrush(Color.FromArgb(116, 240, 232)))
            using (var pen = new Pen(Color.White, 6))
            {
                g.SmoothingMode = SmoothingMode.AntiAlias;
                path.AddArc(2, 2, 28, 28, 180, 90);
                path.AddArc(34, 2, 28, 28, 270, 90);
                path.AddArc(34, 34, 28, 28, 0, 90);
                path.AddArc(2, 34, 28, 28, 90, 90);
                path.CloseFigure();
                g.FillPath(glass, path);
                g.DrawPath(border, path);
                pen.StartCap = pen.EndCap = LineCap.Round;
                pen.LineJoin = LineJoin.Round;
                g.DrawLines(pen, new[] { new Point(19, 17), new Point(19, 44), new Point(40, 44) });
                g.FillEllipse(dot, 36, 15, 13, 13);
                IntPtr handle = bmp.GetHicon();
                try { using (var source = Icon.FromHandle(handle)) return (Icon)source.Clone(); }
                finally { Win32Interop.DestroyIcon(handle); }
            }
        }

        public void Dispose()
        {
            tray.Visible = false;
            tray.Dispose();
            menu.Dispose();
            icon.Dispose();
        }
    }
}
