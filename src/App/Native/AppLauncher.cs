using System;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using Lite2alls.Core;

namespace Lite2alls.App
{
    public sealed class LaunchResult
    {
        public bool Ok { get; internal set; }
        public string ErrorMessage { get; internal set; }
    }

    public static class AppLauncher
    {
        public static LaunchResult Launch(AppEntry entry)
        {
            try
            {
                if (entry == null) throw new ArgumentNullException("entry");
                string link = LocalPath(entry.LnkPath);
                bool useLink = !string.IsNullOrEmpty(link) && File.Exists(link) &&
                    string.Equals(Path.GetExtension(link), ".lnk", StringComparison.OrdinalIgnoreCase);
                string file = useLink ? link : (entry.TargetPath ?? "").Trim().Trim('"');
                if (string.IsNullOrWhiteSpace(file)) throw new IOException("找不到可启动的目标，请检查路径。");

                // URL 中的百分号属于原始链接，不能按本地环境变量展开。
                Uri uri;
                bool web = Uri.TryCreate(file, UriKind.Absolute, out uri) && !uri.IsFile;
                if (!web && !useLink) file = LocalPath(file);
                string folder = LocalPath(entry.WorkingDirectory);
                if (!web && !useLink && string.IsNullOrEmpty(folder) && Path.IsPathRooted(file))
                    folder = Path.GetDirectoryName(file);

                // 使用原快捷方式可保留 Shell 特殊目标，且不重复拼接链接中已有的参数。
                Win32Interop.SHELLEXECUTEINFO request = new Win32Interop.SHELLEXECUTEINFO
                {
                    cbSize = Marshal.SizeOf(typeof(Win32Interop.SHELLEXECUTEINFO)),
                    fMask = 0x00000400 | 0x00000100, // SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC
                    lpVerb = entry.RunAsAdmin ? "runas" : "open",
                    lpFile = file,
                    lpParameters = useLink ? null : entry.Arguments,
                    lpDirectory = string.IsNullOrEmpty(folder) ? null : folder,
                    nShow = 1
                };
                if (!Win32Interop.ShellExecuteExW(ref request))
                {
                    int error = Marshal.GetLastWin32Error();
                    return new LaunchResult { ErrorMessage = error == 1223 ? "已取消启动。" :
                        (error == 0 ? "Windows 无法启动该目标。" : new Win32Exception(error).Message) };
                }
                return new LaunchResult { Ok = true };
            }
            catch (Exception ex)
            {
                return new LaunchResult { ErrorMessage = ex.Message };
            }
        }

        private static string LocalPath(string path)
        {
            return string.IsNullOrWhiteSpace(path) ? null :
                Environment.ExpandEnvironmentVariables(path.Trim().Trim('"'));
        }
    }

}
