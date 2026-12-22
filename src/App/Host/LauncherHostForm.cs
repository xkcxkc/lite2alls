using System;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows.Forms;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;
using Lite2alls.Core;
using W = Lite2alls.App.Win32Interop;

namespace Lite2alls.App
{
    internal sealed class LauncherHostForm : Form
    {
        internal const string PageUrl = Lite2allsResources.Origin + "index.html";
        internal readonly Lite2allsController Controller;
        internal readonly AppPaths Paths;
        internal readonly Lite2allsResources Resources;
        internal readonly BackdropCapture ScreenBackdrop = new BackdropCapture();
        internal readonly JavaScriptSerializer Json = new JavaScriptSerializer { MaxJsonLength = 67108864 };
        internal AppState State { get { return Controller.State; } }
        internal bool Preview { get { return Controller.Preview; } }
        internal CoreWebView2 Browser { get { return web == null || web.IsDisposed ? null : web.CoreWebView2; } }
        internal int PageVersion { get; private set; }
        internal string BrowserFailure { get; private set; }

        private readonly WebBridgeHandler bridge;
        private readonly Timer idle = new Timer { Interval = 180000 };
        private readonly Timer retry = new Timer { Interval = 1500 };
        private readonly Icon appIcon;
        private WebView2 web;
        private bool dragging, resizing, maximized, positioned, closing, loaded, registered, zoomNormalized;
        private Rectangle restoreBounds;
        private int suppressBlur;
        private int shellLaunchDepth;
        private bool pageHoldsBlur, navigationFailed;
        private string currentView = "launcher";
        private string currentAnchor;
        private Point dragOrigin, dragWindow;
        private int lastCapture;
        private string[] conflicts = new string[0];

        internal LauncherHostForm(Lite2allsController controller)
        {
            Controller = controller;
            Paths = controller.Paths;
            Resources = new Lite2allsResources(Paths, ScreenBackdrop);
            bridge = new WebBridgeHandler(this);
            Text = "Lite2alls";
            appIcon = W.LoadAppWindowIcon();
            if (appIcon != null) Icon = appIcon;
            FormBorderStyle = FormBorderStyle.None;
            StartPosition = FormStartPosition.Manual;
            AutoScaleMode = AutoScaleMode.None;
            ShowInTaskbar = false;
            TopMost = true;
            BackColor = NeutralBackColor();
            idle.Tick += delegate
            {
                idle.Stop();
                if (!Visible && State.Glass.LowMemoryMode) { retry.Stop(); ReleaseWeb(); }
            };
            retry.Tick += delegate { retry.Stop(); Warm(); };
            LocationChanged += delegate
            {
                if (Visible && !closing && (dragging || resizing)) SliceBackdropThrottled(false);
            };
            SizeChanged += delegate
            {
                ApplyWindowRegion();
                if (Visible && !closing && resizing) SliceBackdropThrottled(false);
            };
        }

        protected override CreateParams CreateParams
        {
            get
            {
                CreateParams cp = base.CreateParams;
                cp.ClassStyle |= W.CS_DROPSHADOW;
                return cp;
            }
        }

        private Color NeutralBackColor()
        {
            if (State != null && State.Glass != null && State.Glass.Appearance == "dark")
                return Color.FromArgb(24, 31, 44);
            return Color.FromArgb(236, 241, 248);
        }

        internal void ApplyWindowRegion()
        {
            if (closing || !IsHandleCreated || Width <= 0 || Height <= 0) return;
            double scale = DeviceDpi / 96.0;
            int r = Math.Min((int)Math.Round(State.Glass.CornerRadius * scale), Math.Min(Width, Height) / 2);
            if (maximized) r = Math.Min(r, (int)Math.Round(12 * scale));
            if (r < 0) r = 0;
            IntPtr rgn = W.CreateRoundRectRgn(0, 0, Width + 1, Height + 1, r * 2, r * 2);
            if (rgn != IntPtr.Zero && W.SetWindowRgn(Handle, rgn, true) == 0) W.DeleteObject(rgn);
        }

        protected override void OnHandleCreated(EventArgs e)
        {
            base.OnHandleCreated(e);
            if (DesignMode) return;
            registered = W.WTSRegisterSessionNotification(Handle, 0);
            ApplyWindowRegion();
        }

        protected override void OnHandleDestroyed(EventArgs e)
        {
            if (registered) W.WTSUnRegisterSessionNotification(Handle);
            registered = false;
            base.OnHandleDestroyed(e);
        }

