using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Forms;
using Lite2alls.Core;
using Timer = System.Windows.Forms.Timer;

namespace Lite2alls.App
{

    internal sealed class MouseHookService : IDisposable
    {
        private const int WM_MOUSEMOVE = 0x0200, WM_RBUTTONDOWN = 0x0204, WM_RBUTTONUP = 0x0205;
        private const int Arm = 0x8010, Click = 0x8011, Reset = 0x8012, Stop = 0x8013,
            Reinstall = 0x8014, Paint = 0x8020, Finish = 0x8021, Fault = 0x8022;

        // 两个仅接收消息的窗口分别属于钩子线程和主线程，消息不携带外部指针。
        private sealed class Mailbox : NativeWindow, IDisposable
        {
            private readonly Action<int> dispatch;

            internal Mailbox(Action<int> dispatch)
            {
                this.dispatch = dispatch;
                CreateHandle(new CreateParams { Parent = new IntPtr(-3) });
            }

            internal bool Post(int code)
            {
                IntPtr hwnd = Handle;
                return hwnd != IntPtr.Zero &&
                    Win32Interop.PostMessage(hwnd, (uint)code, IntPtr.Zero, IntPtr.Zero);
            }

            protected override void WndProc(ref Message m)
            {
                if (m.Msg >= Arm && m.Msg <= Fault) dispatch(m.Msg);
                else base.WndProc(ref m);
            }

            public void Dispose() { DestroyHandle(); }
        }

        // 配置由 UI 一次性发布，低级回调不访问可变规则列表。
        private sealed class Options
        {
            internal readonly bool Enabled, IgnoreFullScreen;
            internal readonly int ThresholdSquared, Timeout;
            internal readonly HashSet<string> Excluded;
            internal readonly HashSet<string> FullScreenAllowed;

            internal Options(GestureSettings settings)
            {
                Enabled = settings.Enabled;
                IgnoreFullScreen = settings.IgnoreFullScreen;
                Timeout = Math.Max(1, settings.TimeoutMs);
                ThresholdSquared = settings.StartDistance * settings.StartDistance;
                Excluded = new HashSet<string>(settings.ExcludeProcesses, StringComparer.OrdinalIgnoreCase);
                FullScreenAllowed = new HashSet<string>(settings.FullScreenAllowProcesses ?? new List<string>(),
                    StringComparer.OrdinalIgnoreCase);
            }
        }

        private sealed class Stroke
        {
            internal readonly ConcurrentQueue<Point> Pending = new ConcurrentQueue<Point>();
            internal readonly List<PointF> Path = new List<PointF>();
            internal IntPtr Window;
            internal IntPtr ForegroundAtStart;
            internal bool IsDesktop;
            internal int StartTime, Epoch;
            internal string App;
            internal Options Config;
            internal Point Origin, Last;
            internal volatile bool Drawing;
            internal bool TimedOut;

            // 轨迹时间无限制。极长轨迹按顺序降采样，保留首尾和最新细节。
            internal bool Drain()
            {
                Point point;
                bool changed = false;
                while (Pending.TryDequeue(out point))
                {
                    if (Path.Count >= 8192)
                    {
                        for (int i = 1; i < 4096; ++i) Path[i] = Path[2 * i];
                        Path.RemoveRange(4096, 4096);
                    }
                    Path.Add(point);
                    changed = true;
                }
                return changed;
            }
        }

        private readonly Lite2allsController app;
        private readonly int ownId;
        private readonly Mailbox ui;
        private readonly Timer frame = new Timer { Interval = 15 };
        private readonly Timer supervisor = new Timer { Interval = 30000 };
        private readonly TrailOverlayWindow trail = new TrailOverlayWindow();
        private readonly GestureHudWindow hud = new GestureHudWindow();
        private readonly ConcurrentQueue<Stroke> finished = new ConcurrentQueue<Stroke>();
        private readonly Queue<Stroke> clicks = new Queue<Stroke>();
        private readonly Win32Interop.LowLevelMouseProc mouseCallback;
        private readonly Win32Interop.ForegroundProc focusCallback;
        private readonly StringBuilder className = new StringBuilder(128);
        private readonly Dictionary<int, string> pidNames = new Dictionary<int, string>();
        private Thread thread;
        private volatile Mailbox input;
        private volatile Options options;
        private volatile bool paused, disposed;
        private volatile Stroke current;
        private volatile int epoch;
        private IntPtr hook, foreground;
        private int eventCount;
        private string processName;
        private bool suppressUp;
        private Timer hold;

