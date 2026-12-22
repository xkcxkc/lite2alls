using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using Lite2alls.Core;

namespace Lite2alls.App
{
    internal static class SearchRootResolver
    {
        [DllImport("shell32.dll", ExactSpelling = true)]
        private static extern int SHGetKnownFolderPath(ref Guid id, uint flags, IntPtr token, out IntPtr path);

        private static string Downloads()
        {
            // 下载目录可被用户迁移，优先读取系统记录。
            Guid id = new Guid("374DE290-123F-4565-9164-39C4925E467B");
            IntPtr path;
            int result = SHGetKnownFolderPath(ref id, 0, IntPtr.Zero, out path);
            try
            {
                if (result == 0) return Marshal.PtrToStringUni(path);
                string home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
                return string.IsNullOrEmpty(home) ? null : Path.Combine(home, "Downloads");
            }
            finally { Marshal.FreeCoTaskMem(path); }
        }

        internal static bool Within(string path, string root)
        {
            return path.StartsWith(root, StringComparison.OrdinalIgnoreCase) &&
                (path.Length == root.Length || root.EndsWith("\\", StringComparison.Ordinal) || path[root.Length] == '\\');
        }

        private static void Add(List<string> roots, string value)
        {
            if (string.IsNullOrWhiteSpace(value)) return;
            string path;
            try
            {
                path = Path.GetFullPath(Environment.ExpandEnvironmentVariables(value.Trim()));
                if (path.Length > Path.GetPathRoot(path).Length) path = path.TrimEnd('\\');
                if (!Directory.Exists(path)) return;
            }
            catch (ArgumentException) { return; }
            catch (NotSupportedException) { return; }
            catch (IOException) { return; }
            catch (System.Security.SecurityException) { return; }

            int position = roots.Count;
            for (int i = roots.Count - 1; i >= 0; i--)
            {
                if (Within(path, roots[i])) return;
                if (!Within(roots[i], path)) continue;
                roots.RemoveAt(i);
                position = i;
            }
            roots.Insert(position, path);
        }

        internal static List<string> PersonalFolders()
        {
            var roots = new List<string>();
            Add(roots, Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory));
            Add(roots, Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments));
            Add(roots, Downloads());
            Add(roots, Environment.GetFolderPath(Environment.SpecialFolder.MyPictures));
            Add(roots, Environment.GetFolderPath(Environment.SpecialFolder.MyVideos));
            Add(roots, Environment.GetFolderPath(Environment.SpecialFolder.MyMusic));
            foreach (string name in new[] { "OneDrive", "OneDriveConsumer", "OneDriveCommercial" })
                Add(roots, Environment.GetEnvironmentVariable(name));
            Add(roots, Environment.GetFolderPath(Environment.SpecialFolder.Programs));
            Add(roots, Environment.GetFolderPath(Environment.SpecialFolder.CommonPrograms));
            return roots;
        }

        internal static List<string> Resolve(SearchSettings settings)
        {
            if (settings.CustomRoots != null && settings.CustomRoots.Count != 0)
            {
                var custom = new List<string>();
                foreach (string path in settings.CustomRoots) Add(custom, path);
                // 自定义目录全部失效时也不能意外扩大扫描范围。
                return custom;
            }

            var roots = PersonalFolders();
            string system = Path.GetPathRoot(Environment.SystemDirectory);
            foreach (DriveInfo drive in DriveInfo.GetDrives())
            {
                try
                {
                    if (drive.DriveType == DriveType.Fixed && drive.IsReady &&
                        !string.Equals(drive.Name, system, StringComparison.OrdinalIgnoreCase))
                        Add(roots, drive.Name);
                }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
            // 先处理未被盘根合并的用户目录，再处理整盘。
            return roots.OrderBy(p => p == Path.GetPathRoot(p)).ToList();
        }
    }
}
