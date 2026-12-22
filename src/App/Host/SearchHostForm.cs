using System;
using System.Drawing;
using System.Collections.Generic;
using System.Linq;
using System.Globalization;
using System.IO;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;
using Lite2alls.Core;
using W = Lite2alls.App.Win32Interop;

namespace Lite2alls.App
{
    internal sealed class SearchHostForm : Form
    {
        internal readonly Lite2allsController Controller;
        private readonly BackdropCapture capture = new BackdropCapture();
        private readonly Lite2allsResources resources;
        private readonly SearchBridgeHandler bridge;
        private readonly Icon appIcon;
        private WebView2 web;
        private CoreWebView2 core;
        private bool closing, loaded, dragging, dragCancelled, userMoved;
        private long nativeHandle;
        private int pendingStatus, lastSlice, failures;
        private Point cursorStart, dragStart;
        private int logicalHeight = 156;
        private bool requested;
        private int presentation;
        private IntPtr explorer;
        private bool explorerDesktop;
        private int highlightSeq;
        private Rectangle dialogBounds;
        private string initialText, switchedFolder;
        private List<ExplorerSelectionService.ExplorerFolder> chips = new List<ExplorerSelectionService.ExplorerFolder>();
        internal IntPtr NativeHandle { get { return new IntPtr(Interlocked.Read(ref nativeHandle)); } }
        internal bool IsDraggingFile { get; private set; }
        internal IntPtr DialogHandle { get; private set; }
        internal bool Compact { get; private set; }
        internal bool IsExplorerMode { get { return explorer != IntPtr.Zero && DialogHandle == IntPtr.Zero; } }
        internal string ContextDir { get; private set; }
        internal IList<LocalDirEntry> LocalEntries { get; private set; }
        protected override bool ShowWithoutActivation { get { return Compact; } }
        private double ScaleRatio { get { return DeviceDpi / 96.0; } }
        private GlassSettings Glass { get { return Controller.State.Glass; } }

        internal SearchHostForm(Lite2allsController controller)
        {
            Controller = controller;
            resources = new Lite2allsResources(controller.Paths, capture);
            bridge = new SearchBridgeHandler(this);
            Text = "Lite2alls 快速搜索";
            appIcon = W.LoadAppWindowIcon();
            if (appIcon != null) Icon = appIcon;
            FormBorderStyle = FormBorderStyle.None;
            ShowInTaskbar = false;
            StartPosition = FormStartPosition.Manual;
            AutoScaleMode = AutoScaleMode.None;
            BackColor = NeutralColor();
            QueryContinueDrag += OnQueryContinueFileDrag;
            Deactivate += delegate
            {
                if (!closing && !controller.Preview && IsHandleCreated)
                    BeginInvoke(new Action(CheckBlur));
            };
        }

        protected override void OnHandleCreated(EventArgs e)
        {
            base.OnHandleCreated(e);
            Interlocked.Exchange(ref nativeHandle, Handle.ToInt64());
        }

        protected override void OnHandleDestroyed(EventArgs e)
        {
            Interlocked.Exchange(ref nativeHandle, 0L);
            base.OnHandleDestroyed(e);
        }

        internal bool OwnsWindow(IntPtr hwnd)
        {
            return hwnd != IntPtr.Zero && IsHandleCreated && (hwnd == Handle || W.GetAncestor(hwnd, 3) == Handle);
        }

        internal void KeepAboveLauncher()
        {
            if (closing || !Visible || Compact || DialogHandle != IntPtr.Zero || !IsHandleCreated) return;
            W.SetWindowPos(Handle, new IntPtr(-1), 0, 0, 0, 0, 0x0010 | 0x0002 | 0x0001);
        }

