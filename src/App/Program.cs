using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Web.WebView2.Core;
using Lite2alls.Core;

namespace Lite2alls.App
{
    internal static class Program
    {
        [STAThread]
        private static int Main(string[] args)
        {
            if (args.Length == 0) args = new[] { "--show" };
            string mode = args[0];
            bool isolated = mode == "--test" || mode == "--screenshot";
            try
            {
                Application.EnableVisualStyles();
                Application.SetCompatibleTextRenderingDefault(false);
                if (isolated)
                {
                    Console.SetOut(new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false)) { AutoFlush = true });
                    var temp = new AppPaths(Path.Combine(Path.GetTempPath(), "Lite2alls-" + Guid.NewGuid().ToString("N")));
                    temp.EnsureDirectories();
                    try
                    {
                        if (mode == "--test") { Test(temp); return 0; }
                        if (args.Length != 2) throw new ArgumentException("--screenshot <outputDir>");
                        return Screenshots(temp, Path.GetFullPath(args[1]));
                    }
                    finally { Clean(temp); }
                }

                bool relaunch = args.Length == 1 && args[0] == "--relaunch";
                if (!relaunch && !SingleInstanceIpc.ValidArgs(args)) return 2;
                if (args[0] == "--preview") args[1] = Path.GetFullPath(args[1]);
                using (var ipc = AcquireInstance(relaunch))
                {
                    if (relaunch)
                    {
                        if (!ipc.IsPrimary) return 1;
                        args = new[] { "--show" };
                    }
                    if (!ipc.IsPrimary) return ipc.Send(args) ? 0 : 1;
                    if (mode == "--exit") return 0;
                    using (var app = new Lite2allsController(new AppPaths(), null))
                    {
                        Application.ThreadException += delegate(object sender, System.Threading.ThreadExceptionEventArgs e)
                        {
                            app.Report(e.Exception.ToString());
                        };
                        var hwnd = app.Launcher.Handle;
                        ipc.Start(cmd => app.Launcher.BeginInvoke((Action)(() => app.DispatchCommand(cmd))));
                        app.Launcher.BeginInvoke((Action)(() => app.Start(args)));
                        Application.Run();
                    }
                }
                return 0;
            }
            catch (Exception ex)
            {
                if (isolated) Console.WriteLine("FAIL " + ex);
                else
                {
                    try { new RollingLogger(new AppPaths()).Write(ex.ToString()); }
                    catch (IOException) { }
                    catch (UnauthorizedAccessException) { }
                }
                return 1;
            }
            finally { OfficePreviewHost.Cleanup(); }
        }

        private static SingleInstanceIpc AcquireInstance(bool relaunch)
        {
            // 提权进程先等旧实例释放互斥体，避免把重启请求转发回旧实例。
            var ipc = new SingleInstanceIpc();
            for (int retry = 0; relaunch && !ipc.IsPrimary && retry < 30; retry++)
            {
                ipc.Dispose();
                Thread.Sleep(200);
                ipc = new SingleInstanceIpc();
            }
            return ipc;
        }

        private static void Clean(AppPaths paths)
        {
            for (int i = 0; i < 40; ++i)
            {
                try { Directory.Delete(paths.Root, true); return; }
                catch (DirectoryNotFoundException) { return; }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
                System.Threading.Thread.Sleep(100);
            }
        }

        private static void Check(bool passed, string label)
        {
            if (!passed) throw new InvalidOperationException(label);
            Console.WriteLine("PASS " + label);
        }

        private static void TestGestureOverlayZOrder()
        {
            var dummy = new NativeWindow();
            try
            {
                dummy.CreateHandle(new CreateParams {
                    X = 0, Y = 0, Width = 16, Height = 16,
                    Style = unchecked((int)0x90000000), ExStyle = 0x08000080
                });
                Check(Win32Interop.IsWindowVisible(dummy.Handle) &&
                    (Win32Interop.GetWindowLong(dummy.Handle, Win32Interop.GWL_EXSTYLE) &
                    Win32Interop.WS_EX_TOPMOST) == 0, "手势测试窗口可见且非置顶");

                using (var trail = new TrailOverlayWindow())
                using (var hud = new GestureHudWindow())
                {
                    var settings = DefaultStateFactory.CreateDefault().Gesture;
                    var points = new[] { new PointF(100, 80), new PointF(60, 80), new PointF(20, 80) };
                    var rule = new GestureRule { Name = "唤起启动台", ActionType = GestureActionType.ToggleLauncher };
                    trail.Render(points, settings, true);
                    hud.Render(rule, settings);
                    Check(trail.IsVisibleOverlay && hud.IsVisibleOverlay, "轨迹和提示均可见");
                    const uint required = Win32Interop.WS_EX_TOPMOST | 0x80000u;
                    Check((Win32Interop.GetWindowLong(trail.Handle, Win32Interop.GWL_EXSTYLE) & required) == required &&
                        (Win32Interop.GetWindowLong(hud.Handle, Win32Interop.GWL_EXSTYLE) & required) == required,
                        "轨迹和提示均为置顶分层窗口");
                    Check(!trail.IsDemotedBelowNonTopmost() && !hud.IsDemotedBelowNonTopmost(),
                        "轨迹和提示位于普通窗口之上");

                    const uint flags = 0x0001u | 0x0002u | 0x0010u;
                    Check(Win32Interop.SetWindowPos(trail.Handle, new IntPtr(1), 0, 0, 0, 0, flags),
                        "轨迹窗口置底");
                    Check(trail.IsDemotedBelowNonTopmost(), "检测轨迹降级");
                    trail.Render(points, settings, true);
                    Check(!trail.IsDemotedBelowNonTopmost() && trail.IsVisibleOverlay, "轨迹重绘恢复置顶");

                    Check(!hud.Render(rule, settings), "提示命中缓存");
                    Check(Win32Interop.SetWindowPos(hud.Handle, new IntPtr(1), 0, 0, 0, 0, flags),
                        "提示窗口置底");
                    Check(hud.IsDemotedBelowNonTopmost(), "检测提示降级");
                    hud.Render(rule, settings);
                    Check(!hud.IsDemotedBelowNonTopmost() && hud.IsVisibleOverlay, "提示命中缓存时恢复置顶");

                    trail.Hide();
                    hud.Hide();
                    Check(!Win32Interop.IsWindowVisible(trail.Handle) && !Win32Interop.IsWindowVisible(hud.Handle),
                        "轨迹和提示均已隐藏");
                }
            }
            finally
            {
                if (dummy.Handle != IntPtr.Zero) dummy.DestroyHandle();
            }
        }

        private static void TestExplorerSelectionSync()
        {
            Check(ExplorerSelectionService.SameDirectory(@"C:\Windows\", @"c:\WINDOWS") &&
                ExplorerSelectionService.SameDirectory(@"C:\", "c:/") &&
                !ExplorerSelectionService.SameDirectory(@"C:\Windows", @"C:\Windows\System32"), "快览目录匹配");
            string desktop = Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory);
            string common = Environment.GetFolderPath(Environment.SpecialFolder.CommonDesktopDirectory);
            Check(ExplorerSelectionService.IsDesktopPath(Path.Combine(desktop, "user.txt")), "快览用户桌面");
            Check(ExplorerSelectionService.IsDesktopPath(Path.Combine(common, "public.txt")), "快览公共桌面");
            Check(!ExplorerSelectionService.IsDesktopPath(Path.Combine(Path.GetTempPath(), "temp.txt")), "快览排除临时目录");
            Check(!ExplorerSelectionService.SelectPathInExplorer(IntPtr.Zero, false, @"C:\Windows\notepad.exe"), "快览拒绝空窗口");
            Check(ExplorerSelectionService.OnShellThread(() => Thread.CurrentThread.GetApartmentState() == ApartmentState.STA)
                .GetAwaiter().GetResult(), "快览 Shell STA 线程");
        }

        private static void Test(AppPaths paths)
        {
            TestExplorerSelectionSync();
            TestGestureOverlayZOrder();
            var state = DefaultStateFactory.CreateDefault();
            var match = DtwRecognizer.Match(new[] { new Point(100, 0), new Point(50, 0), Point.Empty }, "*", state.Gesture);
            Check(match != null && match.ActionType == GestureActionType.ToggleLauncher, "Core DTW LEFT");
            Check(ShortcutParser.ValidateAction(GestureActionType.QuickPeekSelected, null, "*"), "QuickPeekSelected gesture action");
            Check(FileTypeClassifier.Classify("demo.html").Kind == PreviewKind.Html, "HTML classification");

            var store = new AtomicConfigStore(paths);
            store.Save(state);
            state.Glass.WindowWidth = 912;
            state.Peek.TriggerHotkey = "Ctrl+Space";
            store.Save(state);
            var loaded = store.Load();
            Check(loaded.Glass.WindowWidth == 912 && loaded.Peek.TriggerHotkey == "Ctrl+Space", "Unified AtomicConfigStore round-trip");

            string sampleDir = Path.Combine(paths.Root, "samples");
            ScreenshotSamples.Create(sampleDir);
            TestSearch(paths, sampleDir);
            Check(Directory.Exists(Path.Combine(sampleDir, "Gallery")), "ScreenshotSamples gallery");

            using (var capture = new BackdropCapture())
            {
                byte[] screen = new byte[4 * 2 * 4];
                screen[2] = 255; screen[3] = 255;
                screen[2 * 4 + 1] = 255; screen[2 * 4 + 3] = 255;
                capture.SetSyntheticScreen(screen, new Rectangle(0, 0, 4, 2));
                BackdropSnapshot snap = capture.SliceRegion(new Rectangle(2, 0, 2, 1));
                Check(snap != null && snap.BmpBytes[55] == 255 && snap.Width == 2, "BackdropCapture SliceRegion");
                capture.ClearScreenSnapshot();
                Check(!capture.HasScreenSnapshot, "BackdropCapture ClearScreenSnapshot");
            }

            var streamer = new RangeFileStreamer();
            string htmlFile = Path.Combine(sampleDir, "demo.html");
            string tok = streamer.Issue(htmlFile);
            RangeResponse r206 = streamer.Read(tok, "bytes=0-15");
            Check(r206 != null && r206.Status == 206 && r206.Data.Length == 16, "RangeFileStreamer 206");

            string suffix = ".test." + Guid.NewGuid().ToString("N");
            using (var server = new SingleInstanceIpc(suffix))
            using (var client = new SingleInstanceIpc(suffix))
            using (var sig = new System.Threading.AutoResetEvent(false))
            {
                string[] received = null;
                server.Start(c => { received = c; sig.Set(); });
                bool ok = server.IsPrimary && !client.IsPrimary &&
                    client.Send(new[] { "--preview", htmlFile }) && sig.WaitOne(3000) &&
                    received != null && received.Length == 2 && received[0] == "--preview" && received[1] == htmlFile;
                Check(ok, "SingleInstanceIpc string[] --preview");
            }

            var cache = new IconCacheStore(paths);
            byte[] icon = new ShellIconExtractor(cache).ExtractBestIconPng(@"C:\Windows\notepad.exe");
            Check(IconCacheStore.IsPng(icon), "ShellIconExtractor PNG");
            TestSearchIcons();

            using (Icon trayIc = Win32Interop.LoadTrayIcon())
                Check(trayIc != null && trayIc.Width >= 16, "Embedded TrayIcon " + (trayIc == null ? "null" : trayIc.Width + "x" + trayIc.Height));
            using (Icon appIc = Win32Interop.LoadAppWindowIcon())
                Check(appIc != null && appIc.Width >= 16, "Embedded AppIcon " + (appIc == null ? "null" : appIc.Width + "x" + appIc.Height));

            using (var hud = GestureHudWindow.RenderToBitmap("快览选中文件", "Lite2alls · RIGHT", true, "#F59E42", 18))
                Check(hud.Width > hud.Height && hud.GetPixel(0, 0).A == 0 && hud.GetPixel(hud.Width / 2, hud.Height / 2).A > 150,
                    "Liquid Glass HUD " + hud.Width + "x" + hud.Height);

            string dropDir = Directory.CreateDirectory(Path.Combine(paths.Root, "drop-test")).FullName;
            string dropTxt = Path.Combine(dropDir, "notes.txt");
            string dropPng = Path.Combine(dropDir, "broken.png");
            File.WriteAllText(dropTxt, "hello");
            File.WriteAllText(dropPng, "not a real png");
            using (var previewApp = new Lite2allsController(paths, DefaultStateFactory.CreateDefault()))
            {
                var wb = new WebBridgeHandler(previewApp.Launcher);
                AppEntry txtEntry = wb.BuildEntryFromPath(dropTxt);
                AppEntry pngEntry = wb.BuildEntryFromPath(dropPng);
                AppEntry dirEntry = wb.BuildEntryFromPath(dropDir);
                bool missingRejected = false;
                try { wb.BuildEntryFromPath(Path.Combine(dropDir, "missing.txt")); }
                catch (ArgumentException) { missingRejected = true; }
                Check(txtEntry.Name == "notes.txt" && txtEntry.TargetPath == dropTxt &&
                    pngEntry.Name == "broken.png" && pngEntry.TargetPath == dropPng &&
                    dirEntry.Name == "drop-test" && dirEntry.TargetPath == dropDir &&
                    missingRejected, "Desk accepts arbitrary files, folders, and invalid PNG safely");
                Check(!previewApp.Search.IsDraggingFile && !previewApp.Launcher.CanAcceptSearchDrop,
                    "Coexistence initial drag/drop state");
                UpdateStatusDto upd = previewApp.Updater.GetStatus();
                Check(upd.CurrentVersion == AppVersion.Current && upd.Phase == "idle" &&
                    UpdateLogic.CanWriteInstallDir(paths.Root), "ReleaseUpdater initial status and writable probe");
            }

            byte[] lnkClsid = { 0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46 };
            byte[] lnkRunAs = new byte[76];
            byte[] lnkNormal = new byte[76];
            lnkRunAs[0] = lnkNormal[0] = 0x4C;
            Array.Copy(lnkClsid, 0, lnkRunAs, 4, lnkClsid.Length);
            Array.Copy(lnkClsid, 0, lnkNormal, 4, lnkClsid.Length);
            Array.Copy(BitConverter.GetBytes(0x00002000u), 0, lnkRunAs, 20, 4);
            string lnkRunAsFile = Path.Combine(dropDir, "elevated.lnk");
            string lnkNormalFile = Path.Combine(dropDir, "normal.lnk");
            File.WriteAllBytes(lnkRunAsFile, lnkRunAs);
            File.WriteAllBytes(lnkNormalFile, lnkNormal);
            Check(AppLauncher.HasLnkRunAsUser(lnkRunAsFile) &&
                !AppLauncher.HasLnkRunAsUser(lnkNormalFile) &&
                !AppLauncher.HasLnkRunAsUser(dropTxt), "AppLauncher HasLnkRunAsUser");
            LaunchResult missingLaunch = AppLauncher.Launch(new AppEntry { TargetPath = Path.Combine(dropDir, "no-such-app.exe") });
            Check(!missingLaunch.Ok && !string.IsNullOrEmpty(missingLaunch.ErrorMessage), "AppLauncher rejects missing rooted target");
            LaunchResult cmdLaunch = AppLauncher.Launch(new AppEntry
            {
                TargetPath = Path.Combine(Environment.SystemDirectory, "cmd.exe"),
                Arguments = "/c exit 0"
            });
            Check(cmdLaunch.Ok, "AppLauncher direct CreateProcess launch");

            string version = CoreWebView2Environment.GetAvailableBrowserVersionString();
            Check(!string.IsNullOrEmpty(version), "WebView2 Runtime " + version);
        }

        private static void TestSearchIcons()
        {
            Check(new[] { ".exe", ".EXE", ".lnk", ".ico", ".url", ".msi", ".scr", ".cpl" }
                .All(ShellIconExtractor.HasPerFileIcon) &&
                !new[] { ".txt", ".png", ".pdf", "", null }.Any(ShellIconExtractor.HasPerFileIcon),
                "Search per-file extensions");
            Check(!new[] { Win32Interop.INVALID_FILE_ATTRIBUTES, Win32Interop.FILE_ATTRIBUTE_DIRECTORY,
                Win32Interop.FILE_ATTRIBUTE_OFFLINE, Win32Interop.FILE_ATTRIBUTE_RECALL_ON_OPEN,
                Win32Interop.FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS }.Any(ShellIconExtractor.IsSafeLocalFileAttributes) &&
                ShellIconExtractor.IsSafeLocalFileAttributes(128u) && ShellIconExtractor.IsSafeLocalFileAttributes(0x400u),
                "Search icon attributes");
            const string notepad = @"C:\Windows\notepad.exe";
            Check(new[] { @"\\server\share\a.exe", @"\\?\UNC\server\share\a.exe", "", "relative.exe" }
                .All(ShellIconExtractor.IsRemoteOrSlowPath) && !ShellIconExtractor.IsRemoteOrSlowPath(notepad),
                "Search icon local paths");
            const string prefix = "data:image/png;base64,";
            string notepadIcon = ShellIconExtractor.ExtractSearchIconDataUrl(notepad);
            string explorerIcon = ShellIconExtractor.ExtractSearchIconDataUrl(@"C:\Windows\explorer.exe");
            string genericExeIcon = SearchBridgeHandler.ExtensionIcon(".exe");
            Check(new[] { notepadIcon, explorerIcon }.All(src => src.StartsWith(prefix, StringComparison.Ordinal) &&
                IconCacheStore.IsPng(Convert.FromBase64String(src.Substring(prefix.Length)))) &&
                notepadIcon != explorerIcon && notepadIcon != genericExeIcon && explorerIcon != genericExeIcon,
                "Search distinct executable PNGs");

            int misses = 0;
            using (var loader = new SearchIconLoader(3, path =>
            {
                if (path != "missing") return path;
                misses++;
                return "";
            }))
            {
                string value;
                foreach (string key in new[] { "1", "2", "3", "1", "4" }) loader.GetOrExtractSync(key);
                Check(loader.CacheCount == 3 && loader.TryGetCached("1", out value) &&
                    !loader.TryGetCached("2", out value) && loader.TryGetCached("3", out value) &&
                    loader.TryGetCached("4", out value), "Search icon LRU");
                Check(loader.GetOrExtractSync("missing") == "" && loader.TryGetCached("MISSING", out value) &&
                    value == "" && loader.GetOrExtractSync("missing") == "" && misses == 1, "Search negative cache");
            }

            using (var done = new ManualResetEventSlim())
            using (var cancel = new CancellationTokenSource())
            {
                var received = new List<int>();
                bool sta = true, stale = false;
                using (var loader = new SearchIconLoader(10, path =>
                {
                    sta &= Thread.CurrentThread.GetApartmentState() == ApartmentState.STA;
                    if (path == "cancel") cancel.Cancel();
                    return path;
                }))
                {
                    var jobs = Enumerable.Range(0, 6).Reverse().Select(i =>
                        new SearchIconJob { Row = i, Path = i.ToString() }).ToList();
                    loader.Enqueue(1, jobs, CancellationToken.None, (v, updates) =>
                    {
                        received.AddRange(updates.Select(u => u.row));
                        if (received.Count == 6) done.Set();
                    });
                    Check(done.Wait(5000) && sta && received.SequenceEqual(Enumerable.Range(0, 6)),
                        "Search icon STA row order");
                    done.Reset();
                    loader.Enqueue(2, new List<SearchIconJob> { new SearchIconJob { Path = "cancel" } },
                        cancel.Token, (v, updates) => stale = true);
                    // 等待取消发生，再用同一工作线程的下一批确认旧批次已退出。
                    Check(cancel.Token.WaitHandle.WaitOne(5000), "Search icon cancellation requested");
                    loader.Enqueue(3, jobs, CancellationToken.None, (v, updates) => done.Set());
                    Check(done.Wait(5000) && !stale, "Search icon cancellation");
                }
            }
        }

        private static void TestSearch(AppPaths paths, string root)
        {
            Check(SingleInstanceIpc.ValidArgs(new[] { "--search" }) && SingleInstanceIpc.ValidArgs(new[] { "--search-settings" })
                && ShortcutParser.ValidateAction(GestureActionType.ToggleQuickSearch, null, "*"), "QuickSearch IPC + gesture");
            var settings = new SearchSettings();
            settings.CustomRoots.Add(Path.Combine(root, "Gallery"));
            settings.CustomRoots.Add(root);
            var roots = SearchRootResolver.Resolve(settings);
            Check(roots.Count == 1 && roots[0] == root, "Nested search roots");
            string ignored = Directory.CreateDirectory(Path.Combine(root, "node_modules")).FullName;
            File.WriteAllText(Path.Combine(ignored, "ignored-file.txt"), "");
            string hidden = Path.Combine(root, "hidden-file.txt");
            File.WriteAllText(hidden, "");
            File.SetAttributes(hidden, FileAttributes.Hidden);
            var timer = System.Diagnostics.Stopwatch.StartNew();
            var index = Win32DirectoryScanner.Scan(roots, settings, CancellationToken.None);
            timer.Stop();
            Console.WriteLine("SCAN {0} files {1} folders {2} bytes {3:F2} ms",
                index.FileCount, index.FolderCount, index.EstimatedMemoryBytes, timer.Elapsed.TotalMilliseconds);
            Func<CompactFileIndex, string, bool> found = (snapshot, query) =>
                SearchQueryEngine.Search(snapshot, null, settings, query, "file").Count > 0;
            Check(found(index, "floorplan") && found(index, "暮色") && found(index, "ms") &&
                !found(index, "ignored-file") && !found(index, "hidden-file"), "Win32 scan + Chinese + initials + exclusions");
            index.SaveBinary(paths.SearchIndexPath, "samples");
            var loaded = new CompactFileIndex();
            Check(loaded.TryLoadBinary(paths.SearchIndexPath, "samples") && found(loaded, "ms") &&
                loaded.FileCount == index.FileCount, "Search binary round trip");
            using (var provider = new DirectoryIndexProvider(paths, Console.WriteLine, null))
            {
                provider.Start(settings);
                Check(SpinWait.SpinUntil(() => !provider.Status.Scanning, 8000) && found(provider.Snapshot, "floorplan"),
                    "DirectoryScanner refresh");
                string a = Path.Combine(root, "watch-first.txt"), b = Path.Combine(root, "watch-second.txt");
                File.WriteAllText(a, "");
                Check(SpinWait.SpinUntil(() => found(provider.Snapshot, "watch-first"), 5000), "Watcher create");
                File.Move(a, b);
                Check(SpinWait.SpinUntil(() => found(provider.Snapshot, "watch-second") &&
                    !found(provider.Snapshot, "watch-first"), 5000), "Watcher rename");
                File.Delete(b);
                Check(SpinWait.SpinUntil(() => !found(provider.Snapshot, "watch-second"), 5000), "Watcher delete");
                settings.Enabled = false;
                provider.Reload(settings);
                Check(provider.Snapshot.Empty && !provider.Status.Enabled, "Search disabled");
            }

            // 只在内存里构造规模样本，不枚举个人磁盘。
            var large = new CompactFileIndex();
            DateTime now = DateTime.UtcNow;
            int first = large.AddEntry(-1, root, true, now);
            for (int i = 0; i < 1000; i++)
            {
                int dir = large.AddEntry(first, "Gallery" + i, true, now);
                for (int n = 0; n < 200; n++)
                    large.AddEntry(dir, (n % 5 == 0 ? "暮色湖畔" : "landscape") + n + ".png", false, now);
            }
            timer.Restart();
            var hits = SearchQueryEngine.Search(large, null, new SearchSettings(), "landscape17", "file");
            timer.Stop();
            Check(hits.Count == 40, "Search 200000 Top-K");
            Console.WriteLine("INDEX 200000 files {0} folders {1} bytes, query {2:F2} ms",
                large.FolderCount, large.EstimatedMemoryBytes, timer.Elapsed.TotalMilliseconds);
        }

        private static void SaveHud(string output)
        {
            using (var hud = GestureHudWindow.RenderToBitmap("唤起启动台", "LEFT · Lite2alls", true, "#F59E42", 18))
            using (var bg = new Bitmap(Math.Max(520, hud.Width + 120), Math.Max(180, hud.Height + 80), PixelFormat.Format32bppArgb))
            using (Graphics g = Graphics.FromImage(bg))
            {
                using (var brush = new System.Drawing.Drawing2D.LinearGradientBrush(
                    new Point(0, 0), new Point(bg.Width, bg.Height),
                    Color.FromArgb(196, 222, 250), Color.FromArgb(248, 214, 214)))
                    g.FillRectangle(brush, 0, 0, bg.Width, bg.Height);
                g.DrawImageUnscaled(hud, (bg.Width - hud.Width) / 2, (bg.Height - hud.Height) / 2);
                bg.Save(Path.Combine(output, "08_gesture_hud.png"), ImageFormat.Png);
            }
        }

        private static AppState PreviewState(AppPaths paths)
        {
            var state = DefaultStateFactory.CreateDefault();
            state.Gesture.Rules.Insert(0, new GestureRule
            {
                App = "*",
                Sign = "R",
                Name = "快览选中文件",
                ActionType = GestureActionType.QuickPeekSelected
            });
            var cache = new IconCacheStore(paths);
            // 截图只使用本机系统图标和隔离样例，避免读取用户业务数据。
            if (!state.Launcher.Categories.Any(c => c.Items.Count > 0))
            {
                var extractor = new ShellIconExtractor(cache);
                string[] names = { "记事本", "计算器", "画图", "命令提示符", "任务管理器", "截图工具", "放大镜", "远程桌面" };
                string[] files = { "notepad", "calc", "mspaint", "cmd", "taskmgr", "SnippingTool", "magnify", "mstsc" };
                for (int i = 0; i < names.Length; ++i)
                {
                    string file = Path.Combine(Environment.SystemDirectory, files[i] + ".exe");
                    byte[] png = extractor.ExtractBestIconPng(file);
                    state.Launcher.Categories[0].Items.Add(new AppEntry
                    {
                        Name = names[i], TargetPath = file, IconHash = png == null ? null : cache.SavePng(png)
                    });
                }
            }
            state.Launcher.LastCategoryId = state.Launcher.Categories.OrderByDescending(c => c.Items.Count).First().Id;
            return state;
        }

        private static int Screenshots(AppPaths temp, string output)
        {
            Directory.CreateDirectory(output);
            SaveHud(output);
            Console.WriteLine("PASS 08_gesture_hud.png");
            string samples = Path.Combine(temp.Root, "samples");
            ScreenshotSamples.Create(samples);
            int code = 1;
            using (var app = new Lite2allsController(temp, PreviewState(temp)))
            {
                var sampleSettings = new SearchSettings();
                sampleSettings.CustomRoots.Add(samples);
                app.SetSampleIndex(Win32DirectoryScanner.Scan(sampleSettings.CustomRoots, sampleSettings, CancellationToken.None));
                var hwnd = app.Launcher.Handle;
                app.Launcher.BeginInvoke((Action)(async delegate
                {
                    try
                    {
                        ScreenshotSamples.PopulateSyntheticBackdrop(app.Launcher.ScreenBackdrop, new Rectangle(0, 0, 2560, 1440));
                        app.Launcher.ShowView("launcher");
                        Task launcherShots = CaptureLauncherViews(app.Launcher, output);
                        if (await Task.WhenAny(launcherShots, Task.Delay(60000)) != launcherShots)
                            throw new TimeoutException("Launcher 截图超时");
                        await launcherShots;
                        app.Launcher.Hide();

                        Task peekShots = app.Peek.CaptureScreenshotsAsync(samples, output);
                        if (await Task.WhenAny(peekShots, Task.Delay(60000)) != peekShots)
                            throw new TimeoutException("Peek 截图超时");
                        await peekShots;
                        app.State.Launcher.Categories[0].Items.Add(new AppEntry {
                            Name = "暮色湖畔 · 放映", TargetPath = Path.Combine(samples, "demo.html"),
                            LaunchCount = 10
                        });
                        await app.Search.CaptureScreenshotAsync(output);
                        code = 0;
                    }
                    catch (Exception ex) { Console.WriteLine("FAIL " + ex); }
                    finally { app.Quit(); }
                }));
                Application.Run();
            }
            return code;
        }

        private static async Task CaptureLauncherViews(LauncherHostForm host, string output)
        {
            const string ready = "window.__lite2allsReady === true && typeof window.__lite2allsSetView === 'function'";
            for (int i = 0; ; ++i)
            {
                if (i >= 300) throw new TimeoutException("等待 window.__lite2allsReady 超时 " + host.BrowserFailure);
                await Task.Delay(100);
                if (host.Browser != null && await host.Browser.ExecuteScriptAsync(ready) == "true") break;
            }
            string[] files = { "01_launcher_liquid", "02_launcher_frosted", "03_gesture_studio", "04_settings_unified" };
            for (int i = 0; i < files.Length; ++i)
            {
                var req = new
                {
                    view = i == 3 ? "settings" : i == 2 ? "gestures" : "launcher",
                    material = i == 1 ? "frosted" : "liquid",
                    anchor = i == 3 ? "quicksearch" : ""
                };
                string js = "window.__l2aPaint=0; Promise.resolve(window.__lite2allsSetView(" +
                    host.Json.Serialize(req) + ")).then(()=>document.fonts.ready).then(()=>" +
                    "requestAnimationFrame(()=>requestAnimationFrame(()=>window.__l2aPaint=1))).catch(()=>window.__l2aPaint=-1);true";
                var browser = host.Browser;
                if (await browser.ExecuteScriptAsync(js) != "true") throw new InvalidOperationException("视图切换失败");
                for (int n = 0; ; ++n)
                {
                    await Task.Delay(50);
                    string painted = await browser.ExecuteScriptAsync("window.__l2aPaint");
                    if (painted == "1") break;
                    if (painted == "-1" || n >= 100) throw new InvalidOperationException("视图渲染失败 " + files[i]);
                }
                await Task.Delay(350);
                using (var stream = new FileStream(Path.Combine(output, files[i] + ".png"), FileMode.Create, FileAccess.Write, FileShare.None))
                    await browser.CapturePreviewAsync(CoreWebView2CapturePreviewImageFormat.Png, stream);
                Console.WriteLine("PASS " + files[i] + ".png");
            }
        }
    }
}
