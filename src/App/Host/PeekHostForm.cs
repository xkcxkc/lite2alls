using System;
using System.Collections.Generic;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Windows.Forms;
using Lite2alls.Core;
using W = Lite2alls.App.Win32Interop;

namespace Lite2alls.App
{
    internal sealed partial class PeekHostForm : Form
    {
        internal readonly Lite2allsController Controller;
        internal readonly Lite2allsResources Resources;
        internal readonly BackdropCapture ScreenBackdrop = new BackdropCapture();
        internal bool Screenshot { get { return Controller.Preview; } }
        internal bool Suppressed { get; private set; }
        internal bool CaptureExcluded { get { return false; } }
        internal bool HookActive { get { return hook != null; } }
        internal double ScaleFactor { get { return DeviceDpi / 96.0; } }
        internal PeekSettings Settings { get { return Controller.State.Peek; } }
        internal GlassSettings Glass { get { return Controller.State.Glass; } }

        private readonly PeekBridgeHandler bridge;
        private readonly AppPaths paths;
        private readonly OfficeOverlayForm overlay;
        private readonly ExplorerSelectionService selection = new ExplorerSelectionService();
        private IntPtr syncExplorerHwnd;
        private bool syncIsDesktop;
        private volatile int syncSeq;
        private string pendingSyncPath;
        private readonly Timer syncTimer = new Timer { Interval = 45 };
        private readonly object syncGate = new object();
        private readonly KeyboardHookService hook;
        private readonly Icon appIcon;
        private bool closing, dragging, resizing, stepping, userResizedThisSession, maximized;
        private Rectangle restoreBounds;
        private RectangleF stage;
        private Point dragOrigin, dragStart;
        private int lastCapture, commandVersion;

        internal PeekHostForm(Lite2allsController controller)
        {
            Controller = controller;
            paths = controller.Paths;
            Resources = new Lite2allsResources(paths, ScreenBackdrop);
            bridge = new PeekBridgeHandler(this, paths);
            syncTimer.Tick += delegate { FlushExplorerSync(); };
            Text = "Lite2alls 快览";
            appIcon = W.LoadAppWindowIcon();
            if (appIcon != null) Icon = appIcon;
            FormBorderStyle = FormBorderStyle.None;
            ShowInTaskbar = false;
            StartPosition = FormStartPosition.Manual;
            AutoScaleMode = AutoScaleMode.None;
            BackColor = NeutralBackColor();
            overlay = new OfficeOverlayForm(this);
            IntPtr hwnd = Handle;
            ApplySettings();
            ApplyWindowRegion();
            if (!Screenshot)
            {
                hook = new KeyboardHookService(hwnd, Settings, Controller.Search.Handle, Controller.State.Search);
                W.WTSRegisterSessionNotification(hwnd, 0);
            }
            LocationChanged += delegate
            {
                if (Visible && !closing && (dragging || resizing)) SliceBackdropThrottled(false);
                SyncOffice();
            };
            SizeChanged += delegate
            {
                ApplyWindowRegion();
                if (Visible && !closing && resizing) SliceBackdropThrottled(false);
                SyncOffice();
            };
            EventHandler check = delegate
            {
                if (!closing && !Screenshot) BeginInvoke(new Action(CheckBlur));
            };
            Deactivate += check;
            overlay.Deactivate += check;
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
            if (Glass != null && Glass.Appearance == "dark")
                return Color.FromArgb(24, 31, 44);
            return Color.FromArgb(236, 241, 248);
        }

        internal void ApplyWindowRegion()
        {
            if (closing || !Visible || !IsHandleCreated || Width <= 0 || Height <= 0) return;
            int r = Math.Min((int)Math.Round(Glass.CornerRadius * ScaleFactor), Math.Min(Width, Height) / 2);
            if (maximized) r = Math.Min(r, (int)Math.Round(12 * ScaleFactor));
            if (r < 0) r = 0;
            IntPtr rgn = W.CreateRoundRectRgn(0, 0, Width + 1, Height + 1, r * 2, r * 2);
            if (rgn != IntPtr.Zero && W.SetWindowRgn(Handle, rgn, true) == 0) W.DeleteObject(rgn);
        }

        internal void SyncFromController()
        {
            ApplySettings();
            if (loaded) Notify("settingsChanged", bridge.SettingsPayload());
        }

        internal void RecoverHook()
        {
            if (hook != null) hook.SystemChanged();
        }

