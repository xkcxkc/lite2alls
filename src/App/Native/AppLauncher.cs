using System;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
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
        private static readonly byte[] ShellLinkClsid =
        {
            0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00,
            0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46
        };

        private sealed class LaunchSpec
        {
            internal string File;
            internal string Arguments;
            internal string WorkingDirectory;
            internal bool UseLink;
            internal bool ForceElevate;
            internal bool CanDirectExe;
        }

        internal static bool HasLnkRunAsUser(string lnkPath)
        {
            if (string.IsNullOrWhiteSpace(lnkPath) || !File.Exists(lnkPath)) return false;
            try
            {
                byte[] header = new byte[24];
                using (var stream = new FileStream(lnkPath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
                {
                    if (stream.Read(header, 0, header.Length) < header.Length) return false;
                }
                if (BitConverter.ToInt32(header, 0) != 0x4C) return false;
                for (int i = 0; i < ShellLinkClsid.Length; i++)
                    if (header[4 + i] != ShellLinkClsid[i]) return false;
                uint flags = BitConverter.ToUInt32(header, 20);
                return (flags & 0x00002000u) != 0; // SLDF_RUNAS_USER
            }
            catch (Exception) { return false; }
        }

        private static LaunchSpec Resolve(AppEntry entry)
        {
            if (entry == null) throw new ArgumentNullException("entry");
            string link = LocalPath(entry.LnkPath);
            bool hasValidLink = !string.IsNullOrEmpty(link) && File.Exists(link) &&
                string.Equals(Path.GetExtension(link), ".lnk", StringComparison.OrdinalIgnoreCase);

            string rawTarget = (entry.TargetPath ?? "").Trim().Trim('"');
            // URL 中的百分号属于原始链接，不能按本地环境变量展开。
            Uri uri;
            bool web = Uri.TryCreate(rawTarget, UriKind.Absolute, out uri) && !uri.IsFile;
            string localTarget = web ? rawTarget : LocalPath(rawTarget);

            bool targetIsNormalExe = !web && !string.IsNullOrEmpty(localTarget) && File.Exists(localTarget) &&
                string.Equals(Path.GetExtension(localTarget), ".exe", StringComparison.OrdinalIgnoreCase) &&
                localTarget.IndexOf("\\Windows\\Installer\\", StringComparison.OrdinalIgnoreCase) < 0;
            bool linkRunAs = hasValidLink && HasLnkRunAsUser(link);
            // 仅对特殊/提权快捷方式保留走 .lnk，常规程序快捷方式优先直启目标 .exe。
            bool useLink = hasValidLink && (!targetIsNormalExe || linkRunAs || entry.RunAsAdmin);
            string file = useLink ? link : (web ? rawTarget : localTarget);
            if (string.IsNullOrWhiteSpace(file)) throw new IOException("找不到可启动的目标，请检查路径。");
            if (!web && Path.IsPathRooted(file) && !File.Exists(file) && !Directory.Exists(file))
                throw new FileNotFoundException("找不到目标文件或文件夹：" + file);

            string folder = LocalPath(entry.WorkingDirectory);
            if (!string.IsNullOrEmpty(folder) && !Directory.Exists(folder)) folder = null;
            if (!web && !useLink && string.IsNullOrEmpty(folder) && Path.IsPathRooted(file))
            {
                string dir = Path.GetDirectoryName(file);
                if (!string.IsNullOrEmpty(dir) && Directory.Exists(dir)) folder = dir;
            }

            return new LaunchSpec
            {
                File = file,
                Arguments = useLink ? null : entry.Arguments,
                WorkingDirectory = folder,
                UseLink = useLink,
                ForceElevate = entry.RunAsAdmin || linkRunAs,
                CanDirectExe = !useLink && !web && !entry.RunAsAdmin && targetIsNormalExe
            };
        }

        private static bool TryLaunchDirect(LaunchSpec spec, out LaunchResult result, out bool needsShell, out bool needsElevation)
        {
            needsShell = false;
            needsElevation = false;
            result = null;
            try
            {
                var info = new ProcessStartInfo
                {
                    FileName = spec.File,
                    Arguments = spec.Arguments ?? "",
                    WorkingDirectory = string.IsNullOrEmpty(spec.WorkingDirectory) ? "" : spec.WorkingDirectory,
                    UseShellExecute = false
                };
                using (Process proc = Process.Start(info))
                {
                    result = new LaunchResult { Ok = true };
                    return true;
                }
            }
            catch (Win32Exception ex)
            {
                if (ex.NativeErrorCode == 740) // ERROR_ELEVATION_REQUIRED
                {
                    needsShell = true;
                    needsElevation = true;
                    return false;
                }
                if (ex.NativeErrorCode == 1920 || ex.NativeErrorCode == 193 || ex.NativeErrorCode == 5)
                {
                    needsShell = true;
                    needsElevation = false;
                    return false;
                }
                result = new LaunchResult { ErrorMessage = ex.Message + " (错误码 " + ex.NativeErrorCode + ")" };
                return true;
            }
        }

        private static LaunchResult ExecuteShell(LaunchSpec spec, IntPtr ownerHwnd, bool elevate)
        {
            try
            {
                Win32Interop.AllowSetForegroundWindow(-1); // ASFW_ANY
                // 不再设置 SEE_MASK_FLAG_NO_UI，避免系统安全/SmartScreen/提权确认被静默中止为 1223。
                Win32Interop.SHELLEXECUTEINFO request = new Win32Interop.SHELLEXECUTEINFO
                {
                    cbSize = Marshal.SizeOf(typeof(Win32Interop.SHELLEXECUTEINFO)),
                    fMask = 0x00000100, // SEE_MASK_NOASYNC
                    hwnd = ownerHwnd,
                    lpVerb = elevate ? "runas" : null,
                    lpFile = spec.File,
                    lpParameters = spec.UseLink ? null : spec.Arguments,
                    lpDirectory = string.IsNullOrEmpty(spec.WorkingDirectory) ? null : spec.WorkingDirectory,
                    nShow = 1
                };
                if (!Win32Interop.ShellExecuteExW(ref request))
                {
                    int error = Marshal.GetLastWin32Error();
                    if (error == 1223)
                        return new LaunchResult { ErrorMessage = "已取消启动（权限确认被取消，或被系统安全/杀软策略拦截，错误码 1223）。" };
                    return new LaunchResult
                    {
                        ErrorMessage = error == 0 ? "Windows 无法启动该目标。" :
                            new Win32Exception(error).Message + " (错误码 " + error + ")"
                    };
                }
                return new LaunchResult { Ok = true };
            }
            catch (Exception ex)
            {
                return new LaunchResult { ErrorMessage = ex.Message };
            }
        }

        public static LaunchResult Launch(AppEntry entry)
        {
            try
            {
                LaunchSpec spec = Resolve(entry);
                bool elevate = spec.ForceElevate;
                if (spec.CanDirectExe)
                {
                    LaunchResult direct;
                    bool needsShell;
                    bool needsElevation;
                    if (TryLaunchDirect(spec, out direct, out needsShell, out needsElevation)) return direct;
                    if (needsElevation) elevate = true;
                }
                return ExecuteShell(spec, IntPtr.Zero, elevate);
            }
            catch (Exception ex)
            {
                return new LaunchResult { ErrorMessage = ex.Message };
            }
        }

        internal static Task<LaunchResult> LaunchAsync(AppEntry entry, IntPtr ownerHwnd, Action beforeShell, Action afterShell)
        {
            LaunchSpec spec;
            try { spec = Resolve(entry); }
            catch (Exception ex) { return Task.FromResult(new LaunchResult { ErrorMessage = ex.Message }); }

            bool elevate = spec.ForceElevate;
            if (spec.CanDirectExe)
            {
                LaunchResult direct;
                bool needsShell;
                bool needsElevation;
                if (TryLaunchDirect(spec, out direct, out needsShell, out needsElevation))
                    return Task.FromResult(direct);
                if (needsElevation) elevate = true;
            }
            return RunShellAsync(spec, ownerHwnd, elevate, beforeShell, afterShell);
        }

        private static async Task<LaunchResult> RunShellAsync(LaunchSpec spec, IntPtr ownerHwnd, bool elevate,
            Action beforeShell, Action afterShell)
        {
            if (beforeShell != null) beforeShell();
            try
            {
                var tcs = new TaskCompletionSource<LaunchResult>();
                var thread = new Thread((ThreadStart)delegate
                {
                    try { tcs.TrySetResult(ExecuteShell(spec, ownerHwnd, elevate)); }
                    catch (Exception ex) { tcs.TrySetResult(new LaunchResult { ErrorMessage = ex.Message }); }
                });
                thread.IsBackground = true;
                thread.SetApartmentState(ApartmentState.STA);
                thread.Start();
                return await tcs.Task;
            }
            finally
            {
                if (afterShell != null) afterShell();
            }
        }

        private static string LocalPath(string path)
        {
            return string.IsNullOrWhiteSpace(path) ? null :
                Environment.ExpandEnvironmentVariables(path.Trim().Trim('"'));
        }
    }

}
