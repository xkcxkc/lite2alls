using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using Lite2alls.Core;
using W = Lite2alls.App.Win32Interop;

namespace Lite2alls.App
{
    internal static class FileDialogNavigator
    {
        private const uint SetText = 0x000C, GetText = 0x000D, GetTextLength = 0x000E, Command = 0x0111;
        private const uint MessageFlags = 0x23; // BLOCK | ABORTIFHUNG | ERRORONEXIT
        private static int busy;

        private delegate bool EnumProc(IntPtr window, IntPtr data);
        [DllImport("user32.dll")]
        private static extern bool EnumChildWindows(IntPtr parent, EnumProc callback, IntPtr data);
        [DllImport("user32.dll")]
        private static extern IntPtr GetDlgItem(IntPtr parent, int id);
        [DllImport("user32.dll")]
        private static extern int GetDlgCtrlID(IntPtr window);
        [DllImport("user32.dll")]
        private static extern bool IsWindow(IntPtr window);
        [DllImport("user32.dll")]
        private static extern bool IsWindowVisible(IntPtr window);
        [DllImport("user32.dll")]
        private static extern bool IsWindowEnabled(IntPtr window);
        [DllImport("user32.dll")]
        private static extern bool IsIconic(IntPtr window);

        [DllImport("user32.dll", EntryPoint = "SendMessageTimeoutW", ExactSpelling = true)]
        private static extern IntPtr Send(IntPtr window, uint message, IntPtr wParam, IntPtr lParam,
            uint flags, uint timeout, out IntPtr result);
        [DllImport("user32.dll", EntryPoint = "SendMessageTimeoutW", ExactSpelling = true, CharSet = CharSet.Unicode)]
        private static extern IntPtr Send(IntPtr window, uint message, IntPtr wParam, StringBuilder buffer,
            uint flags, uint timeout, out IntPtr result);
        [DllImport("user32.dll", EntryPoint = "SendMessageTimeoutW", ExactSpelling = true, CharSet = CharSet.Unicode)]
        private static extern IntPtr Send(IntPtr window, uint message, IntPtr wParam, string value,
            uint flags, uint timeout, out IntPtr result);

        internal static string ClassOf(IntPtr window)
        {
            var name = new StringBuilder(128);
            return W.GetClassName(window, name, name.Capacity) == 0 ? "" : name.ToString();
        }

        private static bool IsNameEdit(IntPtr dlg, IntPtr edit)
        {
            if (GetDlgCtrlID(edit) == 1152 && GetDlgItem(dlg, 1152) == edit) return true;
            IntPtr combo = W.GetParent(edit);
            if (ClassOf(combo) != "ComboBox") return false;
            if (GetDlgCtrlID(combo) == 1148) return true;
            IntPtr outer = W.GetParent(combo);
            return GetDlgCtrlID(outer) == 1148 && ClassOf(outer) == "ComboBoxEx32";
        }

        // 普通消息框、属性页、地址栏及搜索编辑框均不能作为导航目标。
        private static IntPtr FileNameEdit(IntPtr dlg)
        {
            if (dlg == IntPtr.Zero || !IsWindow(dlg) || !IsWindowVisible(dlg) || IsIconic(dlg) || !IsWindowEnabled(dlg) ||
                W.GetAncestor(dlg, 2) != dlg || ClassOf(dlg) != "#32770") return IntPtr.Zero;
            bool view = false, ambiguous = false;
            IntPtr edit = IntPtr.Zero;
            EnumChildWindows(dlg, delegate(IntPtr child, IntPtr unused)
            {
                string name = ClassOf(child);
                if ((name == "SHELLDLL_DefView" || name == "DUIViewWndClassName") && IsWindowVisible(child))
                    view = true;
                if (name == "Edit" && IsWindowVisible(child) && IsWindowEnabled(child) && IsNameEdit(dlg, child))
                {
                    if (edit != IntPtr.Zero) ambiguous = true;
                    edit = child;
                }
                return !ambiguous;
            }, IntPtr.Zero);
            return view && !ambiguous ? edit : IntPtr.Zero;
        }

