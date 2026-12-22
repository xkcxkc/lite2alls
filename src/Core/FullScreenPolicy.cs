using System;

namespace Lite2alls.Core
{
    public static class FullScreenPolicy
    {
        private const uint WS_MAXIMIZE = 0x01000000u;
        private const uint WS_CAPTION = 0x00C00000u;
        private const uint WS_THICKFRAME = 0x00040000u;

        public static bool IsDesktopClass(string className)
        {
            return string.Equals(className, "Progman", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(className, "WorkerW", StringComparison.OrdinalIgnoreCase);
        }

        public static bool IsSystemIgnoredClass(string className)
        {
            switch (className)
            {
                case "Shell_TrayWnd":
                case "Shell_SecondaryTrayWnd":
                case "NotifyIconOverflowWindow":
                case "TopLevelWindowForOverflowXamlIsland":
                case "#32768":
                    return true;
                default:
                    return false;
            }
        }

        public static bool IsFullScreenWindow(string className, uint style,
            int left, int top, int right, int bottom, int monLeft, int monTop, int monRight, int monBottom,
            bool isShellOrDesktopHandle, bool ignoreFullScreen, bool allowedInFullScreen)
        {
            if (!ignoreFullScreen || isShellOrDesktopHandle || IsDesktopClass(className) || allowedInFullScreen)
                return false;
            if ((style & WS_MAXIMIZE) != 0 && (style & WS_CAPTION) == WS_CAPTION && (style & WS_THICKFRAME) != 0)
                return false;
            return left <= monLeft && top <= monTop && right >= monRight && bottom >= monBottom;
        }

        public static bool IsFullScreenWindow(string className, string processName, uint style,
            int left, int top, int right, int bottom, int monLeft, int monTop, int monRight, int monBottom,
            bool isShellOrDesktopHandle, GestureSettings settings)
        {
            return IsFullScreenWindow(className, style, left, top, right, bottom, monLeft, monTop, monRight, monBottom,
                isShellOrDesktopHandle, settings != null && settings.IgnoreFullScreen,
                settings != null && !settings.ShouldIgnoreFullScreen(processName));
        }
    }
}