        internal MouseHookService(Lite2allsController app)
        {
            this.app = app;
            using (var process = Process.GetCurrentProcess()) ownId = process.Id;
            mouseCallback = Hook;
            focusCallback = OnForeground;
            ui = new Mailbox(OnUI);
            frame.Tick += delegate { UpdateFrame(); };
            supervisor.Tick += delegate { if (thread == null || !thread.IsAlive) Recover(); };
            RefreshSettings();
        }

        public bool Paused
        {
            get { return paused; }
            set
            {
                if (paused == value) return;
                paused = value;
                RefreshSettings();
            }
        }

        public void RefreshSettings()
        {
            if (disposed) return;
            options = new Options(app.State.Gesture);
            Signal(Reset);
            HideOverlays();
        }

        public void Start()
        {
            if (disposed || (thread != null && thread.IsAlive)) return;
            thread = new Thread(Pump) { Name = "Lite2alls 鼠标手势", IsBackground = true };
            thread.SetApartmentState(ApartmentState.STA);
            thread.Start();
            supervisor.Start();
        }

        public void Recover()
        {
            if (disposed) return;
            HideOverlays();
            if (thread == null || !thread.IsAlive) Start();
            else Signal(Reinstall);
        }

        private void Signal(int code)
        {
            Mailbox target = input;
            if (target != null) target.Post(code);
        }

        private void Pump()
        {
            IntPtr events = IntPtr.Zero;
            try
            {
                using (var inbox = new Mailbox(OnInput))
                using (var watchdog = new Timer { Interval = 30000 })
                using (var poll = new Timer { Interval = 500 })
                using (hold = new Timer())
                {
                    input = inbox;
                    if (disposed) return;
                    hold.Tick += delegate { TimeoutStroke(); };
                    int observed = eventCount;
                    Point pointer = Cursor.Position;
                    watchdog.Tick += delegate {
                        pidNames.Clear();
                        processName = null;
                        // 系统静默撤销钩子后句柄仍可能非零。光标移动却无回调时才重装。
                        Point now = Cursor.Position;
                        if (hook == IntPtr.Zero || (eventCount == observed && now != pointer)) Install();
                        observed = eventCount;
                        pointer = now;
                    };
                    poll.Tick += delegate {
                        if (disposed) { Application.ExitThread(); return; }
                        RefreshForeground();
                        if (hook == IntPtr.Zero) Install();
                    };
                    events = Win32Interop.SetWinEventHook(3, 3, IntPtr.Zero, focusCallback, 0, 0, 0);
                    RefreshForeground();
                    Install();
                    poll.Start();
                    watchdog.Start();
                    Application.Run();
                }
            }
            catch (Exception ex)
            {
                if (!disposed) app.Report("手势线程异常：" + ex.Message);
            }
            finally
            {
                input = null;
                if (hook != IntPtr.Zero) Win32Interop.UnhookWindowsHookEx(hook);
                if (events != IntPtr.Zero) Win32Interop.UnhookWinEvent(events);
                hook = IntPtr.Zero;
                current = null;
                clicks.Clear();
                pidNames.Clear();
                processName = null;
                if (!disposed) ui.Post(Paint);
            }
        }

        private void Install()
        {
            IntPtr next = Win32Interop.SetWindowsHookEx(Win32Interop.WH_MOUSE_LL, mouseCallback, Win32Interop.GetModuleHandle(null), 0);
            if (next == IntPtr.Zero)
            {
                app.Report("鼠标钩子安装失败：" + new Win32Exception().Message);
                return;
            }
            IntPtr previous = hook;
            hook = next;
            if (previous != IntPtr.Zero) Win32Interop.UnhookWindowsHookEx(previous);
        }

