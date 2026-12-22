using System;
using System.Diagnostics;
using System.Drawing;
using System.Threading;
using System.Threading.Tasks;
using Lite2alls.Core;
using W = Lite2alls.App.Win32Interop;

namespace Lite2alls.App
{
    internal sealed class FileDialogWatcher : IDisposable
    {
        private const uint Foreground = 3, MoveEnd = 11, DialogStart = 0x0010, Destroy = 0x8001, ObjectShow = 0x8002, ObjectFocus = 0x8005, Location = 0x800B;
        private readonly Lite2allsController app;
        private readonly QuickSwitchTracker tracker = new QuickSwitchTracker();
        private readonly Stopwatch clock = Stopwatch.StartNew();
        private readonly W.ForegroundProc callback;
        private readonly IntPtr[] hooks = new IntPtr[7];
        private readonly System.Windows.Forms.Timer guard = new System.Windows.Forms.Timer { Interval = 250 };
        private bool dock, quick, disposed, positionQueued, reading;
        private int generation;
        private IntPtr tracked, attached, activating, explorer;
        private Rectangle lastBounds;
        private long explorerAt;
        private CancellationTokenSource navigation;

        internal FileDialogWatcher(Lite2allsController controller)
        {
            app = controller;
            callback = OnEvent;
            guard.Tick += delegate { CheckPosition(); };
        }

        internal void Reload()
        {
            if (disposed) return;
            SearchSettings settings = app.State.Search;
            bool nextDock = settings.Enabled && settings.FileDialogDock;
            bool nextQuick = settings.Enabled && settings.QuickSwitch;
            if (dock == nextDock && quick == nextQuick) return;
            Stop();
            dock = nextDock;
            quick = nextQuick;
            if ((!dock && !quick) || app.Preview || app.Search.Handle == IntPtr.Zero) return;

            hooks[0] = Hook(Foreground);
            hooks[1] = Hook(Destroy);
            hooks[2] = Hook(DialogStart);
            hooks[3] = Hook(ObjectShow);
            hooks[4] = Hook(ObjectFocus);
            if (dock)
            {
                hooks[5] = Hook(MoveEnd);
                hooks[6] = Hook(Location);
            }
            Refresh();
        }

        private IntPtr Hook(uint type)
        {
            IntPtr hook = W.SetWinEventHook(type, type, IntPtr.Zero, callback, 0, 0, 0);
            if (hook == IntPtr.Zero) app.Report("文件对话框事件监听失败 " + type);
            return hook;
        }

        internal void Refresh()
        {
            if (!disposed && !app.Preview && (dock || quick)) Activate(W.GetForegroundWindow());
        }

        // OUTOFCONTEXT 事件在安装钩子的消息线程回调。只做筛选和投递，不在回调中跨进程通信。
        private void OnEvent(IntPtr hook, uint type, IntPtr window, int objectId, int childId, uint thread, uint time)
        {
            if (disposed || window == IntPtr.Zero || childId != 0) return;
            bool isHint = false;
            IntPtr target = window;
            if (type == ObjectFocus)
            {
                if (objectId != 0 && objectId != -4) return;
                target = W.GetAncestor(window, 2);
                if (target == IntPtr.Zero || target == attached || target == activating || target == app.Search.Handle ||
                    FileDialogNavigator.ClassOf(target) != "#32770") return;
                isHint = true;
            }
            else if (type == DialogStart || type == ObjectShow)
            {
                if (objectId != 0 || window == attached || window == activating || window == app.Search.Handle ||
                    FileDialogNavigator.ClassOf(window) != "#32770") return;
                isHint = true;
            }
            else if (objectId != 0)
            {
                return;
            }
            bool position = type == MoveEnd || type == Location;
            if (position && (window != attached || positionQueued)) return;
            if (type == Destroy && window != attached && window != tracked && window != explorer && window != activating) return;
            if (position) positionQueued = true;
            try
            {
                app.Search.BeginInvoke(new Action(delegate
                {
                    if (disposed || Array.IndexOf(hooks, hook) < 0) return;
                    if (position)
                    {
                        positionQueued = false;
                        CheckPosition();
                    }
                    else if (type == Foreground || isHint) Activate(target, isHint);
                    else
                    {
                        if (window == tracked || window == explorer || window == activating) ResetTracking();
                        if (window == attached) Detach();
                    }
                }));
            }
            catch (InvalidOperationException) { positionQueued = false; }
        }

        private static bool IsTransition(string name)
        {
            return name == "Shell_TrayWnd" || name == "Shell_SecondaryTrayWnd" ||
                name == "TaskSwitcherWnd" || name == "MultitaskingViewFrame" ||
                name == "XamlExplorerHostIslandWindow" || name == "TaskListThumbnailWnd" ||
                name == "NotifyIconOverflowWindow";
        }