        protected override void WndProc(ref Message m)
        {
            if (m.Msg == W.WM_GETMINMAXINFO && !closing)
            {
                var mmi = (W.MINMAXINFO)Marshal.PtrToStructure(m.LParam, typeof(W.MINMAXINFO));
                double s = DeviceDpi / 96.0;
                mmi.ptMinTrackSize.X = (int)Math.Round(720 * s);
                mmi.ptMinTrackSize.Y = (int)Math.Round(500 * s);
                Rectangle area = Screen.FromHandle(Handle).WorkingArea;
                mmi.ptMaxTrackSize.X = (int)Math.Floor(area.Width * 0.96);
                mmi.ptMaxTrackSize.Y = (int)Math.Floor(area.Height * 0.96);
                Marshal.StructureToPtr(mmi, m.LParam, true);
                m.Result = IntPtr.Zero;
                return;
            }
            if (m.Msg == W.WM_ENTERSIZEMOVE) resizing = true;
            else if (m.Msg == W.WM_EXITSIZEMOVE)
            {
                bool wasResizing = resizing;
                resizing = false;
                if (wasResizing && Visible && !closing)
                {
                    ApplyWindowRegion();
                    SliceBackdropThrottled(true);
                    if (!maximized && !Preview)
                    {
                        double s = DeviceDpi / 96.0;
                        AppState next = Json.Deserialize<AppState>(Json.Serialize(State));
                        next.Glass.WindowWidth = Math.Max(720, (int)Math.Round(Width / s));
                        next.Glass.WindowHeight = Math.Max(500, (int)Math.Round(Height / s));
                        Controller.Commit(next);
                    }
                }
            }
            base.WndProc(ref m);
            if (m.Msg == 0x7e || m.Msg == 0x2b1 || m.Msg == 0x218)
            {
                Controller.RecoverHooks();
                if (m.Msg == 0x7e) positioned = false;
                if (IsHandleCreated && !closing) BeginInvoke((Action)delegate
                {
                    if (closing || !Visible) return;
                    ApplyBounds();
                    CaptureMonitorBackdrop();
                    Post(new { type = "__backdrop", data = BackdropInfo() });
                });
            }
            else if (m.Msg == 0x2E0 && !closing)
            {
                ApplyWindowRegion();
                if (web != null) NormalizeWebZoom(web);
            }
        }

        internal void StartBackground()
        {
            Warm();
            idle.Start();
        }

        internal async void CheckProcesses()
        {
            try
            {
                conflicts = await SingleInstanceIpc.DetectConflictingProcesses();
                Post(new { type = "conflicts", processes = conflicts });
            }
            catch (Exception ex) { Report(ex.Message); }
        }

        private void ApplyBounds()
        {
            Rectangle area = Screen.FromPoint(Preview ? Screen.PrimaryScreen.Bounds.Location : Cursor.Position).WorkingArea;
            if (Preview) area = Screen.PrimaryScreen.Bounds;
            double scale = DeviceDpi / 96.0;
            int w = Math.Min((int)Math.Floor(area.Width * 0.94), Math.Max((int)Math.Round(720 * scale), (int)Math.Round(State.Glass.WindowWidth * scale)));
            int h = Math.Min((int)Math.Floor(area.Height * 0.94), Math.Max((int)Math.Round(500 * scale), (int)Math.Round(State.Glass.WindowHeight * scale)));
            var size = new Size(w, h);
            if (!positioned || Size != size)
                Bounds = new Rectangle(area.Left + (area.Width - size.Width) / 2,
                    area.Top + (area.Height - size.Height) / 2, size.Width, size.Height);
            positioned = true;
            ApplyWindowRegion();
        }

        internal bool OwnsWindow(IntPtr hwnd)
        {
            return hwnd != IntPtr.Zero && IsHandleCreated && (hwnd == Handle || W.GetAncestor(hwnd, 3) == Handle);
        }

        internal bool CanAcceptSearchDrop
        {
            get { return !closing && Visible && !Preview && currentView == "launcher" && !pageHoldsBlur && suppressBlur == 0; }
        }

        internal bool AddDroppedPathFromSearch(string path)
        {
            string categoryName = bridge.AddPathDirect(path);
            if (string.IsNullOrEmpty(categoryName)) return false;
            Post(new { type = "searchDropAdded", count = 1, categoryName });
            return true;
        }

        internal void ShowView(string view, string anchor = null)
        {
            if (closing) return;
            currentView = view;
            currentAnchor = anchor;
            idle.Stop();
            BackColor = NeutralBackColor();
            ApplyBounds();
            if (!Visible) CaptureMonitorBackdrop();
            if (navigationFailed) ReleaseWeb();
            Warm();
            Show();
            if (!Preview) W.BringToFront(Handle, TopMost);
            Activate();
            if (!Preview && Controller.Search != null) Controller.Search.KeepAboveLauncher();
            if (loaded) { web.Focus(); PushView(); }
        }