        private void OnForeground(IntPtr registration, uint type, IntPtr window,
            int objectId, int childId, uint eventThread, uint timestamp)
        {
            if (disposed) return;
            // 即使在事件出队前焦点已经切回来，也不能执行切换前的手势。
            if (window != foreground)
            {
                epoch++;
                Cancel();
            }
            RefreshForeground();
        }

        private void RefreshForeground()
        {
            IntPtr target = Win32Interop.GetForegroundWindow();
            if (target == foreground && processName != null) return;
            if (target != foreground)
            {
                foreground = target;
                processName = null;
                epoch++;
                Cancel();
            }
            if (target == IntPtr.Zero) return;
            int pid;
            Win32Interop.GetWindowThreadProcessId(target, out pid);
            // 提前缓存常用的前台进程，按下时仍按鼠标命中的窗口取进程。
            processName = ResolveProcessName(pid);
        }

        private string ResolveProcessName(int pid)
        {
            if (pid <= 0) return "";
            string name;
            if (pidNames.TryGetValue(pid, out name)) return name;
            IntPtr process = Win32Interop.OpenProcess(0x1000, false, pid);
            if (process == IntPtr.Zero)
                name = Win32Interop.LookupProcessNameBySnapshot(pid);
            else
            {
                try
                {
                    var path = new StringBuilder(1024);
                    int length = path.Capacity;
                    if (!Win32Interop.QueryFullProcessImageName(process, 0, path, ref length)) return "";
                    string fullName = path.ToString();
                    name = fullName.Substring(fullName.LastIndexOf('\\') + 1);
                }
                finally { Win32Interop.CloseHandle(process); }
            }
            if (name.Length > 0)
            {
                if (pidNames.Count >= 128) pidNames.Clear();
                pidNames[pid] = name;
            }
            return name;
        }

        private bool PassThrough(Point point, Options config, out IntPtr targetWindow, out IntPtr fgAtStart,
            out string targetProcess, out bool isDesktop)
        {
            targetWindow = fgAtStart = IntPtr.Zero;
            targetProcess = "";
            isDesktop = false;
            if (paused || !config.Enabled || Win32Interop.GetAsyncKeyState(1) < 0) return true;
            IntPtr hit = Win32Interop.WindowFromPoint(point);
            IntPtr root = hit != IntPtr.Zero ? Win32Interop.GetAncestor(hit, 2) : IntPtr.Zero;
            if (root == IntPtr.Zero) return true;
            int pid;
            Win32Interop.GetWindowThreadProcessId(root, out pid);
            if (pid == 0 || pid == ownId) return true;
            if (Win32Interop.GetClassName(root, className, className.Capacity) == 0) return true;
            string cls = className.ToString();
            if (FullScreenPolicy.IsSystemIgnoredClass(cls)) return true;

            // 右键按下时前台事件可能还在队列中，直接记录此刻的焦点。
            IntPtr fg = Win32Interop.GetForegroundWindow();
            if (fg != foreground)
            {
                foreground = fg;
                processName = null;
            }
            string proc = ResolveProcessName(pid);
            if (proc.Length > 0 && config.Excluded.Contains(proc)) return true;
            bool isDesk = FullScreenPolicy.IsDesktopClass(cls) || root == Win32Interop.GetDesktopWindow() ||
                root == Win32Interop.GetShellWindow();
            bool allowedFs = proc.Length > 0 && config.FullScreenAllowed.Contains(proc);
            if (config.IgnoreFullScreen && !isDesk && !allowedFs)
            {
                Win32Interop.WindowBounds rect;
                bool hasBounds = Win32Interop.DwmGetWindowAttribute(root, Win32Interop.DWMWA_EXTENDED_FRAME_BOUNDS,
                    out rect, Marshal.SizeOf(typeof(Win32Interop.WindowBounds))) == 0 ||
                    Win32Interop.GetWindowRect(root, out rect);
                var info = new Win32Interop.MonitorData { Size = Marshal.SizeOf(typeof(Win32Interop.MonitorData)) };
                if (hasBounds && Win32Interop.GetMonitorInfo(Win32Interop.MonitorFromWindow(root, 2), ref info))
                {
                    uint style = unchecked((uint)Win32Interop.GetWindowLong(root, Win32Interop.GWL_STYLE));
                    if (FullScreenPolicy.IsFullScreenWindow(cls, style, rect.Left, rect.Top, rect.Right, rect.Bottom,
                        info.Bounds.Left, info.Bounds.Top, info.Bounds.Right, info.Bounds.Bottom,
                        isDesk, config.IgnoreFullScreen, allowedFs)) return true;
                }
            }
            targetWindow = root;
            fgAtStart = fg;
            targetProcess = proc;
            isDesktop = isDesk;
            return false;
        }