        internal void CheckBlur()
        {
            if (closing || !Visible || Compact || IsDraggingFile || Controller.Preview || IsForeground()) return;
            IntPtr fg = W.GetForegroundWindow();
            if (DialogHandle != IntPtr.Zero)
            {
                if (fg == DialogHandle) Collapse();
                else if (Controller.State.Search.CloseOnBlur) HideSearch();
                return;
            }
            if (Controller.Launcher != null && Controller.Launcher.Visible && Controller.Launcher.OwnsWindow(fg))
                return;
            if (Controller.State.Search.CloseOnBlur)
            {
                HideSearch();
                if (Controller.Launcher != null && Controller.Launcher.Visible)
                    Controller.Launcher.CheckBlur();
            }
        }

        private void OnQueryContinueFileDrag(object sender, QueryContinueDragEventArgs e)
        {
            bool escape = e.EscapePressed || (W.GetAsyncKeyState(0x1B) & 0x8000) != 0;
            bool lmbDown = (W.GetAsyncKeyState(0x01) & 0x8000) != 0;
            if (escape)
            {
                dragCancelled = true;
                e.Action = DragAction.Cancel;
            }
            else if (lmbDown) e.Action = DragAction.Continue;
            else e.Action = DragAction.Drop;
        }

        internal void BeginFileDrag(string path)
        {
            if (closing || Controller.Preview || !Visible || Compact || IsDraggingFile) return;
            if (string.IsNullOrWhiteSpace(path) || (!File.Exists(path) && !Directory.Exists(path)))
            {
                Notify("dragEnded", null);
                return;
            }
            if ((W.GetAsyncKeyState(0x01) & 0x8000) == 0)
            {
                Notify("dragEnded", null);
                return;
            }
            IsDraggingFile = true;
            dragCancelled = false;
            try
            {
                W.ReleaseCapture();
                var files = new System.Collections.Specialized.StringCollection();
                files.Add(path);
                var data = new DataObject();
                data.SetFileDropList(files);
                DragDropEffects effect = DoDragDrop(data, DragDropEffects.Copy | DragDropEffects.Link);
                if (effect == DragDropEffects.None && !dragCancelled &&
                    Controller.Launcher != null && Controller.Launcher.CanAcceptSearchDrop)
                {
                    Point pt = Cursor.Position;
                    IntPtr hit = W.WindowFromPoint(pt);
                    IntPtr root = hit != IntPtr.Zero ? W.GetAncestor(hit, 2) : IntPtr.Zero;
                    if (root == Controller.Launcher.Handle)
                        Controller.Launcher.AddDroppedPathFromSearch(path);
                }
            }
            catch (Exception ex) { Controller.Report("文件拖放失败: " + ex.Message); }
            finally
            {
                IsDraggingFile = false;
                Notify("dragEnded", null);
                if (!closing && Visible && IsHandleCreated) BeginInvoke(new Action(CheckBlur));
            }
        }

        protected override CreateParams CreateParams
        {
            get { CreateParams cp = base.CreateParams; cp.ClassStyle |= W.CS_DROPSHADOW; return cp; }
        }

        private Color NeutralColor()
        {
            return Glass.Appearance == "dark" ? Color.FromArgb(28, 35, 48) : Color.FromArgb(237, 242, 249);
        }

        internal bool IsForeground()
        {
            IntPtr fg = W.GetForegroundWindow();
            return fg == Handle || W.GetAncestor(fg, 3) == Handle;
        }

        private void ApplyWindowRegion()
        {
            int corner = IsExplorerMode ? Math.Min(10, Glass.CornerRadius) : Glass.CornerRadius;
            int r = Math.Min(Height / 2, (int)Math.Round(corner * ScaleRatio));
            IntPtr region = W.CreateRoundRectRgn(0, 0, Width + 1, Height + 1, 2 * r, 2 * r);
            if (region != IntPtr.Zero && W.SetWindowRgn(Handle, region, true) == 0) W.DeleteObject(region);
        }

        private void CaptureMonitorBackdrop()
        {
            try
            {
                if (!Controller.Preview)
                {
                    W.DwmFlush();
                    capture.CaptureScreenSnapshot(Screen.FromControl(this).Bounds);
                }
                capture.SliceRegion(Bounds);
            }
            catch (Exception ex) { Controller.Report(ex.Message); }
        }