        internal static bool IsFileDialog(IntPtr dlg)
        {
            return FileNameEdit(dlg) != IntPtr.Zero;
        }

        internal static bool IsAlive(IntPtr dlg)
        {
            return dlg != IntPtr.Zero && IsWindow(dlg) && IsWindowVisible(dlg);
        }

        // 空字符串是合法预填值，null 表示读取失败或读取期间文本发生变化。
        private static string ReadText(IntPtr window)
        {
            IntPtr length, count;
            if (Send(window, GetTextLength, IntPtr.Zero, IntPtr.Zero, MessageFlags, 120, out length) == IntPtr.Zero ||
                length.ToInt64() < 0 || length.ToInt64() > 32767) return null;
            var buffer = new StringBuilder(length.ToInt32() + 2);
            if (Send(window, GetText, (IntPtr)buffer.Capacity, buffer, MessageFlags, 120, out count) == IntPtr.Zero ||
                count != length || count.ToInt64() != buffer.Length) return null;
            return buffer.ToString();
        }

        private static bool WriteText(IntPtr edit, string value)
        {
            IntPtr result;
            return Send(edit, SetText, IntPtr.Zero, value, MessageFlags, 200, out result) != IntPtr.Zero &&
                result != IntPtr.Zero && ReadText(edit) == value;
        }