        private IntPtr Hook(int code, IntPtr message, IntPtr data)
        {
            int id = unchecked((int)message.ToInt64());
            eventCount++;
            if (!disposed && code >= 0 && (id == 0x201 || id == 0x204 || id == 0x207 ||
                id == 0x20B || id == 0x20A || id == 0x20E) && (Marshal.ReadInt32(data, 12) & 3) == 0)
                app.NotifySearchMouseActivity();
            if (!disposed && code >= 0 && (id == WM_RBUTTONDOWN || id == WM_RBUTTONUP ||
                (id == WM_MOUSEMOVE && current != null)) && (Marshal.ReadInt32(data, 12) & 3) == 0)
            {
                try
                {
                    Point p = new Point(Marshal.ReadInt32(data), Marshal.ReadInt32(data, 4));
                    if (Record(id, p, Marshal.ReadInt32(data, 16))) return new IntPtr(1);
                }
                catch (Exception)
                {
                    current = null;
                    suppressUp = false;
                    ui.Post(Fault);
                }
            }
            return Win32Interop.CallNextHookEx(hook, code, message, data);
        }

        // 回调仅判定按键去留并记录采样点，识别、绘制和动作均在返回之后执行。
        private bool Record(int id, Point p, int time)
        {
            Stroke stroke = current;
            if (id == WM_RBUTTONDOWN)
            {
                if (stroke != null) Cancel();
                suppressUp = false;
                Options config = options;
                IntPtr targetWindow, fgAtStart;
                string targetProcess;
                bool isDesktop;
                if (PassThrough(p, config, out targetWindow, out fgAtStart, out targetProcess, out isDesktop))
                    return false;
                current = new Stroke {
                    Window = targetWindow, ForegroundAtStart = fgAtStart, App = targetProcess, IsDesktop = isDesktop,
                    Epoch = epoch, Config = config,
                    Origin = p, Last = p, StartTime = time
                };
                if (input.Post(Arm)) return true;
                current = null;
                return false;
            }
            if (stroke == null)
            {
                if (id != WM_RBUTTONUP || !suppressUp) return false;
                suppressUp = false;
                return true;
            }
            if (!stroke.Drawing && unchecked((uint)(time - stroke.StartTime)) >= stroke.Config.Timeout)
                stroke.TimedOut = true;
            if (!stroke.TimedOut && p != stroke.Last)
            {
                double dx = p.X - stroke.Origin.X, dy = p.Y - stroke.Origin.Y;
                if (stroke.Drawing || dx * dx + dy * dy >= stroke.Config.ThresholdSquared)
                {
                    bool first = !stroke.Drawing;
                    if (first) stroke.Pending.Enqueue(stroke.Origin);
                    stroke.Last = p;
                    stroke.Pending.Enqueue(p);
                    if (first)
                    {
                        stroke.Drawing = true;
                        ui.Post(Paint);
                    }
                }
            }
            if (id != WM_RBUTTONUP) return false;

            current = null;
            if (stroke.Drawing)
            {
                finished.Enqueue(stroke);
                ui.Post(Finish);
            }
            else
            {
                clicks.Enqueue(stroke);
                input.Post(Click);
            }
            return true;
        }