        private void PushView()
        {
            Post(new { type = "view", view = currentView, anchor = currentAnchor });
            currentAnchor = null;
        }

        internal void HideLauncher()
        {
            if (Preview || closing) return;
            pageHoldsBlur = dragging = resizing = maximized = false;
            Hide();
            ScreenBackdrop.ClearScreenSnapshot();
            idle.Stop();
            if (State.Glass.LowMemoryMode) idle.Start();
        }

        protected override void OnActivated(EventArgs e)
        {
            base.OnActivated(e);
            if (!closing && !Preview && Visible && Controller.Search != null)
            {
                Controller.Search.KeepAboveLauncher();
                if (IsHandleCreated)
                {
                    BeginInvoke(new Action(delegate
                    {
                        if (!closing && Visible && Controller.Search != null)
                            Controller.Search.KeepAboveLauncher();
                    }));
                }
            }
        }

        protected override void OnDeactivate(EventArgs e)
        {
            base.OnDeactivate(e);
            if (!closing && !Preview && IsHandleCreated)
                BeginInvoke(new Action(CheckBlur));
        }

        internal void CheckBlur()
        {
            if (closing || !Visible || Preview || dragging || resizing || pageHoldsBlur || suppressBlur > 0) return;
            if (Controller.Search != null && Controller.Search.IsDraggingFile) return;
            if (State == null || !State.Launcher.CloseOnBlur) return;
            IntPtr fg = W.GetForegroundWindow();
            if (OwnsWindow(fg)) return;
            if (Controller.Search != null && Controller.Search.Visible && !Controller.Search.Compact &&
                Controller.Search.DialogHandle == IntPtr.Zero && Controller.Search.OwnsWindow(fg))
                return;
            HideLauncher();
            if (Controller.Search != null && Controller.Search.Visible && !Controller.Search.Compact &&
                Controller.Search.DialogHandle == IntPtr.Zero)
                Controller.Search.CheckBlur();
        }

        internal T WithDialog<T>(Func<T> action)
        {
            suppressBlur++;
            try { return action(); }
            finally { suppressBlur--; }
        }

        internal void BeginShellLaunch()
        {
            suppressBlur++;
            if (++shellLaunchDepth == 1 && Visible && IsHandleCreated)
                W.SetWindowPos(Handle, new IntPtr(-2), 0, 0, 0, 0, 0x0013);
        }

        internal void EndShellLaunch()
        {
            if (shellLaunchDepth > 0 && --shellLaunchDepth == 0 && !closing && Visible && IsHandleCreated)
                W.SetWindowPos(Handle, new IntPtr(-1), 0, 0, 0, 0, 0x0013);
            if (suppressBlur > 0) suppressBlur--;
        }

        internal void HoldBlur(bool hold) { pageHoldsBlur = hold; }

        internal void Drag(string action)
        {
            Point cursor = Cursor.Position;
            if (action == "beginDrag")
            {
                dragging = true;
                dragOrigin = cursor;
                dragWindow = Location;
                return;
            }
            if (!dragging) return;
            if (maximized) maximized = false;
            Location = new Point(dragWindow.X + cursor.X - dragOrigin.X, dragWindow.Y + cursor.Y - dragOrigin.Y);
            if (action == "endDrag") dragging = false;
            SliceBackdropThrottled(!dragging);
        }

        internal void BeginResize(string edge)
        {
            int dir = 0;
            switch (edge)
            {
                case "w": dir = 1; break;
                case "e": dir = 2; break;
                case "n": dir = 3; break;
                case "nw": dir = 4; break;
                case "ne": dir = 5; break;
                case "s": dir = 6; break;
                case "sw": dir = 7; break;
                case "se": dir = 8; break;
                default: return;
            }
            maximized = false;
            resizing = true;
            W.ReleaseCapture();
            W.SendMessage(Handle, W.WM_SYSCOMMAND, (IntPtr)(0xF000 + dir), IntPtr.Zero);
        }