        private object Backdrop()
        {
            var frame = capture.Latest;
            if (frame == null) return null;
            return new { seq = frame.Seq, url = "/__backdrop?seq=" + frame.Seq,
                width = frame.Width, height = frame.Height, luminance = frame.Luminance };
        }

        private void Slice(bool force)
        {
            if (!Visible || !capture.HasScreenSnapshot) return;
            int now = Environment.TickCount;
            if (!force && (!Glass.LiveDragRefraction || Glass.LowMemoryMode || unchecked((uint)(now - lastSlice)) < 18)) return;
            lastSlice = now;
            capture.SliceRegion(Bounds);
            Notify("backdropChanged", Backdrop());
        }

        internal void SetHeight(int value)
        {
            if (Compact) return;
            int maxH = IsExplorerMode ? 340 : 520;
            logicalHeight = Math.Min(maxH, Math.Max(76, value));
            if (DialogHandle != IntPtr.Zero || explorer != IntPtr.Zero)
            {
                PositionSearch();
                ApplyWindowRegion();
                Slice(true);
                return;
            }
            Rectangle area = Screen.FromControl(this).WorkingArea;
            int h = Math.Min(area.Height, (int)Math.Round(logicalHeight * ScaleRatio));
            if (h == Height) return;
            SetBounds(Left, Math.Max(area.Top, Math.Min(Top, area.Bottom - h)), Width, h);
            ApplyWindowRegion();
            Slice(true);
        }

        internal void Drag(string method)
        {
            if (DialogHandle != IntPtr.Zero) return;
            if (method == "beginDrag")
            {
                cursorStart = Cursor.Position;
                dragStart = Location;
                dragging = true;
                return;
            }
            if (!dragging) return;
            Point p = Cursor.Position;
            Point next = new Point(dragStart.X + p.X - cursorStart.X, dragStart.Y + p.Y - cursorStart.Y);
            if (method == "dragMove" && next != Location) userMoved = true;
            Location = next;
            dragging = method != "endDrag";
            Slice(!dragging);
        }

        internal object State()
        {
            return new { glass = Glass, backdrop = Backdrop(), status = Controller.GetSearchIndexStatus(),
                preview = Controller.Preview, apps = DialogHandle == IntPtr.Zero && Controller.State.Search.IncludeApps,
                compact = Compact, dialog = DialogHandle != IntPtr.Zero, explorer = IsExplorerMode,
                initialText, switchedFolder,
                chips = chips.Select(c => new { name = c.Name, path = c.Path }).ToArray(),
                folders = Controller.State.Search.IncludeFolders };
        }

        internal void Warm()
        {
            if (closing || !Controller.State.Search.Enabled || web != null) return;
            if (!IsHandleCreated) CreateHandle();
            if (!Visible) Size = new Size((int)(680 * ScaleRatio), (int)(216 * ScaleRatio));
            EnsureBrowser();
        }