        private void OnInput(int message)
        {
            switch (message)
            {
                case Arm: TimeoutStroke(); break;
                case Click:
                    while (clicks.Count > 0)
                    {
                        Stroke click = clicks.Dequeue();
                        if (click.ForegroundAtStart != Win32Interop.GetForegroundWindow() || click.Epoch != epoch) continue;
                        Win32Interop.mouse_event(8, 0, 0, 0, UIntPtr.Zero);
                        Win32Interop.mouse_event(16, 0, 0, 0, UIntPtr.Zero);
                    }
                    break;
                case Stop:
                    Cancel();
                    Application.ExitThread();
                    break;
                case Reset:
                    if (current != null && current.Config != options) Cancel();
                    break;
                case Reinstall:
                    Cancel();
                    epoch++;
                    RefreshForeground();
                    Install();
                    break;
            }
        }

        private void TimeoutStroke()
        {
            hold.Stop();
            Stroke stroke = current;
            if (stroke == null || stroke.Drawing) return;
            int elapsed = unchecked(Environment.TickCount - stroke.StartTime);
            if (!stroke.TimedOut && elapsed < stroke.Config.Timeout)
            {
                hold.Interval = stroke.Config.Timeout - Math.Max(0, elapsed);
                hold.Start();
                return;
            }
            if (stroke.ForegroundAtStart != Win32Interop.GetForegroundWindow()) { Cancel(); return; }
            // 长按只补发按下，真实抬起将沿系统原有路径自然放行。
            current = null;
            Win32Interop.mouse_event(8, 0, 0, 0, UIntPtr.Zero);
        }

        private void Cancel()
        {
            if (current == null) return;
            suppressUp = true;
            current = null;
            ui.Post(Paint);
        }

        private void OnUI(int message)
        {
            if (disposed) return;
            switch (message)
            {
                case Paint:
                    if (current == null) HideOverlays();
                    else { frame.Start(); UpdateFrame(); }
                    break;
                case Finish:
                    HideOverlays();
                    Stroke stroke;
                    while (finished.TryDequeue(out stroke))
                    {
                        try
                        {
                            if (!IsCurrentTarget(stroke)) continue;
                            stroke.Drain();
                            GestureRule rule = DtwRecognizer.Match(stroke.Path, stroke.App, app.State.Gesture);
                            if (rule != null && IsCurrentTarget(stroke)) Execute(rule, stroke);
                        }
                        catch (Exception ex) { app.Report("手势动作异常：" + ex.Message); }
                    }
                    if (!disposed && current != null) { frame.Start(); UpdateFrame(); }
                    break;
                case Fault:
                    HideOverlays();
                    app.Report("鼠标钩子异常，已放行输入。");
                    break;
            }
        }

        private bool IsCurrentTarget(Stroke stroke)
        {
            return !disposed && !paused && stroke.Config == options && options.Enabled &&
                stroke.Epoch == epoch && stroke.ForegroundAtStart == Win32Interop.GetForegroundWindow();
        }

        private void UpdateFrame()
        {
            Stroke stroke = current;
            if (stroke == null || !stroke.Drawing || !IsCurrentTarget(stroke))
            {
                HideOverlays();
                return;
            }
            try
            {
                if (!stroke.Drain()) return;
                GestureSettings settings = app.State.Gesture;
                GestureRule rule = DtwRecognizer.Match(stroke.Path, stroke.App, settings);
                if (stroke != current) return;
                bool trailPromoted = false;
                try { trailPromoted = trail.Render(stroke.Path, settings, rule != null); }
                catch (Exception ex) { trail.Hide(); app.Report("手势轨迹显示异常：" + ex); }
                try
                {
                    bool hudUpdated = hud.Render(rule, settings);
                    if (!hudUpdated && trailPromoted && hud.IsVisibleOverlay) hud.PromoteTopMost(false);
                }
                catch (Exception ex) { hud.Hide(); app.Report("手势提示显示异常：" + ex); }
            }
            catch (Exception ex)
            {
                HideOverlays();
                app.Report("手势显示异常：" + ex);
            }
        }

