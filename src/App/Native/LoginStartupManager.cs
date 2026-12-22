using System;
using System.IO;
using Microsoft.Win32;
using Lite2alls.Core;

namespace Lite2alls.App
{
    public sealed class StartupStatus
    {
        public bool Registered { get; internal set; }
        public bool DisabledByWindows { get; internal set; }
        public bool Enabled { get { return Registered && !DisabledByWindows; } }
        public bool RightInk { get; internal set; }
        public bool MouseInc { get; internal set; }
        public bool GeekDesk { get; internal set; }
        public bool RightDesk { get; internal set; }
        public bool RightPeek { get; internal set; }
        public string ErrorMessage { get; internal set; }
    }

    public static class LoginStartupManager
    {
        private const string CurrentVersion = @"Software\Microsoft\Windows\CurrentVersion\";
        private const string Run = CurrentVersion + "Run";
        private const string Approval = CurrentVersion + @"Explorer\StartupApproved\";
        private const string Name = "Lite2alls";
        private const string MouseLink = "MouseInc.exe.lnk";

        private static string Command
        {
            get { return "\"" + System.Windows.Forms.Application.ExecutablePath + "\" --background"; }
        }

        private static bool Blocked(RegistryKey root, string group, string name)
        {
            using (RegistryKey key = root.OpenSubKey(Approval + group))
            {
                byte[] state = key == null ? null : key.GetValue(name) as byte[];
                return state != null && state.Length > 0 && (state[0] == 3 || state[0] == 7);
            }
        }

        private static bool Matches(RegistryKey key)
        {
            return key != null && string.Equals(key.GetValue(Name) as string, Command,
                StringComparison.OrdinalIgnoreCase);
        }

        private static bool HasRunItem(RegistryKey root, string name)
        {
            using (RegistryKey key = root.OpenSubKey(Run))
            {
                if (key == null) return false;
                foreach (string valueName in key.GetValueNames())
                {
                    string command = key.GetValue(valueName) as string;
                    if (string.IsNullOrWhiteSpace(command)) continue;
                    if ((string.Equals(valueName, name, StringComparison.OrdinalIgnoreCase) ||
                        command.IndexOf("\\" + name + ".exe", StringComparison.OrdinalIgnoreCase) >= 0) &&
                        !Blocked(root, "Run", valueName)) return true;
                }
                return false;
            }
        }

        private static string StartupFile(bool shared, string file)
        {
            string folder = Environment.GetFolderPath(shared ? Environment.SpecialFolder.CommonStartup :
                Environment.SpecialFolder.Startup);
            return string.IsNullOrEmpty(folder) ? null : Path.Combine(folder, file);
        }

        private static bool ActiveShortcut(bool shared, string file)
        {
            return File.Exists(StartupFile(shared, file)) &&
                !Blocked(Registry.CurrentUser, "StartupFolder", file) &&
                (!shared || !Blocked(Registry.LocalMachine, "StartupFolder", file));
        }

        public static StartupStatus GetStatus()
        {
            StartupStatus status = new StartupStatus();
            try
            {
                status.DisabledByWindows = Blocked(Registry.CurrentUser, "Run", Name);
                using (RegistryKey key = Registry.CurrentUser.OpenSubKey(Run))
                    status.Registered = Matches(key);
                status.RightInk = HasRunItem(Registry.CurrentUser, "RightInk");
                status.RightDesk = HasRunItem(Registry.CurrentUser, "RightDesk");
                status.RightPeek = HasRunItem(Registry.CurrentUser, "RightPeek");
                status.MouseInc = ActiveShortcut(true, MouseLink);
                status.GeekDesk = HasRunItem(Registry.CurrentUser, "GeekDesk") ||
                    HasRunItem(Registry.LocalMachine, "GeekDesk") ||
                    ActiveShortcut(false, "GeekDesk.lnk") || ActiveShortcut(false, "GeekDesk.exe.lnk") ||
                    ActiveShortcut(true, "GeekDesk.lnk") || ActiveShortcut(true, "GeekDesk.exe.lnk");
            }
            catch (Exception ex)
            {
                status.ErrorMessage = ex.Message;
            }
            return status;
        }

        public static StartupStatus SetEnabled(bool enabled)
        {
            if (enabled)
            {
                if (Command.Length > 260) throw new IOException("程序路径过长，请将 Lite2alls 移到更短的路径后重试。");
                using (RegistryKey key = Registry.CurrentUser.CreateSubKey(Run))
                    key.SetValue(Name, Command, RegistryValueKind.String);
            }
            else
            {
                using (RegistryKey key = Registry.CurrentUser.OpenSubKey(Run, true))
                    if (Matches(key)) key.DeleteValue(Name, false);
            }
            StartupStatus status = GetStatus();
            if (status.Registered != enabled) throw new IOException(status.ErrorMessage ?? "启动项未保存。");
            return status;
        }

        public static string MigrateLegacyStartup()
        {
            StartupStatus status = GetStatus();
            if (status.ErrorMessage != null) throw new IOException(status.ErrorMessage);
            if (!status.MouseInc) return null;
            if (!status.Enabled) throw new InvalidOperationException("请先启用 Lite2alls 登录启动。");

            string path = StartupFile(true, MouseLink);
            string directory = new AppPaths().BackupsDir;
            Directory.CreateDirectory(directory);
            string backup = Path.Combine(directory, "MouseInc-" + DateTime.Now.ToString("yyyyMMdd-HHmmss") +
                "-" + Guid.NewGuid().ToString("N").Substring(0, 8) + ".lnk");
            string target = ShellIconExtractor.ReadShortcut(path).TargetPath;
            if (!string.Equals(Path.GetFileName(target), "MouseInc.exe", StringComparison.OrdinalIgnoreCase))
                throw new IOException("公共快捷方式的目标与 MouseInc.exe 不匹配，已保留原文件。");
            File.Move(path, backup);
            if (!File.Exists(backup) || File.Exists(path))
                throw new IOException("请核查公共启动目录与备份文件 " + backup);
            return backup;
        }
    }
}