        private void PositionSearch()
        {
            Rectangle target = dialogBounds;
            bool dock = DialogHandle != IntPtr.Zero;
            bool anchored = false;
            W.WindowBounds bounds;
            if (!dock && explorer != IntPtr.Zero)
            {
                IntPtr view = explorerDesktop ? IntPtr.Zero : FileDialogNavigator.ShellView(explorer);
                if (view != IntPtr.Zero && W.GetWindowRect(view, out bounds))
                {
                    target = Rectangle.FromLTRB(bounds.Left, bounds.Top, bounds.Right, bounds.Bottom);
                    anchored = true;
                }
                else if (W.GetWindowRect(explorer, out bounds))
                {
                    target = Rectangle.FromLTRB(bounds.Left, bounds.Top, bounds.Right, bounds.Bottom);
                    anchored = true;
                }
                else if (Controller.Preview)
                {
                    target = Screen.FromPoint(Cursor.Position).WorkingArea;
                    anchored = true;
                }
            }
            Rectangle area = dock || anchored ? Screen.FromRectangle(target).WorkingArea : Screen.FromPoint(Cursor.Position).WorkingArea;
            int w, h, x, y;
            if (anchored)
            {
                bool hasView = !explorerDesktop && !Controller.Preview && FileDialogNavigator.ShellView(explorer) != IntPtr.Zero;
                int padRight = (int)Math.Round((hasView ? 14 : 18) * ScaleRatio);
                int padBottom = (int)Math.Round((hasView ? 10 : 34) * ScaleRatio);
                int maxW = (int)Math.Round(340 * ScaleRatio);
                int minW = (int)Math.Round(240 * ScaleRatio);
                w = Math.Min(area.Width - padRight * 2, Math.Min(maxW, Math.Max(minW, target.Width - padRight * 2)));
                h = Math.Min(area.Height - padBottom, (int)Math.Round(logicalHeight * ScaleRatio));
                x = target.Right - w - padRight;
                y = target.Bottom - h - padBottom;
            }
            else
            {
                w = Math.Min(area.Width, (int)Math.Round(680 * ScaleRatio));
                h = Math.Min(area.Height, (int)Math.Round((Compact ? 56 : logicalHeight) * ScaleRatio));
                if (dock) w = Math.Min(w, target.Width);
                x = dock ? target.Left + (target.Width - w) / 2 : area.Left + (area.Width - w) / 2;
                y = area.Top + (int)(area.Height * .16);
                if (dock)
                {
                    y = target.Bottom + 4;
                    if (y + h > area.Bottom) y = target.Top - h - 4 >= area.Top
                        ? target.Top - h - 4 : target.Bottom - h - (int)(8 * ScaleRatio);
                }
            }
            SetBounds(Math.Max(area.Left, Math.Min(area.Right - w, x)), Math.Max(area.Top, Math.Min(area.Bottom - h, y)), w, h);
        }

        private void Display()
        {
            requested = true;
            if (!loaded) { Warm(); return; }
            if (!Controller.Preview && Compact && W.GetForegroundWindow() != DialogHandle) { HideSearch(); return; }
            if (!Controller.Preview && explorer != IntPtr.Zero && !Visible && W.GetForegroundWindow() != explorer)
            { HideSearch(); return; }
            if (!Visible || !userMoved || Compact || DialogHandle != IntPtr.Zero || explorer != IntPtr.Zero)
                PositionSearch();
            if (!Visible)
            {
                CaptureMonitorBackdrop();
                Show();
            }
            else Slice(true);
            ApplyWindowRegion();
            if (Compact)
            {
                W.ShowLayer(Handle, 4); // SW_SHOWNOACTIVATE
                W.SetWindowPos(Handle, new IntPtr(-1), 0, 0, 0, 0, 0x13); // 不激活、不移动、不调整大小
            }
            else
            {
                W.BringToFront(Handle, true);
                Activate();
                web.Focus();
            }
            Notify("shown", State());
            initialText = switchedFolder = null;
        }

        internal void Present()
        {
            if (closing || !Controller.State.Search.Enabled) return;
            if (Compact) { Expand(); return; }
            if (explorer != IntPtr.Zero || DialogHandle != IntPtr.Zero) HideSearch();
            Display();
        }

        internal async void PresentForExplorer(char initialChar, IntPtr explorerHwnd)
        {
            if (closing || Controller.Preview || !Controller.State.Search.Enabled ||
                !Controller.State.Search.ExplorerTypeToSearch || explorerHwnd == IntPtr.Zero) return;
            if (requested && explorer == explorerHwnd)
            {
                if (!loaded) initialText += initialChar;
                else Notify("appendInput", initialChar.ToString());
                return;
            }
            if (W.GetForegroundWindow() != explorerHwnd) return;
            HideSearch();
            explorer = explorerHwnd;
            string cls = FileDialogNavigator.ClassOf(explorerHwnd);
            explorerDesktop = cls == "Progman" || cls == "WorkerW";
            initialText = initialChar.ToString();
            int stamp = ++presentation;
            Display();
            try
            {
                string path = explorerDesktop
                    ? Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory)
                    : await ExplorerSelectionService.OnShellThread(() => ExplorerSelectionService.GetExplorerFolderPath(explorerHwnd));
                if (stamp != presentation || closing || string.IsNullOrEmpty(path)) return;
                bool showHidden = Controller.State.Search.ShowHidden;
                List<LocalDirEntry> entries = await Task.Run(() => Win32DirectoryScanner.ListDirectEntries(path, showHidden));
                if (stamp != presentation || closing) return;
                ContextDir = path;
                LocalEntries = entries;
                if (Visible) Notify("contextChanged", null);
            }
            catch (Exception ex) { Controller.Report(ex.Message); }
        }