        private void HideOverlays()
        {
            frame.Stop();
            trail.Hide();
            hud.Hide();
        }

        private void Execute(GestureRule rule, Stroke stroke)
        {
            IntPtr searchHwnd = app.Search != null ? app.Search.NativeHandle : IntPtr.Zero;
            if (searchHwnd != IntPtr.Zero && stroke.ForegroundAtStart == searchHwnd &&
                rule.ActionType != GestureActionType.ToggleLauncher &&
                rule.ActionType != GestureActionType.ToggleQuickSearch &&
                rule.ActionType != GestureActionType.OpenSettings)
                return;
            switch (rule.ActionType)
            {
                case GestureActionType.ToggleLauncher: app.ToggleLauncher(); break;
                case GestureActionType.ToggleQuickSearch: app.ToggleQuickSearch(); break;
                case GestureActionType.OpenSettings: app.ShowLauncherView("gestures"); break;
                case GestureActionType.QuickPeekSelected: app.TriggerQuickPeekFromForeground(stroke.Window); break;
                case GestureActionType.LaunchApp:
                    string id = string.IsNullOrWhiteSpace(rule.AppEntryId) ? rule.ActionValue : rule.AppEntryId;
                    foreach (CategoryItem category in app.State.Launcher.Categories)
                    {
                        AppEntry item = category.Items.Find(entry => entry.Id == id);
                        if (item == null) continue;
                        LaunchFromGesture(item);
                        return;
                    }
                    app.Report("手势绑定的应用已不存在：" + rule.Name);
                    break;
                case GestureActionType.Shortcut:
                    uint message;
                    int wParam;
                    if (ShortcutParser.TryParseChromeMessage(rule.ActionValue, out message, out wParam))
                    {
                        if (message == 274 && wParam == 40022 &&
                            string.Equals(stroke.App, "chrome.exe", StringComparison.OrdinalIgnoreCase) &&
                            string.Equals(rule.App, stroke.App, StringComparison.OrdinalIgnoreCase))
                            Win32Interop.PostMessage(stroke.Window, message, new IntPtr(wParam), IntPtr.Zero);
                        return;
                    }
                    if (!ShortcutParser.ValidateAction(rule.ActionType, rule.ActionValue, rule.App)) return;
                    byte[] keys = ShortcutParser.KeysFor(rule.ActionValue);
                    var pressed = new List<byte>(keys.Length);
                    foreach (byte key in keys)
                        if (Win32Interop.GetAsyncKeyState(key) >= 0 && !pressed.Contains(key)) pressed.Add(key);
                    if (!IsCurrentTarget(stroke)) return;
                    if (!stroke.IsDesktop && stroke.Window != IntPtr.Zero && stroke.Window != Win32Interop.GetForegroundWindow())
                    {
                        Win32Interop.SetForegroundWindow(stroke.Window);
                        if (stroke.Window != Win32Interop.GetForegroundWindow()) return;
                    }
                    if (disposed || paused || stroke.Config != options || !options.Enabled) return;
                    int sent = 0;
                    try
                    {
                        for (; sent < pressed.Count; sent++)
                            Win32Interop.keybd_event(pressed[sent], 0, 0, UIntPtr.Zero);
                    }
                    finally
                    {
                        while (sent > 0) Win32Interop.keybd_event(pressed[--sent], 0, 2, UIntPtr.Zero);
                    }
                    break;
            }
        }

        private async void LaunchFromGesture(AppEntry item)
        {
            try
            {
                LaunchResult result = await app.LaunchAsync(item, null);
                if (!result.Ok) app.Report("手势启动失败：" + result.ErrorMessage);
            }
            catch (Exception ex) { app.Report("手势启动异常：" + ex.Message); }
        }

        public void Dispose()
        {
            if (disposed) return;
            disposed = true;
            Signal(Stop);
            supervisor.Dispose();
            if (thread != null && thread.IsAlive) thread.Join(1500);
            frame.Dispose();
            hud.Dispose();
            trail.Dispose();
            ui.Dispose();
        }
    }
}
