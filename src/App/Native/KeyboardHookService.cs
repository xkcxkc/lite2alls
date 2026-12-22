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
        internal volatile bool Showing, Suppressed, InputFocused, AllowHorizontalArrows, AllowVerticalArrows;
        private volatile bool enabled, recording, navigation, stopped;
        private volatile HotkeySpec hotkey;
        private readonly IntPtr host;
        private readonly W.HookProc callback;
        private volatile Control pump;
        private IntPtr hook;
        private int lastToggle;

        internal KeyboardHookService(IntPtr hwnd, PeekSettings settings)
        {
            host = hwnd;
            callback = OnKey;
            Reload(settings);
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

        internal void PauseForHotkeyRecording(bool active) { recording = active; }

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
            if (!enabled || stopped)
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

        internal void SystemChanged() { Queue(Reinstall); }

        private static bool Down(int key) { return W.GetAsyncKeyState(key) < 0; }

        private IntPtr OnKey(int code, IntPtr message, IntPtr data)
        {
            if (code >= 0 && enabled && !recording && !stopped &&
                (message == (IntPtr)0x100 || message == (IntPtr)0x104) &&
                (Marshal.ReadInt32(data, 8) & 0x10) == 0 && Dispatch(Marshal.ReadInt32(data)))
                return (IntPtr)1;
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