        internal void ApplySettings()
        {
            if (hook != null) hook.Reload(Settings);
            Color nextBg = NeutralBackColor();
            if (BackColor != nextBg) BackColor = nextBg;
            if (!Visible && !Settings.AutoSizeByContent)
            {
                Size = new Size(
                    Math.Max((int)Math.Round(WindowSizePlanner.MinLogicalWidth * ScaleFactor), (int)Math.Round(Glass.PeekWidth * ScaleFactor)),
                    Math.Max((int)Math.Round(WindowSizePlanner.MinLogicalHeight * ScaleFactor), (int)Math.Round(Glass.PeekHeight * ScaleFactor)));
            }
            else if (!Visible && Size.Width < 200)
            {
                Size = new Size(
                    (int)Math.Round(Glass.PeekWidth * ScaleFactor),
                    (int)Math.Round(Glass.PeekHeight * ScaleFactor));
            }
            ApplyWindowRegion();
            if (!Visible && TopMost != Settings.PinByDefault) TopMost = Settings.PinByDefault;
            UpdateArrowFlags();
        }

        private void CheckBlur()
        {
            if (closing || !Visible || TopMost || Suppressed || resizing || dragging || !Enabled || !Settings.CloseOnBlur) return;
            IntPtr fg = W.GetForegroundWindow();
            if (fg != Handle && W.GetAncestor(fg, 3) != Handle) HidePeek();
        }

        internal object Backdrop()
        {
            BackdropSnapshot b = ScreenBackdrop.Latest;
            if (b == null) return null;
            return new { seq = b.Seq, url = "/__backdrop?seq=" + b.Seq, width = b.Width, height = b.Height, luminance = b.Luminance };
        }

        private void CaptureMonitorBackdrop()
        {
            if (Screenshot)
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
            catch (Exception ex) { bridge.Log(ex.Message); }
        }

        private void SliceBackdropThrottled(bool force)
        {
            if (!force && (!Glass.LiveDragRefraction || Glass.LowMemoryMode || unchecked((uint)(Environment.TickCount - lastCapture)) < 18))
                return;
            if (!ScreenBackdrop.HasScreenSnapshot) return;
            try
            {
                BackdropSnapshot snap = ScreenBackdrop.SliceRegion(Bounds);
                lastCapture = Environment.TickCount;
                if (snap != null) Notify("backdropChanged", Backdrop());
            }
            catch (Exception ex) { bridge.Log(ex.Message); }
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
                Notify("backdropChanged", Backdrop());
            }
            catch (Exception ex) { bridge.Log(ex.Message); }
            return Backdrop();
        }

        internal void BeginDrag()
        {
            dragging = true;
            dragStart = Cursor.Position;
            dragOrigin = Location;
        }

        internal void DragMove()
        {
            if (!dragging) return;
            if (maximized) maximized = false;
            Point cursor = Cursor.Position;
            Location = new Point(dragOrigin.X + cursor.X - dragStart.X, dragOrigin.Y + cursor.Y - dragStart.Y);
            SliceBackdropThrottled(false);
        }