        internal async void HighlightInExplorer(string fileName)
        {
            if (closing || !Visible || !IsExplorerMode || Controller.Preview || string.IsNullOrEmpty(fileName)) return;
            int seq = ++highlightSeq;
            IntPtr target = explorer;
            bool desktop = explorerDesktop;
            try
            {
                await ExplorerSelectionService.OnShellThread(() =>
                {
                    if (seq != highlightSeq || closing) return false;
                    return ExplorerSelectionService.SelectItemInExplorer(target, desktop, fileName);
                });
            }
            catch (Exception ex) { Controller.Report(ex.Message); }
        }

        internal async void DockDialog(IntPtr dlg, Rectangle bounds, string switched)
        {
            if (closing || !Controller.State.Search.Enabled || !Controller.State.Search.FileDialogDock ||
                dlg == IntPtr.Zero || bounds.IsEmpty) return;
            if (DialogHandle == dlg)
            {
                if (dialogBounds != bounds && Visible)
                {
                    dialogBounds = bounds;
                    PositionSearch();
                    ApplyWindowRegion();
                    Slice(true);
                }
                else dialogBounds = bounds;
                if (switched != null)
                {
                    if (Visible) Notify("switched", switched);
                    else switchedFolder = switched;
                }
                return;
            }
            HideSearch();
            DialogHandle = dlg;
            Compact = true;
            dialogBounds = bounds;
            switchedFolder = switched;
            int stamp = ++presentation;
            Display();
            if (Controller.Preview) return;
            try
            {
                var folders = await ExplorerSelectionService.OnShellThread(ExplorerSelectionService.GetAllOpenExplorerFolders);
                if (stamp != presentation || closing || DialogHandle != dlg) return;
                chips = folders;
                Notify("chips", chips.Select(c => new { name = c.Name, path = c.Path }).ToArray());
            }
            catch (Exception ex) { Controller.Report(ex.Message); }
        }

        internal void UndockDialog()
        {
            if (DialogHandle != IntPtr.Zero) HideSearch();
        }

        internal void Expand()
        {
            if (!Compact || closing || DialogHandle == IntPtr.Zero) return;
            Compact = false;
            initialText = "";
            Display();
        }

        private void Collapse()
        {
            if (Compact || DialogHandle == IntPtr.Zero) return;
            bridge.Cancel();
            Compact = true;
            Display();
        }

        internal void Dismiss()
        {
            if (DialogHandle == IntPtr.Zero || Compact)
            {
                bool returnToLauncher = DialogHandle == IntPtr.Zero && !Controller.Preview &&
                    Controller.Launcher != null && Controller.Launcher.Visible && IsForeground();
                HideSearch();
                if (returnToLauncher && Controller.Launcher.Visible)
                    W.SetForegroundWindow(Controller.Launcher.Handle);
                return;
            }
            W.SetForegroundWindow(DialogHandle);
            Collapse();
        }

        internal async Task<bool> ChooseChip(int i)
        {
            if (!Compact || i < 0 || i >= chips.Count) throw new InvalidOperationException("目录已失效");
            return await ChoosePath(chips[i].Path, true);
        }