        private static bool AbsolutePath(string value)
        {
            return !String.IsNullOrWhiteSpace(value) &&
                ((value.Length >= 3 && Char.IsLetter(value[0]) && value[1] == ':' && value[2] == '\\') ||
                (value.StartsWith(@"\\", StringComparison.Ordinal) && !value.StartsWith(@"\\?\", StringComparison.Ordinal)
                 && !value.StartsWith(@"\\.\", StringComparison.Ordinal)));
        }

        // 仅读取地址栏。跨进程发送 CDM_GETFOLDERPATH 不能直接传入本进程的指针。
        private static string CurrentFolder(IntPtr dlg)
        {
            string path = null;
            EnumChildWindows(dlg, delegate(IntPtr child, IntPtr unused)
            {
                if (!IsWindowVisible(child)) return true;
                string name = ClassOf(child);
                if (name != "ToolbarWindow32" && name != "Edit") return true;
                for (IntPtr parent = W.GetParent(child); parent != dlg && parent != IntPtr.Zero; parent = W.GetParent(parent))
                {
                    string container = ClassOf(parent);
                    if (container != "Breadcrumb Parent" && container != "Address Band Root") continue;
                    string text = ReadText(child);
                    if (String.IsNullOrEmpty(text)) break;
                    int colon = text.IndexOfAny(new[] { ':', '：' });
                    if (colon > 1 && !AbsolutePath(text)) text = text.Substring(colon + 1).Trim();
                    if (AbsolutePath(text)) path = text;
                    break;
                }
                return path == null;
            }, IntPtr.Zero);
            return path;
        }

        internal static IntPtr ShellView(IntPtr dlg)
        {
            IntPtr view = IntPtr.Zero;
            EnumChildWindows(dlg, delegate(IntPtr child, IntPtr unused)
            {
                if (ClassOf(child) == "SHELLDLL_DefView" && IsWindowVisible(child)) view = child;
                return view == IntPtr.Zero;
            }, IntPtr.Zero);
            return view;
        }

        internal static Task<bool> Navigate(IntPtr dlg, string path, bool isFolder)
        {
            return NavigateCore(dlg, path, isFolder, false, CancellationToken.None);
        }

        internal static Task<bool> SwitchFolder(IntPtr dlg, string folder, CancellationToken cancellation)
        {
            return NavigateCore(dlg, folder, true, true, cancellation);
        }

        private static Task<bool> NavigateCore(IntPtr dlg, string path, bool isFolder, bool automatic, CancellationToken cancellation)
        {
            IntPtr edit = FileNameEdit(dlg);
            uint pid;
            uint thread = W.GetWindowThreadProcessId(dlg, out pid);
            if (thread == 0 || edit == IntPtr.Zero || W.GetForegroundWindow() != dlg ||
                Interlocked.CompareExchange(ref busy, 1, 0) != 0) return Task.FromResult(false);

            var elapsed = Stopwatch.StartNew();
            return Task.Run(async delegate
            {
                Func<bool> sameControl = delegate
                {
                    uint currentPid;
                    return IsWindow(dlg) && IsWindow(edit) && W.GetWindowThreadProcessId(dlg, out currentPid) == thread &&
                        currentPid == pid && W.GetAncestor(edit, 2) == dlg && ClassOf(dlg) == "#32770" &&
                        ClassOf(edit) == "Edit" && IsNameEdit(dlg, edit);
                };
                Func<bool> live = () => !cancellation.IsCancellationRequested && W.GetForegroundWindow() == dlg &&
                    sameControl() && FileNameEdit(dlg) == edit;
                string original = null, target = null;
                bool restore = false, sent = false;
                try
                {
                    if (!AbsolutePath(path) || !live()) return false;
                    original = ReadText(edit);
                    if (original == null) return false;
                    string full = Path.GetFullPath(path);
                    if (!isFolder && !File.Exists(full)) return false;
                    string folder = isFolder ? full : Path.GetDirectoryName(full);
                    if (!Directory.Exists(folder) || elapsed.ElapsedMilliseconds > 2000 || !live()) return false;
                    target = folder.TrimEnd('\\') + "\\";
                    string final = isFolder ? original : Path.GetFileName(full);
                    if (QuickSwitchTracker.SameFolder(CurrentFolder(dlg), folder))
                    {
                        if (isFolder) return !automatic && live();
                        return ReadText(edit) == original && live() && WriteText(edit, final);
                    }

                    IntPtr ok = GetDlgItem(dlg, 1);
                    IntPtr previousView = ShellView(dlg);
                    if (ClassOf(ok) != "Button" || !IsWindowEnabled(ok) || !IsWindowVisible(ok) ||
                        ReadText(edit) != original || !live()) return false;
                    restore = true;
                    if (!WriteText(edit, target)) return false;

                    // 唯一一次 IDOK 只允许对已回读、以反斜杠结尾的目录执行。填文件名后不再发送命令。
                    IntPtr ignored;
                    if (!live() || GetDlgItem(dlg, 1) != ok || !IsWindowEnabled(ok) ||
                        ReadText(edit) != target || cancellation.IsCancellationRequested || W.GetForegroundWindow() != dlg ||
                        Send(dlg, Command, (IntPtr)1, ok, MessageFlags, 500, out ignored) == IntPtr.Zero) return false;

                    sent = true;
                    await Task.Delay(200).ConfigureAwait(false);
                    if (!live()) return false;
                    string current = CurrentFolder(dlg);
                    string after = ReadText(edit);
                    if (after == null || (after != "" && after != target && after != original) || !live()) return false;
                    // 地址栏不提供物理路径时，至少应看到文件视图已重建或对话框主动清空目录文本。
                    IntPtr nextView = ShellView(dlg);
                    bool changed = current != null ? QuickSwitchTracker.SameFolder(current, folder) :
                        after == "" || (nextView != IntPtr.Zero && nextView != previousView);
                    if (!changed || ReadText(edit) != after || !live()) return false;
                    if (after != final && !WriteText(edit, final)) return false;
                    restore = false;
                    return true;
                }
                catch (Exception) { return false; }
                finally
                {
                    // 取消或失焦后只允许撤回临时目录，绝不向后台窗口提交命令或写入所选文件名。
                    try
                    {
                        if (restore && sameControl())
                        {
                            string text = ReadText(edit);
                            if ((text == target || (sent && text == "")) && text != original &&
                                sameControl() && ReadText(edit) == text) WriteText(edit, original);
                        }
                    }
                    finally { Interlocked.Exchange(ref busy, 0); }
                }
            });
        }
    }
}