        internal bool ToggleMaximize()
        {
            Rectangle area = Screen.FromHandle(Handle).WorkingArea;
            if (!maximized)
            {
                restoreBounds = Bounds;
                int padX = Math.Max(12, (int)Math.Round(area.Width * 0.03));
                int padY = Math.Max(12, (int)Math.Round(area.Height * 0.03));
                Bounds = new Rectangle(area.Left + padX, area.Top + padY,
                    Math.Max(720, area.Width - padX * 2), Math.Max(500, area.Height - padY * 2));
                maximized = true;
            }
            else
            {
                maximized = false;
                if (restoreBounds.Width >= 720 && restoreBounds.Height >= 500) Bounds = restoreBounds;
                else ApplyBounds();
            }
            ApplyWindowRegion();
            SliceBackdropThrottled(true);
            return maximized;
        }

        private object BackdropInfo()
        {
            var frame = ScreenBackdrop.Latest;
            return frame == null ? null : new
            {
                seq = frame.Seq,
                url = "/__backdrop?seq=" + frame.Seq,
                luminance = frame.Luminance,
                width = frame.Width,
                height = frame.Height
            };
        }

        private void CaptureMonitorBackdrop()
        {
            if (Preview)
            {
                ScreenBackdrop.SliceRegion(Bounds);
                lastCapture = Environment.TickCount;
                return;
            }
            try
            {
                W.DwmFlush();
                Rectangle mon = Screen.FromPoint(Visible ? new Point(Left + Width / 2, Top + Height / 2) : Cursor.Position).Bounds;
                ScreenBackdrop.CaptureScreenSnapshot(mon);
                ScreenBackdrop.SliceRegion(Bounds);
                lastCapture = Environment.TickCount;
            }
            catch (Exception ex) { Report(ex.Message); }
        }

        private void SliceBackdropThrottled(bool force)
        {
            if (!force && (!State.Glass.LiveDragRefraction || State.Glass.LowMemoryMode || unchecked((uint)(Environment.TickCount - lastCapture)) < 18))
                return;
            if (!ScreenBackdrop.HasScreenSnapshot) return;
            try
            {
                BackdropSnapshot snap = ScreenBackdrop.SliceRegion(Bounds);
                lastCapture = Environment.TickCount;
                if (snap != null) Post(new { type = "__backdrop", data = BackdropInfo() });
            }
            catch (Exception ex) { Report(ex.Message); }
        }

        internal object RefreshBackdrop()
        {
            try
            {
                if (!Visible) CaptureMonitorBackdrop();
                else if (ScreenBackdrop.HasScreenSnapshot)
                {
                    ScreenBackdrop.SliceRegion(Bounds);
                    lastCapture = Environment.TickCount;
                }
                Post(new { type = "__backdrop", data = BackdropInfo() });
            }
            catch (Exception ex) { Report(ex.Message); }
            return BackdropInfo();
        }

        internal object ClientState()
        {
            return new
            {
                state = State,
                view = currentView,
                anchor = currentAnchor,
                backdrop = BackdropInfo(),
                conflicts = conflicts,
                preview = Preview,
                elevated = W.IsCurrentProcessElevated(),
                captureExcluded = false,
                version = AppVersion.Current
            };
        }

        internal void OnStateCommitted(GlassSettings oldGlass, GlassSettings newGlass)
        {
            Color nextBg = NeutralBackColor();
            if (BackColor != nextBg) BackColor = nextBg;
            if (!resizing && (oldGlass.WindowWidth != newGlass.WindowWidth || oldGlass.WindowHeight != newGlass.WindowHeight))
            {
                ApplyBounds();
                if (Visible) SliceBackdropThrottled(true);
            }
            else if (oldGlass.CornerRadius != newGlass.CornerRadius)
            {
                ApplyWindowRegion();
            }
            Post(new { type = "stateChanged" });
        }

        internal void Report(string message) { Controller.Report(message); }