        internal async Task<bool> ChoosePath(string path, bool folder)
        {
            IntPtr dlg = DialogHandle, exp = explorer;
            if (dlg != IntPtr.Zero)
            {
                if (!FileDialogNavigator.IsFileDialog(dlg)) { HideSearch(); return false; }
                W.SetForegroundWindow(dlg);
                Collapse();
                bool ok = await FileDialogNavigator.Navigate(dlg, path, folder);
                if (!closing && dlg == DialogHandle && !ok) Notify("navigationFailed", null);
                return ok;
            }
            if (exp == IntPtr.Zero || !folder) return false;
            HideSearch();
            try { return await ExplorerSelectionService.OnShellThread(() => ExplorerSelectionService.NavigateExplorer(exp, path)); }
            catch (Exception ex) { Controller.Report(ex.Message); return false; }
        }

        internal void HideSearch()
        {
            if (closing) return;
            presentation++;
            highlightSeq++;
            requested = Compact = explorerDesktop = false;
            ContextDir = initialText = switchedFolder = null;
            LocalEntries = null;
            DialogHandle = explorer = IntPtr.Zero;
            chips.Clear();
            dragging = userMoved = false;
            bridge.Cancel();
            if (!Visible) return;
            Notify("hidden", null);
            Hide();
            capture.ClearScreenSnapshot();
        }

        internal void SyncSettings()
        {
            BackColor = NeutralColor();
            if (!Controller.State.Search.Enabled) { HideSearch(); ReleaseBrowser(); return; }
            if (!Controller.State.Search.FileDialogDock) UndockDialog();
            if (!Controller.State.Search.ExplorerTypeToSearch && explorer != IntPtr.Zero) HideSearch();
            if (!Controller.Preview) Warm();
            if (!Visible) return;
            ApplyWindowRegion();
            Notify("settingsChanged", State());
        }

        // 扫描线程只投递一次通知，UI 线程读取最新进度。
        internal void IndexChanged()
        {
            if (!IsHandleCreated || IsDisposed || Interlocked.Exchange(ref pendingStatus, 1) != 0) return;
            try
            {
                BeginInvoke(new Action(delegate
                {
                    Interlocked.Exchange(ref pendingStatus, 0);
                    if (!closing && Visible && loaded) Notify("status", Controller.GetSearchIndexStatus());
                }));
            }
            catch (InvalidOperationException) { Interlocked.Exchange(ref pendingStatus, 0); }
        }

        internal bool Current(object sender) { return !closing && core != null && core == sender; }
        internal void Post(object value)
        {
            if (core == null || closing) return;
            try { core.PostWebMessageAsJson(bridge.Json.Serialize(value)); }
            catch (Exception ex) { Controller.Report(ex.Message); }
        }
        private void Notify(string type, object data)
        {
            if (loaded) Post(new { type, data });
        }

