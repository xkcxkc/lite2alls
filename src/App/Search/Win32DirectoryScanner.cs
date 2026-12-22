using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using Lite2alls.Core;

namespace Lite2alls.App
{
    internal static class Win32DirectoryScanner
    {
        private const int FindExInfoBasic = 1, FindFirstExLargeFetch = 2;
        private const uint SymbolicLink = 0xA000000C, MountPoint = 0xA0000003;
        private static readonly IntPtr InvalidHandle = new IntPtr(-1);

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct FindData
        {
            public FileAttributes Attributes;
            public uint CreationLow, CreationHigh, AccessLow, AccessHigh, WriteLow, WriteHigh;
            public uint SizeHigh, SizeLow, dwReserved0, dwReserved1;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string Name;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 14)] public string AlternateName;

            public bool Directory { get { return (Attributes & FileAttributes.Directory) != 0; } }
            public DateTime ModifiedUtc
            {
                get
                {
                    long ticks = ((long)WriteHigh << 32) | WriteLow;
                    return ticks < 0 || ticks > 2650467743999999999L ? DateTime.MinValue : DateTime.FromFileTimeUtc(ticks);
                }
            }
        }

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
        private static extern IntPtr FindFirstFileExW(string pattern, int level, out FindData data,
            int search, IntPtr filter, int flags);

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
        private static extern bool FindNextFileW(IntPtr handle, out FindData data);

        [DllImport("kernel32.dll", ExactSpelling = true)]
        private static extern bool FindClose(IntPtr handle);

        private static IntPtr First(string pattern, out FindData data)
        {
            IntPtr handle = FindFirstFileExW(pattern, FindExInfoBasic, out data, 0, IntPtr.Zero, FindFirstExLargeFetch);
            // 部分网络文件系统不支持批量枚举。
            if (handle == InvalidHandle && Marshal.GetLastWin32Error() == 87)
                handle = FindFirstFileExW(pattern, FindExInfoBasic, out data, 0, IntPtr.Zero, 0);
            return handle;
        }

        private static bool Include(FindData data, SearchSettings settings)
        {
            if (data.Name == "." || data.Name == "..") return false;
            if (!settings.ShowHidden && (data.Attributes & FileAttributes.Hidden) != 0) return false;
            // 云文件占位符同样带重解析标记。只跳过符号链接和目录联接，保留 0x9000xxxx。
            if ((data.Attributes & FileAttributes.ReparsePoint) != 0 &&
                (data.dwReserved0 == SymbolicLink || data.dwReserved0 == MountPoint)) return false;
            return !data.Directory || !settings.IsExcludedDirectory(data.Name);
        }

        private static bool TryRead(string path, SearchSettings settings, out FindData data)
        {
            if (string.Equals(path, Path.GetPathRoot(path), StringComparison.OrdinalIgnoreCase))
            {
                data = new FindData { Attributes = FileAttributes.Directory };
                return true;
            }
            IntPtr handle = First(path, out data);
            if (handle == InvalidHandle) return false;
            try { return Include(data, settings); }
            finally { FindClose(handle); }
        }

        internal static bool CanScanRoot(string path, SearchSettings settings)
        {
            FindData data;
            return TryRead(path, settings, out data) && data.Directory;
        }

        internal static List<LocalDirEntry> ListDirectEntries(string directory, bool showHidden)
        {
            var items = new List<LocalDirEntry>();
            if (string.IsNullOrWhiteSpace(directory)) return items;
            string root;
            try { root = Path.GetFullPath(directory); }
            catch (Exception) { return items; }
            if (!Directory.Exists(root)) return items;
            FindData data;
            IntPtr handle = First(Path.Combine(root, "*"), out data);
            if (handle == InvalidHandle) return items;
            try
            {
                do
                {
                    if (data.Name == "." || data.Name == "..") continue;
                    if (!showHidden && (data.Attributes & FileAttributes.Hidden) != 0) continue;
                    items.Add(new LocalDirEntry {
                        Name = data.Name,
                        FullPath = Path.Combine(root, data.Name),
                        IsDirectory = data.Directory,
                        ModifiedUtc = data.ModifiedUtc
                    });
                }
                while (FindNextFileW(handle, out data));
            }
            finally { FindClose(handle); }
            return items;
        }

        internal static CompactFileIndex Scan(IEnumerable<string> roots, SearchSettings settings, CancellationToken token)
        {
            bool truncated;
            return Scan(roots, settings, token, null, out truncated);
        }

        internal static CompactFileIndex Scan(IEnumerable<string> roots, SearchSettings settings, CancellationToken token,
            Action<CompactFileIndex> progress, out bool truncated)
        {
            var index = new CompactFileIndex();
            truncated = false;
            token.ThrowIfCancellationRequested();
            if (!settings.Enabled) return index;
            var personal = new List<int>();
            var general = new List<int>();
            var owners = new HashSet<int>();
            bool automatic = settings.CustomRoots == null || settings.CustomRoots.Count == 0;
            List<string> preferred = null;
            foreach (string value in roots)
            {
                token.ThrowIfCancellationRequested();
                if (string.IsNullOrWhiteSpace(value)) continue;
                string root = Path.GetFullPath(value);
                if (root.Length > Path.GetPathRoot(root).Length) root = root.TrimEnd('\\');
                FindData data;
                if (!TryRead(root, settings, out data) || !data.Directory) continue;
                int id = index.AddEntry(-1, root, true, data.ModifiedUtc);
                if (!owners.Add(id)) continue;
                bool drive = root == Path.GetPathRoot(root);
                (automatic && !drive ? personal : general).Add(id);
                if (!automatic || !drive) continue;

                // 解析根时整盘会合并其下的个人目录，将这些目录单独调度，保留原有父链。
                if (preferred == null) preferred = SearchRootResolver.PersonalFolders();
                foreach (string path in preferred)
                {
                    token.ThrowIfCancellationRequested();
                    if (!SearchRootResolver.Within(path, root) || !TryRead(path, settings, out data) ||
                        !data.Directory || !ParentsIncluded(root, path, settings)) continue;
                    int folder = index.AddEntry(path, true, data.ModifiedUtc);
                    if (owners.Add(folder)) personal.Add(folder);
                }
            }
            truncated = Run(index, personal, general, owners, settings, token, progress);
            return index;
        }

        // 目录移动到监听范围内时，系统可能只通知父目录，需要补枚举其内容。
        internal static bool ApplyChange(CompactFileIndex index, string root, string oldPath, string path,
            SearchSettings settings, CancellationToken token)
        {
            token.ThrowIfCancellationRequested();
            if (path == null)
            {
                index.MarkDeleted(oldPath);
                return false;
            }
            FindData data;
            if (!TryRead(path, settings, out data) || !ParentsIncluded(root, path, settings))
            {
                if (oldPath != null) index.MarkDeleted(oldPath);
                return false;
            }
            if (oldPath != null)
            {
                // 枚举期间旧目录可能在出队之前改名，需补扫新路径下的子项。
                if (index.RenameEntry(oldPath, path))
                {
                    if (!data.Directory) return false;
                }
                else index.MarkDeleted(oldPath);
            }
            if (!data.Directory && AtLimit(index, settings) && !Indexed(index, path)) return true;
            int id = index.AddEntry(path, data.Directory, data.ModifiedUtc);
            if (!data.Directory) return false;
            foreach (Pause pause in Walk(index, id, true, null, settings, token, null))
                if (pause == Pause.Truncated) return true;
            return false;
        }

        private static bool ParentsIncluded(string root, string path, SearchSettings settings)
        {
            if (!SearchRootResolver.Within(path, root)) return false;
            string parent = Path.GetDirectoryName(path);
            while (parent != null && parent.Length > root.Length)
            {
                FindData data;
                if (settings.IsExcludedDirectory(Path.GetFileName(parent)) ||
                    !TryRead(parent, settings, out data) || !data.Directory) return false;
                parent = Path.GetDirectoryName(parent);
            }
            return true;
        }

        private static bool AtLimit(CompactFileIndex index, SearchSettings settings)
        {
            return settings.MaxIndexedFiles > 0 && index.FileCount >= settings.MaxIndexedFiles;
        }

        private static bool Indexed(CompactFileIndex index, string path)
        {
            // 监听重放可能在恰好达到上限时再次报告同一个文件。
            return index.Read(s => {
                int id = s.Find(path);
                return id >= 0 && !s.Entries[id].IsDirectory;
            });
        }

        private enum Pause { NextRoot, Deep, Truncated }

        private static bool Run(CompactFileIndex index, List<int> personal, List<int> general, HashSet<int> owners,
            SearchSettings settings, CancellationToken token, Action<CompactFileIndex> progress)
        {
            var scans = new List<IEnumerator<Pause>>();
            foreach (int id in personal)
                scans.Add(Walk(index, id, true, owners, settings, token, progress).GetEnumerator());
            foreach (int id in general)
                scans.Add(Walk(index, id, false, owners, settings, token, progress).GetEnumerator());

            var active = new Queue<IEnumerator<Pause>>(scans);
            var deep = new Queue<IEnumerator<Pause>>();
            try
            {
                // 先完成个人目录和各根前两层，再按同样的轮询顺序继续深层 BFS。
                for (int phase = 0; phase < 2; phase++)
                {
                    while (active.Count != 0)
                    {
                        token.ThrowIfCancellationRequested();
                        var scan = active.Dequeue();
                        if (!scan.MoveNext()) continue;
                        if (scan.Current == Pause.Truncated) return true;
                        (scan.Current == Pause.Deep ? deep : active).Enqueue(scan);
                    }
                    active = deep;
                }
                return false;
            }
            finally
            {
                // 枚举器可能暂停在原生句柄打开期间，提前截断和取消也必须全部释放。
                foreach (var scan in scans) scan.Dispose();
            }
        }

        private static IEnumerable<Pause> Walk(CompactFileIndex index, int rootId, bool personal, HashSet<int> owners,
            SearchSettings settings, CancellationToken token, Action<CompactFileIndex> progress)
        {
            const int directoriesPerTurn = 64, entriesPerTurn = 4096;
            int fileBudget = settings.MaxIndexedFiles > 0 && owners != null
                ? Math.Max(1, settings.MaxIndexedFiles / owners.Count) : int.MaxValue;
            // 仅排队目录编号，不在队列中为每个目录再保留一份路径。
            var pending = new Queue<int>();
            var deep = new Queue<int>();
            pending.Enqueue(rootId);
            int directories = 0, entries = 0, files = 0, visited = 0;
            while (pending.Count != 0 || deep.Count != 0)
            {
                token.ThrowIfCancellationRequested();
                if (pending.Count == 0)
                {
                    pending = deep;
                    directories = entries = files = 0;
                    yield return Pause.Deep;
                }
                int parent = pending.Dequeue();
                string path = index.GetFullPath(parent);
                FindData data;
                IntPtr handle = First(Path.Combine(path, "*"), out data);
                if (handle != InvalidHandle)
                {
                    try
                    {
                        do
                        {
                            token.ThrowIfCancellationRequested();
                            // 单个超大目录也要让出轮次，保留枚举位置，避免缓存或重读全部文件。
                            if (entries >= entriesPerTurn || (!data.Directory && files >= fileBudget))
                            {
                                directories = entries = files = 0;
                                yield return Pause.NextRoot;
                                token.ThrowIfCancellationRequested();
                            }
                            entries++;
                            if (!Include(data, settings)) continue;
                            if (!data.Directory)
                            {
                                if (AtLimit(index, settings) && !Indexed(index, Path.Combine(path, data.Name)))
                                {
                                    yield return Pause.Truncated;
                                    yield break;
                                }
                                files++;
                            }
                            int id = index.AddEntry(parent, data.Name, data.Directory, data.ModifiedUtc);
                            if (data.Directory && (owners == null || !owners.Contains(id)))
                                (personal || parent == rootId ? pending : deep).Enqueue(id);
                            if (progress != null && (++visited & 255) == 0) progress(index);
                        }
                        while (FindNextFileW(handle, out data));
                    }
                    finally { FindClose(handle); }
                }
                if (++directories == directoriesPerTurn)
                {
                    directories = entries = files = 0;
                    yield return Pause.NextRoot;
                }
            }
            token.ThrowIfCancellationRequested();
        }
    }
}
