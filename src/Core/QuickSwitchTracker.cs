using System;

namespace Lite2alls.Core
{
    public enum QuickSwitchWindow { FileDialog, Explorer, SearchBar, TaskbarOrSwitcher, Other }

    public sealed class QuickSwitchRequest
    {
        public IntPtr Dialog { get; private set; }
        public string Path { get; private set; }

        internal QuickSwitchRequest(IntPtr dialog, string path)
        {
            Dialog = dialog;
            Path = path;
        }
    }

    // 由前台事件串行驱动。时间由调用方提供，避免系统时钟调整干扰。
    public sealed class QuickSwitchTracker
    {
        private IntPtr dialog;
        private string initialPath, explorerPath;
        private long started;

        public void Reset()
        {
            dialog = IntPtr.Zero;
            initialPath = explorerPath = null;
            started = 0;
        }

        internal static bool SameFolder(string a, string b)
        {
            return !String.IsNullOrWhiteSpace(a) && !String.IsNullOrWhiteSpace(b) &&
                String.Equals(a.Replace('/', '\\').TrimEnd('\\'), b.Replace('/', '\\').TrimEnd('\\'),
                    StringComparison.OrdinalIgnoreCase);
        }

        public QuickSwitchRequest Observe(QuickSwitchWindow kind, IntPtr hwnd, string path, long nowMs)
        {
            if (nowMs < started || nowMs - started > 15000) Reset();
            switch (kind)
            {
                case QuickSwitchWindow.SearchBar:
                case QuickSwitchWindow.TaskbarOrSwitcher:
                    break;
                case QuickSwitchWindow.FileDialog:
                    if (hwnd == IntPtr.Zero) { Reset(); break; }
                    if (hwnd == dialog && explorerPath != null)
                    {
                        string target = explorerPath;
                        string current = String.IsNullOrWhiteSpace(path) ? initialPath : path;
                        Reset();
                        if (!SameFolder(current, target)) return new QuickSwitchRequest(hwnd, target);
                        break;
                    }
                    dialog = hwnd;
                    initialPath = path;
                    explorerPath = null;
                    started = nowMs;
                    break;
                case QuickSwitchWindow.Explorer:
                    if (dialog != IntPtr.Zero && hwnd != IntPtr.Zero && !String.IsNullOrWhiteSpace(path))
                        explorerPath = path;
                    else Reset();
                    break;
                default:
                    Reset();
                    break;
            }
            return null;
        }
    }
}
