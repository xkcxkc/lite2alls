using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Automation;
using System.Windows.Forms;
using W = Lite2alls.App.Win32Interop;

namespace Lite2alls.App
{
    internal sealed class ExplorerSelectionService
    {
        [ThreadStatic] private static StringBuilder classBuffer;
        private IntPtr list, owner;

        private static string ClassOf(IntPtr handle)
        {
            if (classBuffer == null) classBuffer = new StringBuilder(128);
            return W.GetClassName(handle, classBuffer, classBuffer.Capacity) > 0 ? classBuffer.ToString() : "";
        }

        public static bool IsExplorerOrDesktopForeground(out IntPtr hwnd, out bool isDesktop)
        {
            hwnd = W.GetForegroundWindow();
            string name = ClassOf(hwnd);
            isDesktop = name == "Progman" || name == "WorkerW";
            return isDesktop || name == "CabinetWClass" || name == "ExploreWClass";
        }

        private static bool IsInput(string name)
        {
            return name == "Edit" || name.StartsWith("RichEdit", StringComparison.OrdinalIgnoreCase) ||
                name.StartsWith("ComboBox", StringComparison.OrdinalIgnoreCase) ||
                name == "SearchEditBoxWrapperClass" || name == "SysTreeView32" || name == "Address Band Root" ||
                name == "UniversalSearchBand" || name == "TravelBand";
        }

        private static IntPtr FileList(IntPtr fg)
        {
            uint pid;
            uint thread = W.GetWindowThreadProcessId(fg, out pid);
            W.GUITHREADINFO info = new W.GUITHREADINFO();
            info.cbSize = Marshal.SizeOf(info);
            if (thread == 0 || !W.GetGUIThreadInfo(thread, ref info)) return IntPtr.Zero;
            IntPtr focus = info.hwndFocus;
            string name = ClassOf(focus);
            if (name != "DirectUIHWND" && name != "SysListView32") return IntPtr.Zero;
            bool view = false;
            IntPtr p = focus;
            for (int i = 0; i < 24 && p != IntPtr.Zero; i++)
            {
                if (p == fg) return view ? focus : IntPtr.Zero;
                name = ClassOf(p);
                if (IsInput(name)) break;
                if (name == "SHELLDLL_DefView") view = true;
                p = W.GetParent(p);
            }
            return IntPtr.Zero;
        }

        public static bool IsInFileListSafeToTrigger(IntPtr fgHwnd)
        {
            return FileList(fgHwnd) != IntPtr.Zero;
        }

        // 仅在工作线程执行，UIA 与 Shell 都可能跨进程等待。
        public bool ConfirmFocus(IntPtr fg)
        {
            try
            {
                IntPtr target = FileList(fg);
                if (target == IntPtr.Zero || W.GetForegroundWindow() != fg) return false;
                AutomationElement focused = AutomationElement.FocusedElement;
                if (focused == null) return false;
                AutomationElement.AutomationElementInformation info = focused.Current;
                if (info.ControlType == ControlType.Edit || info.ControlType == ControlType.ComboBox ||
                    info.ControlType == ControlType.Tree || info.ControlType == ControlType.TreeItem ||
                    info.IsPassword || IsInput(info.ClassName ?? "")) return false;
                owner = fg;
                list = target;
                return W.GetForegroundWindow() == fg && FileList(fg) == target;
            }
            catch (Exception) { return false; }
        }

        // FindWindowSW 在部分系统上无法经由动态 IDispatch 调用，按 IShellWindows 的槽位调用。
        [ComImport, Guid("85CB6900-4D95-11CF-960C-0080C7F4EE85"), InterfaceType(ComInterfaceType.InterfaceIsDual)]
        private interface IShellWindows
        {
            int Count();
            void Item();
            void NewEnum();
            void Register();
            void RegisterPending();
            void Revoke();
            void OnNavigate();
            void OnActivated();
            [return: MarshalAs(UnmanagedType.IDispatch)]
            object FindWindowSW(ref object location, ref object root, int type, out int hwnd, int options);
        }

        private static void Release(object value)
        {
            if (value != null && Marshal.IsComObject(value)) Marshal.ReleaseComObject(value);
        }

        private static string Selected(object window)
        {
            object document = null, items = null, item = null;
            try
            {
                document = ((dynamic)window).Document;
                items = ((dynamic)document).SelectedItems();
                if ((int)((dynamic)items).Count == 0) return null;
                item = ((dynamic)items).Item(0);
                string path = (string)((dynamic)item).Path;
                return File.Exists(path) || Directory.Exists(path) ? path : null;
            }
            finally { Release(item); Release(items); Release(document); }
        }

        public string GetSelectedPath(IntPtr explorerHwnd, bool isDesktop)
        {
            object shell = null, windows = null;
            try
            {
                shell = Activator.CreateInstance(Type.GetTypeFromProgID("Shell.Application", true));
                windows = ((dynamic)shell).Windows();
                if (isDesktop)
                {
                    object location = 0, root = null;
                    int hwnd;
                    object desktop = ((IShellWindows)windows).FindWindowSW(ref location, ref root, 8, out hwnd, 1);
                    try { return desktop == null ? null : Selected(desktop); }
                    finally { Release(desktop); }
                }
                int count = (int)((dynamic)windows).Count;
                for (int i = 0; i < count; i++)
                {
                    object window = null;
                    try
                    {
                        window = ((dynamic)windows).Item(i);
                        if (window != null && (long)((dynamic)window).HWND == explorerHwnd.ToInt64())
                            return Selected(window);
                    }
                    catch (COMException) { }
                    finally { Release(window); }
                }
            }
            catch (Exception) { return null; }
            finally { Release(windows); Release(shell); }
            return null;
        }

        public string StepExplorerSelection(IntPtr explorerHwnd, Keys arrowKey)
        {
            if (arrowKey < Keys.Left || arrowKey > Keys.Down || owner != explorerHwnd ||
                list == IntPtr.Zero || W.GetAncestor(list, 2) != owner) return null;
            string name = ClassOf(owner);
            bool desktop = name == "Progman" || name == "WorkerW";
            if (!desktop && name != "CabinetWClass" && name != "ExploreWClass") return null;
            string before = GetSelectedPath(owner, desktop);
            int[] scans = { 0x4B, 0x48, 0x4D, 0x50 };
            int flags = 0x01000001 | (scans[(int)arrowKey - (int)Keys.Left] << 16);
            IntPtr vk = (IntPtr)(int)arrowKey;
            if (before == null || !W.PostMessage(list, 0x100, vk, (IntPtr)flags) ||
                !W.PostMessage(list, 0x101, vk, new IntPtr((uint)flags | 0xC0000000L))) return null;
            for (int i = 0; i < 6; i++)
            {
                Thread.Sleep(22);
                string next = GetSelectedPath(owner, desktop);
                if (next != null && next != before) return next;
            }
            return null;
        }
    }
}