        private async void Activate(IntPtr window, bool dialogHint = false)
        {
            if (dialogHint && (window == attached || window == activating)) return;
            bool current = W.GetForegroundWindow() == window;
            if (window == app.Search.Handle || (!dialogHint && current && app.Search.IsForeground())) return;
            string name = FileDialogNavigator.ClassOf(window);
            if (!dialogHint && current && window != attached) Detach();
            if (IsTransition(name)) return;

            int version = ++generation;
            CancelNavigation();
            if (name == "CabinetWClass" || name == "ExploreWClass")
            {
                if (quick && tracked != IntPtr.Zero)
                {
                    explorer = window;
                    explorerAt = clock.ElapsedMilliseconds;
                }
                return;
            }
            if (name != "#32770")
            {
                if (!dialogHint && current) ResetTracking();
                return;
            }
            if (!dialogHint && !current) { ResetTracking(); return; }

            // 初次打开时文件对话框可能比 FOREGROUND 更晚才完成子控件初始化，或仅触发 DIALOGSTART/SHOW/FOCUS。
            activating = window;
            try
            {
                bool ready = false;
                int[] delays = { 0, 40, 80, 120, 180, 250, 350, 450, 550 };
                for (int i = 0; i < delays.Length; i++)
                {
                    if (delays[i] > 0) await Task.Delay(delays[i]);
                    if (disposed || generation != version) return;
                    if (i >= 2 && !FileDialogNavigator.IsAlive(window)) break;
                    if (W.GetForegroundWindow() == window && FileDialogNavigator.IsFileDialog(window))
                    {
                        ready = true;
                        break;
                    }
                }
                if (!ready)
                {
                    if (!dialogHint || W.GetForegroundWindow() == window) { ResetTracking(); Detach(); }
                    return;
                }
            }
            finally
            {
                if (generation == version && activating == window) activating = IntPtr.Zero;
            }
            if (!Active(window, version)) return;
            if (dock) Attach(window, null);
            if (!quick) return;

            long returnedAt = clock.ElapsedMilliseconds;
            if (explorer != IntPtr.Zero && tracked == window && returnedAt - explorerAt <= 15000)
            {
                // 返回时再取目录，包含停留在资源管理器期间进入的子目录。
                Task<string> folder = ReadFolder(explorer);
                await Task.WhenAny(folder, Task.Delay(1500));
                if (!Active(window, version)) return;
                tracker.Observe(QuickSwitchWindow.Explorer, explorer,
                    folder.Status == TaskStatus.RanToCompletion ? folder.Result : null, explorerAt);
            }

            explorer = IntPtr.Zero;
            tracked = window;
            QuickSwitchRequest request = tracker.Observe(QuickSwitchWindow.FileDialog, window, null, returnedAt);
            if (request == null || !Active(window, version)) return;
            navigation = new CancellationTokenSource();
            bool switched = await FileDialogNavigator.SwitchFolder(request.Dialog, request.Path, navigation.Token);
            if (!Active(window, version)) return;
            CancelNavigation();
            if (switched && dock && attached == window && app.Search.DialogHandle == window)
                Attach(window, request.Path);
        }

        private bool Active(IntPtr window, int version)
        {
            return !disposed && generation == version && window == W.GetForegroundWindow();
        }

        // Shell COM 查询可能阻塞。限制并行度，过期结果仅由对应的前台事件消费。
        private async Task<string> ReadFolder(IntPtr window)
        {
            if (reading) return null;
            reading = true;
            try
            {
                return await ExplorerSelectionService.OnShellThread(() => ExplorerSelectionService.GetExplorerFolderPath(window));
            }
            catch (Exception) { return null; }
            finally { reading = false; }
        }

        private void CheckPosition()
        {
            if (disposed || attached == IntPtr.Zero) return;
            if (app.Search.DialogHandle != attached ||
                (W.GetForegroundWindow() != attached && !app.Search.IsForeground()) ||
                !FileDialogNavigator.IsFileDialog(attached))
            {
                Detach();
                return;
            }
            Attach(attached, null);
        }

        private void Attach(IntPtr window, string switchedFolder)
        {
            W.WindowBounds r;
            if (!W.GetWindowRect(window, out r) || r.Right <= r.Left || r.Bottom <= r.Top) { Detach(); return; }
            Rectangle bounds = Rectangle.FromLTRB(r.Left, r.Top, r.Right, r.Bottom);
            if (attached == window && app.Search.DialogHandle == window && lastBounds == bounds && switchedFolder == null)
                return;
            attached = window;
            lastBounds = bounds;
            app.Search.DockDialog(window, bounds, switchedFolder);
            guard.Start();
        }

        private void Detach()
        {
            guard.Stop();
            if (attached == IntPtr.Zero) return;
            attached = IntPtr.Zero;
            if (app.Search.DialogHandle != IntPtr.Zero) app.Search.UndockDialog();
        }

        private void CancelNavigation()
        {
            if (navigation == null) return;
            navigation.Cancel();
            navigation.Dispose();
            navigation = null;
        }

        private void ResetTracking()
        {
            generation++;
            CancelNavigation();
            tracked = explorer = activating = IntPtr.Zero;
            tracker.Reset();
        }

        private void Stop()
        {
            for (int i = 0; i < hooks.Length; i++)
            {
                if (hooks[i] != IntPtr.Zero) W.UnhookWinEvent(hooks[i]);
                hooks[i] = IntPtr.Zero;
            }
            positionQueued = false;
            ResetTracking();
            Detach();
        }

        public void Dispose()
        {
            if (disposed) return;
            disposed = true;
            Stop();
            guard.Dispose();
        }
    }
}
