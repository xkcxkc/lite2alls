using System;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;
using Lite2alls.Core;
using W = Lite2alls.App.Win32Interop;

namespace Lite2alls.App
{
    internal sealed class KeyboardHookService : IDisposable
    {
        internal const int TriggerMessage = 0x8000 + 41;
        internal const int SearchTriggerMessage = 0x8000 + 42;
        internal const int ExplorerTypeMessage = 0x8000 + 43;
        [DllImport("user32.dll")]
        private static extern short GetKeyState(int vk);
        private readonly DoubleCtrlDetector detector = new DoubleCtrlDetector();
        private readonly System.Diagnostics.Stopwatch clock = System.Diagnostics.Stopwatch.StartNew();
        private readonly IntPtr searchHost;
        private volatile bool searchEnabled, explorerTypeToSearch;
        private volatile int interval;
        internal volatile bool Showing, Suppressed, InputFocused, AllowHorizontalArrows, AllowVerticalArrows;
        private volatile bool enabled, recording, navigation, stopped;
        private volatile HotkeySpec hotkey;
        private readonly IntPtr host;
        private readonly W.HookProc callback;
        private volatile Control pump;
        private IntPtr hook;
        private int lastToggle;

        internal KeyboardHookService(IntPtr hwnd, PeekSettings settings, IntPtr searchWindow, SearchSettings search)
        {
            host = hwnd;
            searchHost = searchWindow;
            callback = OnKey;
            Reload(settings);
            ReloadSearch(search);
            var thread = new Thread(Run) { IsBackground = true, Name = "RightPeek.Keyboard" };
            thread.SetApartmentState(ApartmentState.STA);
            thread.Start();
        }

        internal void Reload(PeekSettings settings)
        {
            HotkeySpec spec;
            string error;
            if (!HotkeySpec.TryParse(settings.TriggerHotkey, out spec, out error)) throw new ArgumentException(error);
            hotkey = spec;
            navigation = settings.EnableArrowNavigation;
            bool wasEnabled = enabled;
            enabled = settings.Enabled;
            if (wasEnabled != enabled) Queue(Reinstall);
        }

        internal void ReloadSearch(SearchSettings settings)
        {
            bool changed = searchEnabled != settings.Enabled;
            if (changed || interval != settings.DoubleCtrlIntervalMs) detector.Reset();
            interval = settings.DoubleCtrlIntervalMs;
            explorerTypeToSearch = settings.ExplorerTypeToSearch;
            searchEnabled = settings.Enabled;
            if (changed) Queue(Reinstall);
        }

        internal void NotifyMouseActivity() { if (searchEnabled) detector.OnMouseActivity(); }

        internal void PauseForHotkeyRecording(bool active)
        {
            recording = active;
            detector.Reset();
        }

        private void Run()
        {
            using (var control = new Control())
            using (var timer = new System.Windows.Forms.Timer { Interval = 30000 })
            {
                control.CreateControl();
                pump = control;
                if (stopped) return;
                try
                {
                    Reinstall();
                    timer.Tick += delegate { Reinstall(); };
                    timer.Start();
                    Application.Run();
                }
                finally
                {
                    if (hook != IntPtr.Zero) W.UnhookWindowsHookEx(hook);
                    pump = null;
                }
            }
        }

        private void Reinstall()
        {
            if ((!enabled && !searchEnabled) || stopped)
            {
                if (hook != IntPtr.Zero)
                {
                    W.UnhookWindowsHookEx(hook);
                    hook = IntPtr.Zero;
                }
                return;
            }
            IntPtr next = W.SetWindowsHookEx(W.WH_KEYBOARD_LL, callback, W.GetModuleHandle(null), 0);
            if (next == IntPtr.Zero) return;
            if (hook != IntPtr.Zero) W.UnhookWindowsHookEx(hook);
            hook = next;
        }

        private void Queue(Action work)
        {
            Control control = pump;
            try { if (control != null) control.BeginInvoke(work); }
            catch (InvalidOperationException) { }
        }

