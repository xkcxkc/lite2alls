using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Security.Principal;
using System.Text;

namespace Lite2alls.App
{
    internal static class Win32Interop
    {
        internal const uint INVALID_FILE_ATTRIBUTES = 0xFFFFFFFFu;
        internal const uint FILE_ATTRIBUTE_DIRECTORY = 0x00000010u;
        internal const uint FILE_ATTRIBUTE_OFFLINE = 0x00001000u;
        internal const uint FILE_ATTRIBUTE_RECALL_ON_OPEN = 0x00040000u;
        internal const uint FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS = 0x00400000u;
        internal const uint DRIVE_UNKNOWN = 0u;
        internal const uint DRIVE_NO_ROOT_DIR = 1u;
        internal const uint DRIVE_REMOTE = 4u;
        internal const uint DRIVE_CDROM = 5u;

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
        internal static extern uint GetFileAttributesW(string fileName);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
        internal static extern uint GetDriveTypeW(string rootPathName);

        internal const int WH_KEYBOARD_LL = 13;
        internal const int WH_MOUSE_LL = 14;
        internal const int GWL_STYLE = -16;
        internal const int DWMWA_EXTENDED_FRAME_BOUNDS = 9;
        internal const uint TH32CS_SNAPPROCESS = 0x00000002u;
        internal const uint WDA_EXCLUDEFROMCAPTURE = 0x11;
        internal const int ACCENT_ENABLE_ACRYLICBLURBEHIND = 4;
        internal const int SHIL_EXTRALARGE = 2, SHIL_JUMBO = 4;
        internal const int WM_GETMINMAXINFO = 0x0024;
        internal const int WM_SYSCOMMAND = 0x0112;
        internal const int WM_ENTERSIZEMOVE = 0x0231;
        internal const int WM_EXITSIZEMOVE = 0x0232;
        internal const int CS_DROPSHADOW = 0x00020000;
        internal const int SM_CXSMICON = 49;
        internal const int SM_CYSMICON = 50;

        internal delegate IntPtr HookProc(int code, IntPtr wParam, IntPtr lParam);
        internal delegate IntPtr LowLevelMouseProc(int code, IntPtr message, IntPtr data);
        internal delegate void ForegroundProc(IntPtr hook, uint type, IntPtr window,
            int objectId, int childId, uint eventThread, uint timestamp);

        [StructLayout(LayoutKind.Sequential)]
        internal struct POINT { public int X, Y; }

        [StructLayout(LayoutKind.Sequential)]
        internal struct RECT { public int Left, Top, Right, Bottom; }