        private async void Warm()
        {
            if (web != null || closing) return;
            var control = new WebView2
            {
                Dock = DockStyle.Fill,
                DefaultBackgroundColor = NeutralBackColor(),
                AllowExternalDrop = true
            };
            web = control;
            try
            {
                Controls.Add(control);
                CoreWebView2Environment env = await Controller.WebEnv.GetAsync();
                if (control != web || closing || control.IsDisposed) return;
                await control.EnsureCoreWebView2Async(env);
                if (control != web || closing || control.IsDisposed) return;
                CoreWebView2 browser = control.CoreWebView2;
                browser.ProcessFailed += delegate(object sender, CoreWebView2ProcessFailedEventArgs e)
                {
                    if (control != web || closing) return;
                    BrowserFailure = e.ProcessFailedKind.ToString();
                    Report("Launcher WebView2 " + BrowserFailure);
                    BeginInvoke((Action)delegate { if (control == web) Rebuild(); });
                };
                browser.Settings.AreHostObjectsAllowed = false;
                browser.Settings.AreDefaultContextMenusEnabled = false;
                browser.Settings.AreDevToolsEnabled = false;
                browser.Settings.AreDefaultScriptDialogsEnabled = false;
                browser.Settings.IsZoomControlEnabled = false;
                browser.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All);
                browser.WebResourceRequested += Resources.Requested;
                browser.NavigationStarting += delegate(object sender, CoreWebView2NavigationStartingEventArgs e)
                {
                    e.Cancel = !Lite2allsResources.TrustedPage(e.Uri, "/index.html");
                    if (!e.Cancel)
                    {
                        PageVersion++;
                        pageHoldsBlur = dragging = false;
                        loaded = false;
                    }
                };
                browser.NewWindowRequested += delegate(object sender, CoreWebView2NewWindowRequestedEventArgs e) { e.Handled = true; };
                browser.PermissionRequested += delegate(object sender, CoreWebView2PermissionRequestedEventArgs e)
                {
                    e.State = CoreWebView2PermissionState.Deny;
                };
                browser.WebMessageReceived += delegate(object sender, CoreWebView2WebMessageReceivedEventArgs e)
                {
                    if (control == web && Lite2allsResources.TrustedPage(e.Source, "/index.html"))
                        bridge.Receive(browser, e);
                };
                browser.NavigationCompleted += delegate(object sender, CoreWebView2NavigationCompletedEventArgs e)
                {
                    if (control != web) return;
                    if (!e.IsSuccess && e.WebErrorStatus == CoreWebView2WebErrorStatus.OperationCanceled) return;
                    loaded = e.IsSuccess;
                    navigationFailed = !loaded;
                    if (loaded)
                    {
                        BrowserFailure = null;
                        if (!zoomNormalized) NormalizeWebZoom(control);
                        PushView();
                        if (Visible) control.Focus();
                    }
                    else Report("Launcher 导航失败 " + e.WebErrorStatus);
                };
                if (File.Exists(Path.Combine(Resources.Root, "index.html"))) browser.Navigate(PageUrl);
                else { navigationFailed = true; Report("缺少 web/index.html"); }
            }
            catch (Exception ex)
            {
                if (web == control && !closing) { BrowserFailure = ex.GetType().Name; Report(ex.ToString()); Rebuild(); }
            }
        }

        internal void Post(object message)
        {
            if (closing || web == null) return;
            try { if (Browser != null) Browser.PostWebMessageAsJson(Json.Serialize(message)); }
            catch (Exception ex) { Report(ex.Message); }
        }

        private void Rebuild()
        {
            ReleaseWeb();
            if (!closing) retry.Start();
        }

        private async void NormalizeWebZoom(WebView2 control)
        {
            try
            {
                string raw = await control.CoreWebView2.ExecuteScriptAsync("window.devicePixelRatio");
                if (control != web || closing || control.IsDisposed) return;
                double dpr;
                if (double.TryParse(raw, System.Globalization.NumberStyles.Float,
                    System.Globalization.CultureInfo.InvariantCulture, out dpr) && dpr > 0.25 && dpr < 8.0)
                {
                    double targetDpr = DeviceDpi / 96.0;
                    double currentZoom = control.ZoomFactor > 0.1 ? control.ZoomFactor : 1.0;
                    double baseDpr = dpr / currentZoom;
                    double desiredZoom = targetDpr / baseDpr;
                    if (Math.Abs(desiredZoom - currentZoom) > 0.02 && desiredZoom >= 0.25 && desiredZoom <= 4.0)
                        control.ZoomFactor = desiredZoom;
                    zoomNormalized = true;
                }
            }
            catch (Exception ex) { Report("Zoom normalize: " + ex.Message); }
        }

        private void ReleaseWeb()
        {
            var old = web;
            web = null;
            PageVersion++;
            loaded = dragging = navigationFailed = pageHoldsBlur = zoomNormalized = false;
            if (old != null) { Controls.Remove(old); old.Dispose(); }
        }

        protected override void OnFormClosing(FormClosingEventArgs e)
        {
            if (!closing && e.CloseReason == CloseReason.UserClosing)
            {
                e.Cancel = true;
                HideLauncher();
            }
            else if (!closing) Controller.Quit();
            base.OnFormClosing(e);
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing && !IsDisposed)
            {
                closing = true;
                idle.Dispose();
                retry.Dispose();
                ReleaseWeb();
                ScreenBackdrop.Dispose();
                if (appIcon != null) appIcon.Dispose();
            }
            base.Dispose(disposing);
        }
    }
}