        internal void SystemChanged() { detector.Reset(); Queue(Reinstall); }

        private static bool Down(int key) { return W.GetAsyncKeyState(key) < 0; }

        private IntPtr OnKey(int code, IntPtr message, IntPtr data)
        {
            if (code >= 0 && !recording && !stopped && (Marshal.ReadInt32(data, 8) & 0x10) == 0)
            {
                bool down = message == (IntPtr)0x100 || message == (IntPtr)0x104;
                bool up = message == (IntPtr)0x101 || message == (IntPtr)0x105;
                int vk = Marshal.ReadInt32(data);
                bool ctrl = vk == 0x11 || vk == 0xA2 || vk == 0xA3;
                if (searchEnabled && (down || up) && detector.OnKey(vk, down, clock.ElapsedMilliseconds, interval))
                    W.PostMessage(searchHost, SearchTriggerMessage, IntPtr.Zero, W.GetForegroundWindow());
                if (searchEnabled && down && ctrl && (Down(16) || Down(18) || Down(91) || Down(92) ||
                    Down(1) || Down(2) || Down(4) || Down(5) || Down(6))) detector.OnMouseActivity();
                if (down && searchEnabled && explorerTypeToSearch &&
                    ((vk >= 0x41 && vk <= 0x5A) || (vk >= 0x30 && vk <= 0x39)) &&
                    !Down(17) && !Down(18) && !Down(91) && !Down(92))
                {
                    IntPtr explorer;
                    bool desktop;
                    if (ExplorerSelectionService.IsExplorerOrDesktopForeground(out explorer, out desktop) &&
                        ExplorerSelectionService.IsInFileListSafeToTrigger(explorer))
                    {
                        bool upper = Down(16) ^ ((GetKeyState(0x14) & 1) != 0);
                        int ch = vk >= 0x41 && !upper ? vk + 32 : vk;
                        if (W.PostMessage(searchHost, ExplorerTypeMessage, (IntPtr)ch, explorer)) return (IntPtr)1;
                    }
                }
                if (enabled && down && !ctrl && Dispatch(vk))
                    return (IntPtr)1;
            }
            return W.CallNextHookEx(hook, code, message, data);
        }

        private bool Dispatch(int vk)
        {
            HotkeySpec spec = hotkey;
            bool visible = Showing;
            IntPtr fg = W.GetForegroundWindow();
            bool peekForeground = visible && (fg == host || W.GetAncestor(fg, 3) == host);
            bool horizontal = peekForeground && navigation && AllowHorizontalArrows && (vk == 37 || vk == 39);
            bool vertical = peekForeground && navigation && AllowVerticalArrows && (vk == 38 || vk == 40);
            bool arrow = horizontal || vertical;
            if (peekForeground && (Suppressed || InputFocused)) return false;
            if (vk != spec.VirtualKey && !(peekForeground && vk == 27) && !arrow) return false;
            bool ctrl = Down(17), alt = Down(18), shift = Down(16), win = Down(91) || Down(92);
            bool match = spec.Matches(vk, ctrl, alt, shift, win);
            int command;
            if (peekForeground)
            {
                if (match || vk == 27) command = 0;
                else if (arrow && !ctrl && !alt && !shift && !win) command = vk;
                else return false;
            }
            else
            {
                bool desktop;
                if (!match || !ExplorerSelectionService.IsExplorerOrDesktopForeground(out fg, out desktop) ||
                    !ExplorerSelectionService.IsInFileListSafeToTrigger(fg)) return false;
                command = desktop ? 2 : 1;
            }
            // 消息队列隔离 UI 线程的 COM 等待和 BeginInvoke 内部锁。
            if (command < 3)
            {
                int now = Environment.TickCount;
                if (lastToggle != 0 && unchecked((uint)(now - lastToggle)) < 180) return true;
                lastToggle = now;
            }
            return W.PostMessage(host, TriggerMessage, (IntPtr)command, fg);
        }

        public void Dispose()
        {
            stopped = true;
            Queue(Application.ExitThread);
        }
    }
}