        internal void EndDrag()
        {
            dragging = false;
            SliceBackdropThrottled(true);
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
                    Math.Max(480, area.Width - padX * 2), Math.Max(360, area.Height - padY * 2));
                maximized = true;
            }
            else
            {
                maximized = false;
                if (restoreBounds.Width >= 480 && restoreBounds.Height >= 360)
                    Bounds = ClampToArea(restoreBounds, area);
                else
                    ApplyAutoSize(bridge.Current, area);
            }
            ApplyWindowRegion();
            SliceBackdropThrottled(true);
            SyncOffice();
            return maximized;
        }

        private static Rectangle ClampToArea(Rectangle rect, Rectangle area)
        {
            int w = Math.Min(rect.Width, area.Width);
            int h = Math.Min(rect.Height, area.Height);
            int x = Math.Max(area.Left, Math.Min(area.Right - w, rect.X));
            int y = Math.Max(area.Top, Math.Min(area.Bottom - h, rect.Y));
            return new Rectangle(x, y, w, h);
        }

        internal void ApplyAutoSize(PreviewPayload data, Rectangle area)
        {
            if (closing || data == null || !Settings.AutoSizeByContent || userResizedThisSession || maximized)
                return;
            int mediaW = 0, mediaH = 0;
            string effectiveKind = data.metadata.Kind;
            if (effectiveKind == PreviewKind.Image)
                WindowSizePlanner.TryReadImageDimensions(data.metadata.FullPath, out mediaW, out mediaH);
            else if (effectiveKind == PreviewKind.Cad && (data.cad == null || !data.cad.HasPreview))
                effectiveKind = PreviewKind.InfoOnly;
            Size logical = WindowSizePlanner.ComputeSize(
                effectiveKind, mediaW, mediaH, area, ScaleFactor, Glass, true);
            int physW = (int)Math.Round(logical.Width * ScaleFactor);
            int physH = (int)Math.Round(logical.Height * ScaleFactor);
            int cx = Visible ? Left + Width / 2 : area.Left + area.Width / 2;
            int cy = Visible ? Top + Height / 2 : area.Top + area.Height / 2;
            Rectangle target = ClampToArea(new Rectangle(cx - physW / 2, cy - physH / 2, physW, physH), area);
            if (Bounds != target)
            {
                Bounds = target;
                ApplyWindowRegion();
                if (Visible) SliceBackdropThrottled(true);
                SyncOffice();
            }
        }

        internal void ResetOffice()
        {
            stage = RectangleF.Empty;
            overlay.Unload();
            SetArrows(false, false);
        }

        private OfficeResult SyncOffice()
        {
            PreviewPayload data = bridge.Current;
            if (closing || !Visible || Suppressed || stage.IsEmpty || data == null || !data.useOffice ||
                WindowState == FormWindowState.Minimized)
            {
                if (overlay.Visible) overlay.Unload();
                return null;
            }
            float scale = (float)ScaleFactor;
            Rectangle rect = Rectangle.Intersect(ClientRectangle, Rectangle.Round(new RectangleF(
                stage.X * scale, stage.Y * scale, stage.Width * scale, stage.Height * scale)));
            if (rect.Width <= 0 || rect.Height <= 0) { overlay.Unload(); return null; }
            Rectangle screen = RectangleToScreen(rect);
            OfficeResult result = overlay.Visible ? overlay.MoveTo(screen) : overlay.ShowPreview(data.metadata.FullPath, screen);
            if (!result.Ok)
            {
                stage = RectangleF.Empty;
                Notify("officeError", result);
            }
            return result;
        }

        internal OfficeResult OfficeRect(double x, double y, double width, double height, bool visible)
        {
            stage = visible ? new RectangleF((float)x, (float)y, (float)width, (float)height) : RectangleF.Empty;
            return SyncOffice();
        }

        internal void Suppress(bool value)
        {
            Suppressed = value;
            if (hook != null) hook.Suppressed = value;
            if (!value) Recording(false);
            SyncOffice();
        }

        internal void Recording(bool value) { if (hook != null) hook.PauseForHotkeyRecording(value); }
        internal void ReloadSearch() { if (hook != null) hook.ReloadSearch(Controller.State.Search); }
        internal void NotifyMouseActivity() { if (hook != null) hook.NotifyMouseActivity(); }

        private void UpdateArrowFlags()
        {
            if (hook == null) return;
            PreviewPayload data = bridge.Current;
            bool hasSiblings = data != null && data.nav != null && data.nav.Total > 1;
            string kind = data != null ? data.metadata.Kind : null;
            bool canH = hasSiblings;
            bool canV = canH && (kind == PreviewKind.Image || kind == PreviewKind.InfoOnly);
            hook.AllowHorizontalArrows = canH;
            hook.AllowVerticalArrows = canV;
        }

        internal void SetArrows(bool allow, bool input)
        {
            if (hook == null) return;
            hook.InputFocused = input;
            if (!allow)
            {
                hook.AllowHorizontalArrows = false;
                hook.AllowVerticalArrows = false;
            }
            else
            {
                UpdateArrowFlags();
            }
        }

        private void SetExplorerSyncSource(IntPtr hwnd, bool isDesktop)
        {
            syncTimer.Stop();
            pendingSyncPath = null;
            syncSeq++;
            syncExplorerHwnd = hwnd;
            syncIsDesktop = isDesktop;
        }

        private void ClearExplorerSync(bool flushPending)
        {
            if (flushPending && pendingSyncPath != null && syncExplorerHwnd != IntPtr.Zero)
            {
                FlushExplorerSync();
                syncExplorerHwnd = IntPtr.Zero;
                syncIsDesktop = false;
            }
            else SetExplorerSyncSource(IntPtr.Zero, false);
        }

        private void ScheduleExplorerSync(string fullPath)
        {
            if (closing || Screenshot || syncExplorerHwnd == IntPtr.Zero || string.IsNullOrWhiteSpace(fullPath)) return;
            pendingSyncPath = fullPath;
            syncTimer.Stop();
            syncTimer.Start();
        }

        private async void FlushExplorerSync()
        {
            syncTimer.Stop();
            string path = pendingSyncPath;
            pendingSyncPath = null;
            IntPtr hwnd = syncExplorerHwnd;
            bool desk = syncIsDesktop;
            if (hwnd == IntPtr.Zero || string.IsNullOrWhiteSpace(path)) return;
            int seq = ++syncSeq;
            try
            {
                await ExplorerSelectionService.OnShellThread(delegate
                {
                    // 仅串行化后台写入，避免慢速 Shell 调用覆盖后续选择。
                    lock (syncGate)
                        return seq == syncSeq && !closing && ExplorerSelectionService.SelectPathInExplorer(hwnd, desk, path);
                });
            }
            catch (Exception ex) { bridge.Log(ex.Message); }
        }

        internal void HidePeek()
        {
            ClearExplorerSync(true);
            commandVersion++;
            dragging = false;
            resizing = false;
            maximized = false;
            userResizedThisSession = false;
            bridge.Clear();
            Suppress(false);
            if (hook != null) hook.Showing = false;
            Hide();
            ScreenBackdrop.ClearScreenSnapshot();
            Notify("hidden", null);
        }

        internal void Present(bool settings)
        {
            Suppress(settings);
            Rectangle area = Screen.FromPoint(Cursor.Position).WorkingArea;
            if (!Visible)
            {
                ApplySettings();
                if (!settings && bridge.Current != null && Settings.AutoSizeByContent && !userResizedThisSession)
                    ApplyAutoSize(bridge.Current, area);
                else
                {
                    Location = new Point(
                        area.Left + Math.Max(0, (area.Width - Width) / 2),
                        area.Top + Math.Max(0, (area.Height - Height) / 2));
                }
                CaptureMonitorBackdrop();
                Show();
                ApplyWindowRegion();
            }
            else
            {
                ApplyWindowRegion();
            }
            if (hook != null) hook.Showing = true;
            if (!Screenshot) W.BringToFront(Handle, TopMost);
            Activate();
            if (web != null && !web.IsDisposed) web.Focus();
            EnsureBrowser();
            Notify("viewChanged", new { settingsOpen = settings });
        }

        internal void SettingsView() { Controller.ShowLauncherView("settings", "quickpeek"); }

        internal void Recent()
        {
            if (bridge.LastPath == null) Controller.ShowLauncherView("settings", "quickpeek");
            else OpenFile(bridge.LastPath);
        }

        internal async Task<bool> StepSibling(int delta)
        {
            if (closing || !Visible) return false;
            string next = bridge.StepSiblingPath(delta);
            if (next == null) return false;
            await OpenAsync(next, null, true);
            if (!closing && Visible && bridge.Current != null &&
                string.Equals(bridge.Current.metadata.FullPath, Path.GetFullPath(next), StringComparison.OrdinalIgnoreCase))
                ScheduleExplorerSync(bridge.Current.metadata.FullPath);
            return true;
        }

        internal async void OpenFile(string path)
        {
            ClearExplorerSync(false);
            await OpenAsync(path);
        }

        internal async Task OpenAsync(string path, IList<string> orderedSiblings = null, bool keepOrder = false)
        {
            int id = ++commandVersion;
            try
            {
                PreviewPayload data = await bridge.Preview(path, null, orderedSiblings, keepOrder);
                if (closing || commandVersion != id) return;
                Rectangle area = Visible ? Screen.FromHandle(Handle).WorkingArea : Screen.FromPoint(Cursor.Position).WorkingArea;
                if (Visible && Settings.AutoSizeByContent && !userResizedThisSession)
                    ApplyAutoSize(data, area);
                Present(false);
                UpdateArrowFlags();
            }
            catch (OperationCanceledException) { }
            catch (Exception ex)
            {
                bridge.Log(ex.ToString());
                if (!closing && commandVersion == id) MessageBox.Show(ex.Message, "Lite2alls 快览");
            }
        }

        internal async void TriggerFromGesture(IntPtr fg)
        {
            if (closing || !Settings.Enabled) return;
            if (Visible && (fg == Handle || W.GetAncestor(fg, 3) == Handle)) { HidePeek(); return; }
            int id = commandVersion;
            try
            {
                bool desktop;
                IntPtr explorerFg;
                if (ExplorerSelectionService.IsExplorerOrDesktopForeground(out explorerFg, out desktop))
                {
                    var ctx = await ExplorerSelectionService.OnShellThread(() => selection.GetSelectionContext(explorerFg, desktop, false));
                    if (closing || id != commandVersion) return;
                    if (ctx != null)
                    {
                        SetExplorerSyncSource(explorerFg, desktop);
                        userResizedThisSession = false;
                        await OpenAsync(ctx.SelectedPath, ctx.OrderedPaths, false);
                        return;
                    }
                }
                Recent();
            }
            catch (Exception ex) { bridge.Log(ex.Message); }
        }

        private async void Trigger(int action, IntPtr fg)
        {
            if (closing || !Settings.Enabled) return;
            if (action == 0) { if (Visible && !Suppressed) HidePeek(); return; }
            if (stepping) return;
            stepping = true;
            int id = commandVersion;
            try
            {
                if (action == 1 || action == 2)
                {
                    var ctx = await ExplorerSelectionService.OnShellThread(() => selection.GetSelectionContext(fg, action == 2, true));
                    if (ctx != null && id == commandVersion && W.GetForegroundWindow() == fg &&
                        ExplorerSelectionService.IsInFileListSafeToTrigger(fg))
                    {
                        string full = Path.GetFullPath(ctx.SelectedPath);
                        SetExplorerSyncSource(fg, action == 2);
                        if (Visible && bridge.Current != null &&
                            string.Equals(bridge.Current.metadata.FullPath, full, StringComparison.OrdinalIgnoreCase))
                        {
                            Present(false);
                        }
                        else
                        {
                            userResizedThisSession = false;
                            await OpenAsync(full, ctx.OrderedPaths, false);
                        }
                    }
                }
                else if (Visible && !Suppressed)
                {
                    int delta = (action == 37 || action == 38) ? -1 : (action == 39 || action == 40) ? 1 : 0;
                    if (delta != 0) await StepSibling(delta);
                }
            }
            catch (Exception ex) { bridge.Log(ex.Message); }
            finally { stepping = false; }
        }

        protected override void WndProc(ref Message m)
        {
            if (m.Msg == W.WM_GETMINMAXINFO && !closing)
            {
                var mmi = (W.MINMAXINFO)Marshal.PtrToStructure(m.LParam, typeof(W.MINMAXINFO));
                double s = ScaleFactor;
                mmi.ptMinTrackSize.X = (int)Math.Round(WindowSizePlanner.MinLogicalWidth * s);
                mmi.ptMinTrackSize.Y = (int)Math.Round(WindowSizePlanner.MinLogicalHeight * s);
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
                    userResizedThisSession = true;
                    ApplyWindowRegion();
                    SliceBackdropThrottled(true);
                    SyncOffice();
                }
            }
            if (!closing && hook != null)
            {
                if (m.Msg == KeyboardHookService.TriggerMessage)
                {
                    int command = m.WParam.ToInt32();
                    IntPtr fg = m.LParam;
                    BeginInvoke(new Action(delegate { Trigger(command, fg); }));
                    return;
                }
                if (m.Msg == 0x218 || m.Msg == 0x2B1 || m.Msg == 0x7E) hook.SystemChanged();
            }
            base.WndProc(ref m);
            if (m.Msg == 0x2E0 && !closing && overlay != null)
            {
                ApplySettings();
                ApplyWindowRegion();
                if (web != null) DpiChangedZoom(web);
                SyncOffice();
            }
        }

        protected override void OnFormClosing(FormClosingEventArgs e)
        {
            if (!closing && e.CloseReason == CloseReason.UserClosing)
            {
                e.Cancel = true;
                HidePeek();
                return;
            }
            closing = true;
            syncTimer.Stop();
            syncTimer.Dispose();
            commandVersion++;
            bridge.Clear();
            if (hook != null)
            {
                W.WTSUnRegisterSessionNotification(Handle);
                hook.Dispose();
            }
            overlay.Dispose();
            ScreenBackdrop.Dispose();
            if (appIcon != null) appIcon.Dispose();
            base.OnFormClosing(e);
        }
    }
}