        [StructLayout(LayoutKind.Sequential)]
        internal struct WindowBounds { internal int Left, Top, Right, Bottom; }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        internal struct PROCESSENTRY32W
        {
            internal uint dwSize, cntUsage, th32ProcessID;
            internal UIntPtr th32DefaultHeapID;
            internal uint th32ModuleID, cntThreads, th32ParentProcessID;
            internal int pcPriClassBase;
            internal uint dwFlags;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)]
            internal string szExeFile;
        }

        [StructLayout(LayoutKind.Sequential)]
        internal struct MINMAXINFO
        {
            public POINT ptReserved;
            public POINT ptMaxSize;
            public POINT ptMaxPosition;
            public POINT ptMinTrackSize;
            public POINT ptMaxTrackSize;
        }

        [StructLayout(LayoutKind.Sequential)]
        internal struct MonitorData
        {
            internal int Size;
            internal WindowBounds Bounds, Work;
            internal uint Flags;
        }

        [StructLayout(LayoutKind.Sequential)]
        internal struct GUITHREADINFO
        {
            public int cbSize;
            public uint flags;
            public IntPtr hwndActive, hwndFocus, hwndCapture, hwndMenuOwner, hwndMoveSize, hwndCaret;
            public RECT rcCaret;
        }

        [StructLayout(LayoutKind.Sequential)]
        internal struct Margins
        {
            public int Left, Right, Top, Bottom;
            internal Margins(int all) { Left = Right = Top = Bottom = all; }
        }

        [StructLayout(LayoutKind.Sequential)]
        internal struct Accent { public int State, Flags, Color, AnimationId; }

        [StructLayout(LayoutKind.Sequential)]
        internal struct Attribute
        {
            public int Key;
            public IntPtr Value;
            public int Size;
        }

        [StructLayout(LayoutKind.Sequential)]
        internal struct BitmapHeader
        {
            public int Size, Width, Height;
            public ushort Planes, Bits;
            public uint Compression, ImageSize;
            public int XPelsPerMeter, YPelsPerMeter;
            public uint ColorsUsed, ColorsImportant;
        }

        [StructLayout(LayoutKind.Sequential)]
        internal struct INPUT { public uint type; public InputUnion U; }

        [StructLayout(LayoutKind.Explicit)]
        internal struct InputUnion
        {
            [FieldOffset(0)] public KEYBDINPUT ki;
            [FieldOffset(0)] public MOUSEINPUT mi;
        }

        [StructLayout(LayoutKind.Sequential)]
        internal struct KEYBDINPUT
        {
            public ushort wVk, wScan;
            public uint dwFlags, time;
            public UIntPtr dwExtraInfo;
        }

        [StructLayout(LayoutKind.Sequential)]
        internal struct MOUSEINPUT
        {
            public int dx, dy;
            public uint mouseData, dwFlags, time;
            public UIntPtr dwExtraInfo;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        internal struct SHELLEXECUTEINFO
        {
            internal int cbSize, fMask;
            internal IntPtr hwnd;
            internal string lpVerb, lpFile, lpParameters, lpDirectory;
            internal int nShow;
            internal IntPtr hInstApp, lpIDList;
            internal string lpClass;
            internal IntPtr hkeyClass;
            internal uint dwHotKey;
            internal IntPtr hIconOrMonitor, hProcess;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        internal struct SHFILEINFO
        {
            internal IntPtr hIcon;
            internal int iIcon;
            internal uint attributes;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] internal string displayName;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 80)] internal string typeName;
        }

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        internal static extern IntPtr GetModuleHandle(string moduleName);
        [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        internal static extern IntPtr SetWindowsHookEx(int id, LowLevelMouseProc callback, IntPtr module, uint thread);
        [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        internal static extern IntPtr SetWindowsHookEx(int id, HookProc callback, IntPtr module, uint thread);
        [DllImport("user32.dll", SetLastError = true)]
        internal static extern bool UnhookWindowsHookEx(IntPtr hook);
        [DllImport("user32.dll")]
        internal static extern IntPtr CallNextHookEx(IntPtr hook, int code, IntPtr message, IntPtr data);
        [DllImport("user32.dll")]
        internal static extern IntPtr SetWinEventHook(uint min, uint max, IntPtr module, ForegroundProc callback,
            uint processId, uint thread, uint flags);
        [DllImport("user32.dll")]
        internal static extern bool UnhookWinEvent(IntPtr hook);
        [DllImport("user32.dll")]
        internal static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int processId);
        [DllImport("user32.dll", SetLastError = true)]
        internal static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint processId);
        [DllImport("user32.dll", SetLastError = true)]
        internal static extern bool GetGUIThreadInfo(uint threadId, ref GUITHREADINFO info);
        [DllImport("user32.dll")]
        internal static extern IntPtr GetParent(IntPtr hwnd);
        [DllImport("kernel32.dll")]
        internal static extern IntPtr OpenProcess(uint access, bool inherit, int processId);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
        internal static extern bool QueryFullProcessImageName(IntPtr process, uint flags, StringBuilder path, ref int length);
        [DllImport("kernel32.dll")]
        internal static extern bool CloseHandle(IntPtr handle);
        [DllImport("kernel32.dll", SetLastError = true)]
        internal static extern IntPtr CreateToolhelp32Snapshot(uint dwFlags, uint th32ProcessID);
        [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
        internal static extern bool Process32FirstW(IntPtr hSnapshot, ref PROCESSENTRY32W lppe);
        [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
        internal static extern bool Process32NextW(IntPtr hSnapshot, ref PROCESSENTRY32W lppe);

        internal static string LookupProcessNameBySnapshot(int pid)
        {
            if (pid <= 0) return "";
            IntPtr snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if (snapshot == new IntPtr(-1) || snapshot == IntPtr.Zero) return "";
            try
            {
                var entry = new PROCESSENTRY32W { dwSize = (uint)Marshal.SizeOf(typeof(PROCESSENTRY32W)) };
                if (!Process32FirstW(snapshot, ref entry)) return "";
                do
                {
                    if (entry.th32ProcessID == (uint)pid) return entry.szExeFile ?? "";
                } while (Process32NextW(snapshot, ref entry));
                return "";
            }
            finally { CloseHandle(snapshot); }
        }

        internal static bool IsCurrentProcessElevated()
        {
            using (WindowsIdentity identity = WindowsIdentity.GetCurrent())
                return new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator);
        }

        [DllImport("user32.dll")]
        internal static extern IntPtr GetDesktopWindow();
        [DllImport("user32.dll")]
        internal static extern IntPtr GetShellWindow();
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        internal static extern int GetWindowLong(IntPtr hwnd, int index);
        internal const int GWL_EXSTYLE = -20;
        internal const uint WS_EX_TOPMOST = 0x00000008u;
        internal const uint GW_HWNDPREV = 3u;
        [DllImport("user32.dll")]
        internal static extern bool IsWindowVisible(IntPtr hwnd);
        [DllImport("user32.dll")]
        internal static extern bool IsWindow(IntPtr hwnd);
        [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
        internal static extern IntPtr FindWindowExW(IntPtr parent, IntPtr after, string className, string windowTitle);
        [DllImport("user32.dll")]
        internal static extern IntPtr GetWindow(IntPtr hwnd, uint cmd);
        [DllImport("dwmapi.dll")]
        internal static extern int DwmGetWindowAttribute(IntPtr hwnd, int attribute, out WindowBounds rect, int cbAttribute);
        [DllImport("user32.dll")]
        internal static extern bool GetWindowRect(IntPtr window, out WindowBounds rect);
        [DllImport("user32.dll")]
        internal static extern IntPtr MonitorFromWindow(IntPtr window, uint flags);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        internal static extern bool GetMonitorInfo(IntPtr monitor, ref MonitorData info);
        [DllImport("user32.dll")]
        internal static extern IntPtr WindowFromPoint(Point point);
        [DllImport("user32.dll")]
        internal static extern IntPtr GetAncestor(IntPtr window, uint flags);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        internal static extern int GetClassName(IntPtr window, StringBuilder name, int capacity);
        [DllImport("user32.dll")]
        internal static extern short GetAsyncKeyState(int key);
        [DllImport("user32.dll")]
        internal static extern void mouse_event(uint flags, int x, int y, uint data, UIntPtr extra);
        [DllImport("user32.dll")]
        internal static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
        [DllImport("user32.dll", SetLastError = true)]
        internal static extern uint SendInput(uint count, [In] INPUT[] inputs, int size);

        [DllImport("user32.dll", SetLastError = true)]
        internal static extern bool UpdateLayeredWindow(IntPtr window, IntPtr dest, ref Point pos,
            ref Size size, IntPtr src, ref Point origin, int key, ref uint blend, uint flags);
        [DllImport("user32.dll", EntryPoint = "ShowWindow")]
        internal static extern bool ShowLayer(IntPtr window, int command);

        [DllImport("user32.dll", SetLastError = true)]
        internal static extern bool SetWindowDisplayAffinity(IntPtr hwnd, uint mode);
        [DllImport("user32.dll")]
        internal static extern bool SetWindowCompositionAttribute(IntPtr hwnd, ref Attribute data);
        [DllImport("user32.dll")]
        internal static extern IntPtr GetDC(IntPtr hwnd);
        [DllImport("user32.dll")]
        internal static extern int ReleaseDC(IntPtr hwnd, IntPtr dc);
        [DllImport("user32.dll")]
        internal static extern bool DestroyIcon(IntPtr icon);
        [DllImport("user32.dll")]
        internal static extern int GetSystemMetrics(int index);

        internal static Icon LoadAppWindowIcon()
        {
            try
            {
                return Icon.ExtractAssociatedIcon(System.Windows.Forms.Application.ExecutablePath);
            }
            catch (Exception) { return null; }
        }

        internal static Icon LoadTrayIcon()
        {
            try
            {
                var size = new Size(Math.Max(16, GetSystemMetrics(SM_CXSMICON)), Math.Max(16, GetSystemMetrics(SM_CYSMICON)));
                using (System.IO.Stream stream = typeof(Win32Interop).Assembly.GetManifestResourceStream("Lite2alls.TrayIcon.ico"))
                {
                    if (stream != null) return new Icon(stream, size);
                }
            }
            catch (Exception) { }
            return LoadAppWindowIcon();
        }
        [DllImport("user32.dll")]
        internal static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")]
        internal static extern bool PostMessage(IntPtr hwnd, uint message, IntPtr wParam, IntPtr lParam);
        [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        internal static extern bool PostMessage(IntPtr hwnd, int message, IntPtr wParam, IntPtr lParam);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        internal static extern IntPtr SendMessage(IntPtr hwnd, int message, IntPtr wParam, IntPtr lParam);
        [DllImport("user32.dll")]
        internal static extern bool ReleaseCapture();
        [DllImport("user32.dll")]
        internal static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int w, int h, uint flags);
        [DllImport("user32.dll")]
        internal static extern bool SetForegroundWindow(IntPtr hwnd);
        [DllImport("user32.dll")]
        internal static extern bool BringWindowToTop(IntPtr hwnd);
        [DllImport("user32.dll")]
        internal static extern IntPtr SetActiveWindow(IntPtr hwnd);
        [DllImport("user32.dll")]
        internal static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
        [DllImport("kernel32.dll")]
        internal static extern uint GetCurrentThreadId();
        [DllImport("user32.dll")]
        internal static extern bool AllowSetForegroundWindow(int processId);

        internal static void BringToFront(IntPtr hwnd, bool keepTopMost)
        {
            if (hwnd == IntPtr.Zero) return;
            IntPtr fg = GetForegroundWindow();
            uint fgPid;
            uint fgThread = fg != IntPtr.Zero ? GetWindowThreadProcessId(fg, out fgPid) : 0;
            uint myThread = GetCurrentThreadId();
            bool attached = false;
            if (fgThread != 0 && fgThread != myThread)
                attached = AttachThreadInput(fgThread, myThread, true);
            try
            {
                const uint SWP = 0x0002 | 0x0001 | 0x0040;
                SetWindowPos(hwnd, new IntPtr(-1), 0, 0, 0, 0, SWP);
                if (!keepTopMost) SetWindowPos(hwnd, new IntPtr(-2), 0, 0, 0, 0, SWP);
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
                SetActiveWindow(hwnd);
            }
            finally
            {
                if (attached) AttachThreadInput(fgThread, myThread, false);
            }
        }
        [DllImport("shlwapi.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
        internal static extern int StrCmpLogicalW(string psz1, string psz2);
        [DllImport("gdi32.dll")]
        internal static extern IntPtr CreateRoundRectRgn(int x1, int y1, int x2, int y2, int cx, int cy);
        [DllImport("user32.dll")]
        internal static extern int SetWindowRgn(IntPtr hwnd, IntPtr hrgn, bool redraw);
        [DllImport("gdi32.dll", SetLastError = true)]
        internal static extern IntPtr CreateCompatibleDC(IntPtr dc);
        [DllImport("gdi32.dll")]
        internal static extern bool DeleteDC(IntPtr dc);
        [DllImport("gdi32.dll")]
        internal static extern bool DeleteObject(IntPtr obj);
        [DllImport("gdi32.dll", SetLastError = true)]
        internal static extern IntPtr SelectObject(IntPtr dc, IntPtr obj);
        [DllImport("gdi32.dll", SetLastError = true)]
        internal static extern IntPtr CreateDIBSection(IntPtr dc, ref BitmapHeader info, uint usage,
            out IntPtr bits, IntPtr section, uint offset);
        [DllImport("gdi32.dll", SetLastError = true)]
        internal static extern bool BitBlt(IntPtr dc, int x, int y, int w, int h,
            IntPtr source, int sx, int sy, uint op);
        [DllImport("gdi32.dll")]
        internal static extern bool GdiFlush();
        [DllImport("wtsapi32.dll")]
        internal static extern bool WTSRegisterSessionNotification(IntPtr hwnd, uint flags);
        [DllImport("wtsapi32.dll")]
        internal static extern bool WTSUnRegisterSessionNotification(IntPtr hwnd);
        [DllImport("dwmapi.dll")]
        internal static extern int DwmExtendFrameIntoClientArea(IntPtr hwnd, ref Margins margins);
        [DllImport("dwmapi.dll")]
        internal static extern int DwmFlush();

        [DllImport("shell32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        internal static extern bool ShellExecuteExW(ref SHELLEXECUTEINFO info);
        [DllImport("shell32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
        internal static extern IntPtr SHGetFileInfoW(string path, uint attributes, out SHFILEINFO info,
            uint size, uint flags);
        [DllImport("shell32.dll", EntryPoint = "#727", ExactSpelling = true)]
        internal static extern int SHGetImageList(int size, ref Guid iid,
            [MarshalAs(UnmanagedType.Interface)] out IImageList list);

        [ComImport, Guid("00021401-0000-0000-C000-000000000046")]
        internal class ShellLink { }

        [ComImport, Guid("000214F9-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        internal interface IShellLinkW
        {
            void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder path, int count, IntPtr findData, uint flags);
            void GetIDList(out IntPtr pidl);
            void SetIDList(IntPtr pidl);
            void GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder description, int count);
            void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string description);
            void GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder path, int count);
            void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string path);
            void GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder arguments, int count);
            void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string arguments);
            void GetHotkey(out ushort key);
            void SetHotkey(ushort key);
            void GetShowCmd(out int show);
            void SetShowCmd(int show);
            void GetIconLocation([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder path, int count, out int index);
        }

        [ComImport, Guid("46EB5926-582E-4017-9FDF-E8998DAA0950"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        internal interface IImageList
        {
            void Add(IntPtr bitmap, IntPtr mask, out int index);
            void ReplaceIcon(int index, IntPtr icon, out int result);
            void SetOverlayImage(int index, int overlay);
            void Replace(int index, IntPtr bitmap, IntPtr mask);
            void AddMasked(IntPtr bitmap, uint color, out int index);
            void Draw(IntPtr parameters);
            void Remove(int index);
            [PreserveSig] int GetIcon(int index, uint flags, out IntPtr icon);
        }

        [DllImport("ole32.dll", ExactSpelling = true)]
        internal static extern int CoCreateInstance(ref Guid clsid, IntPtr outer, uint context, ref Guid iid,
            [MarshalAs(UnmanagedType.Interface)] out IPreviewHandler handler);
        [DllImport("ole32.dll", ExactSpelling = true)]
        internal static extern int CreateStreamOnHGlobal(IntPtr memory, bool deleteOnRelease, out IStream stream);

        [ComImport, Guid("8895B1C6-B41F-4C1C-A562-0D564250836F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        internal interface IPreviewHandler
        {
            void SetWindow(IntPtr hwnd, ref RECT rect);
            void SetRect(ref RECT rect);
            void DoPreview();
            void Unload();
            void SetFocus();
            void QueryFocus(out IntPtr hwnd);
            [PreserveSig] int TranslateAccelerator(IntPtr message);
        }

        [ComImport, Guid("B7D14566-0509-4CCE-A71F-0A554233BD9B"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        internal interface IInitializeWithFile
        {
            void Initialize([MarshalAs(UnmanagedType.LPWStr)] string path, uint mode);
        }

        [ComImport, Guid("B824B49D-22AC-4161-AC8A-9916E8FA3F7F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        internal interface IInitializeWithStream
        {
            void Initialize([MarshalAs(UnmanagedType.Interface)] IStream stream, uint mode);
        }

        [ComImport, Guid("196BF9A5-B346-4EF0-AA1E-5DCDB76768B1"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        internal interface IPreviewHandlerVisuals
        {
            void SetBackgroundColor(uint color);
            void SetFont(IntPtr font);
            void SetTextColor(uint color);
        }
    }
}