        private async void EnsureBrowser()
        {
            if (web != null || closing) return;
            var w = web = new WebView2 { Dock = DockStyle.Fill, DefaultBackgroundColor = NeutralColor(), AllowExternalDrop = false };
            Controls.Add(w);
            try
            {
                // 隐藏的父窗体不会自动创建子控件句柄。
                IntPtr child = w.Handle;
                var env = await Controller.WebEnv.GetAsync();
                if (web != w || closing) return;
                await w.EnsureCoreWebView2Async(env);
                if (web != w || closing) return;
                core = w.CoreWebView2;
                var cfg = core.Settings;
                cfg.AreDefaultContextMenusEnabled = cfg.AreDevToolsEnabled = cfg.AreHostObjectsAllowed = false;
                cfg.IsZoomControlEnabled = cfg.AreBrowserAcceleratorKeysEnabled = cfg.IsStatusBarEnabled = false;
                core.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All);
                core.WebResourceRequested += resources.Requested;
                core.WebMessageReceived += bridge.Receive;
                core.NavigationStarting += (s, e) =>
                {
                    e.Cancel = !Lite2allsResources.TrustedPage(e.Uri, "/search.html");
                    if (!e.Cancel) { loaded = false; bridge.Cancel(); }
                };
                core.NewWindowRequested += (s, e) => e.Handled = true;
                core.DownloadStarting += (s, e) => e.Cancel = true;
                core.PermissionRequested += (s, e) => e.State = CoreWebView2PermissionState.Deny;
                core.ProcessFailed += (s, e) => { if (Current(s)) Recover(w, e.ProcessFailedKind.ToString()); };
                core.NavigationCompleted += async (s, e) =>
                {
                    if (!Current(s)) return;
                    if (!e.IsSuccess) { Recover(w, e.WebErrorStatus.ToString()); return; }
                    await NormalizeZoom(w);
                    if (!Current(s)) return;
                    loaded = true;
                    failures = 0;
                    if (requested) Display();
                };
                core.Navigate(Lite2allsResources.Origin + "search.html");
            }
            catch (Exception ex) { Recover(w, ex.Message); }
        }

        private async Task NormalizeZoom(WebView2 w)
        {
            try
            {
                string raw = await w.ExecuteScriptAsync("window.devicePixelRatio");
                double dpr;
                if (web == w && double.TryParse(raw, NumberStyles.Float, CultureInfo.InvariantCulture, out dpr) && dpr > 0)
                    w.ZoomFactor *= ScaleRatio / dpr;
            }
            catch (Exception ex) { Controller.Report(ex.Message); }
        }

        private async void Recover(WebView2 w, string reason)
        {
            await Task.Yield();
            if (closing || w != web) return;
            Controller.Report("搜索窗口 " + reason);
            ReleaseBrowser();
            if (++failures > 3) { HideSearch(); return; }
            await Task.Delay(failures * 400);
            if (!closing && Controller.State.Search.Enabled) EnsureBrowser();
        }

        private void ReleaseBrowser()
        {
            bridge.Cancel();
            var w = web;
            loaded = false;
            web = null;
            core = null;
            if (w != null) { Controls.Remove(w); w.Dispose(); }
        }

        protected override void WndProc(ref Message m)
        {
            if (m.Msg == 0x21 && Compact) { m.Result = (IntPtr)3; return; } // MA_NOACTIVATE
            if (m.Msg == KeyboardHookService.ExplorerTypeMessage)
            {
                int ch = unchecked((int)m.WParam.ToInt64());
                if ((ch >= '0' && ch <= '9') || (ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z'))
                    PresentForExplorer((char)ch, m.LParam);
                return;
            }
            if (m.Msg == KeyboardHookService.SearchTriggerMessage)
            {
                if (!closing && !Controller.Preview) Controller.ToggleQuickSearch();
                return;
            }
            base.WndProc(ref m);
            if (m.Msg == 0x02E0 && !closing && Visible && web != null)
            {
                ApplyWindowRegion();
                NormalizeAfterDpi(web);
            }
        }

        private async void NormalizeAfterDpi(WebView2 w)
        {
            await NormalizeZoom(w);
            if (w == web && !closing) Slice(true);
        }

        protected override void OnFormClosing(FormClosingEventArgs e)
        {
            if (!closing && e.CloseReason == CloseReason.UserClosing) { e.Cancel = true; Dismiss(); return; }
            base.OnFormClosing(e);
        }

        internal async Task CaptureScreenshotAsync(string output)
        {
            ScreenshotSamples.PopulateSyntheticBackdrop(capture, new Rectangle(0, 0, 2560, 1440));
            Present();
            DateTime deadline = DateTime.UtcNow.AddSeconds(30);
            while (!loaded || await web.ExecuteScriptAsync("window.__searchReady === true") != "true")
            {
                if (DateTime.UtcNow >= deadline) throw new TimeoutException("快速搜索截图未就绪");
                await Task.Delay(80);
            }
            await Task.Delay(350);
            using (var file = File.Create(Path.Combine(output, "10_quick_search.png")))
                await core.CapturePreviewAsync(CoreWebView2CapturePreviewImageFormat.Png, file);
            string gpu = await web.ExecuteScriptAsync("!!document.documentElement.dataset.gpu");
            Console.WriteLine("PASS 10_quick_search.png ({0}x{1}) {2}", Width, Height, gpu == "true" ? "WebGL2" : "CSS");
            await CheckNavigationAsync();

            // 预览上传/保存对话框底部精简悬挂条与 Quick Switch 提示胶囊。
            Rectangle fakeDlg = new Rectangle(640, 220, 960, 520);
            DockDialog(new IntPtr(1), fakeDlg, @"F:\杂\毕业材料");
            DateTime dockDeadline = DateTime.UtcNow.AddSeconds(15);
            while (!loaded || await web.ExecuteScriptAsync("window.__dockReady === true") != "true")
            {
                if (DateTime.UtcNow >= dockDeadline) throw new TimeoutException("悬挂搜索条截图未就绪");
                await Task.Delay(60);
            }
            Notify("chips", new object[] {
                new { name = "毕业材料", path = @"F:\杂\毕业材料" },
                new { name = "杂", path = @"F:\杂" },
                new { name = "下载", path = @"C:\Users\Demo\Downloads" }
            });
            Notify("switched", @"F:\杂\毕业材料");
            await Task.Delay(250);
            using (var file = File.Create(Path.Combine(output, "11_quick_search_dock.png")))
                await core.CapturePreviewAsync(CoreWebView2CapturePreviewImageFormat.Png, file);
            Console.WriteLine("PASS 11_quick_search_dock.png ({0}x{1})", Width, Height);
            HideSearch();

            // 预览资源管理器右下角向上展开模式（本文件夹命中不显示路径）。
            string sampleAlbum = null;
            foreach (SearchHit hit in SearchQueryEngine.Search(Controller.SearchSnapshot, null, new SearchSettings(), "暮色湖畔", "folder"))
            {
                sampleAlbum = hit.FullPath;
                break;
            }
            if (!string.IsNullOrEmpty(sampleAlbum) && Directory.Exists(sampleAlbum))
            {
                explorer = new IntPtr(1);
                ContextDir = sampleAlbum;
                LocalEntries = Win32DirectoryScanner.ListDirectEntries(sampleAlbum, false);
                initialText = "暮色";
                Display();
                DateTime expDeadline = DateTime.UtcNow.AddSeconds(15);
                while (!loaded || await web.ExecuteScriptAsync("window.__explorerReady === true") != "true")
                {
                    if (DateTime.UtcNow >= expDeadline) throw new TimeoutException("资源管理器右下角搜索截图未就绪");
                    await Task.Delay(60);
                }
                await Task.Delay(250);
                using (var file = File.Create(Path.Combine(output, "12_explorer_search.png")))
                    await core.CapturePreviewAsync(CoreWebView2CapturePreviewImageFormat.Png, file);
                Console.WriteLine("PASS 12_explorer_search.png ({0}x{1})", Width, Height);
                HideSearch();
            }
        }

        // 截图后只在样例数据上检查按键、过滤和动态高度，不执行任何文件操作。
        private async Task CheckNavigationAsync()
        {
            string selected = await web.ExecuteScriptAsync(
                "window.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown'}));" +
                "document.querySelector('[aria-selected=true]')?.id");
            if (selected != "\"hit-1\"") throw new InvalidOperationException("搜索键盘选择失败");
            int initial = Height;
            await web.ExecuteScriptAsync("window.dispatchEvent(new KeyboardEvent('keydown',{key:'Tab'}))");
            for (int attempt = 0; attempt < 100; attempt++)
            {
                await Task.Delay(40);
                if (Height >= initial) continue;
                if (await web.ExecuteScriptAsync(
                    "document.querySelector('[data-filter=file]').getAttribute('aria-pressed')==='true' && " +
                    "document.querySelectorAll('#results .item mark').length>=4") != "true") continue;
                await web.ExecuteScriptAsync("window.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}))");
                for (int n = 0; n < 50 && Visible; n++) await Task.Delay(30);
                if (Visible) throw new InvalidOperationException("Esc 未隐藏搜索窗");
                Console.WriteLine("PASS QuickSearch keyboard + filter + height + hide");
                return;
            }
            throw new TimeoutException("搜索筛选或动态高度校验失败");
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing && !closing)
            {
                closing = true;
                ReleaseBrowser();
                capture.Dispose();
                if (appIcon != null) appIcon.Dispose();
            }
            base.Dispose(disposing);
        }
    }
}
