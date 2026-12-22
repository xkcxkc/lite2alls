using System;
using System.Collections.Generic;
using System.IO;

namespace Lite2alls.Core
{
    public sealed class SiblingNavInfo
    {
        public int Index;
        public int Total;
        public bool CanPrev;
        public bool CanNext;
        public string Directory;
    }

    public sealed class SiblingNavigator
    {
        private readonly Comparison<string> comparer;
        private readonly List<string> files = new List<string>();
        private bool directoryMode;
        private string currentDir;
        private int currentIndex = -1;
        private SiblingNavInfo current;

        public SiblingNavInfo Current
        {
            get { return current; }
        }

        public SiblingNavigator(Comparison<string> nameComparer = null)
        {
            comparer = nameComparer ?? NaturalCompare;
        }

        public static int NaturalCompare(string a, string b)
        {
            if (ReferenceEquals(a, b)) return 0;
            if (a == null) return -1;
            if (b == null) return 1;
            int ia = 0, ib = 0, la = a.Length, lb = b.Length;
            while (ia < la && ib < lb)
            {
                char ca = a[ia], cb = b[ib];
                bool da = ca >= '0' && ca <= '9';
                bool db = cb >= '0' && cb <= '9';
                if (da && db)
                {
                    int sa = ia, sb = ib;
                    while (ia < la && a[ia] == '0') ia++;
                    while (ib < lb && b[ib] == '0') ib++;
                    int za = ia, zb = ib;
                    while (ia < la && a[ia] >= '0' && a[ia] <= '9') ia++;
                    while (ib < lb && b[ib] >= '0' && b[ib] <= '9') ib++;
                    int nla = ia - za, nlb = ib - zb;
                    if (nla != nlb) return nla < nlb ? -1 : 1;
                    for (int k = 0; k < nla; k++)
                    {
                        if (a[za + k] != b[zb + k]) return a[za + k] < b[zb + k] ? -1 : 1;
                    }
                    int totalA = ia - sa, totalB = ib - sb;
                    if (totalA != totalB) return totalA < totalB ? -1 : 1;
                }
                else
                {
                    int cmp = string.Compare(a, ia, b, ib, 1, StringComparison.OrdinalIgnoreCase);
                    if (cmp != 0) return cmp;
                    ia++;
                    ib++;
                }
            }
            if (ia < la) return 1;
            if (ib < lb) return -1;
            return string.Compare(a, b, StringComparison.OrdinalIgnoreCase);
        }

        private static bool ShouldSkip(FileInfo info, string targetFullPath)
        {
            if (string.Equals(info.FullName, targetFullPath, StringComparison.OrdinalIgnoreCase))
                return false;
            string name = info.Name;
            if (name.StartsWith("~$", StringComparison.Ordinal)) return true;
            if (string.Equals(name, "desktop.ini", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(name, "thumbs.db", StringComparison.OrdinalIgnoreCase))
                return true;
            FileAttributes attrs = info.Attributes;
            if ((attrs & FileAttributes.Hidden) != 0 || (attrs & FileAttributes.System) != 0)
                return true;
            return false;
        }

        private void UpdateInfo()
        {
            if (files.Count == 0 || currentIndex < 0 || currentIndex >= files.Count)
            {
                current = null;
                return;
            }
            current = new SiblingNavInfo
            {
                Index = currentIndex,
                Total = files.Count,
                CanPrev = currentIndex > 0,
                CanNext = currentIndex < files.Count - 1,
                Directory = currentDir
            };
        }

        public SiblingNavInfo SyncToDirectory(string folderPath)
        {
            if (string.IsNullOrWhiteSpace(folderPath))
            {
                Clear();
                return null;
            }
            string full;
            try { full = Path.GetFullPath(folderPath).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar); }
            catch (Exception) { Clear(); return null; }
            DirectoryInfo parent = null;
            try { parent = Directory.GetParent(full); }
            catch (Exception) { }
            if (parent == null || !parent.Exists)
            {
                Clear();
                return null;
            }
            List<string> list = new List<string>();
            try
            {
                DirectoryInfo[] dirs = parent.GetDirectories();
                for (int i = 0; i < dirs.Length; i++)
                {
                    DirectoryInfo d = dirs[i];
                    bool isSelf = string.Equals(d.FullName.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar), full, StringComparison.OrdinalIgnoreCase);
                    if (!isSelf && ((d.Attributes & FileAttributes.Hidden) != 0 || (d.Attributes & FileAttributes.System) != 0))
                        continue;
                    list.Add(d.FullName);
                }
            }
            catch (Exception)
            {
                files.Clear();
                directoryMode = true;
                currentDir = parent.FullName;
                files.Add(full);
                currentIndex = 0;
                UpdateInfo();
                return current;
            }
            list.Sort(delegate(string a, string b)
            {
                int cmp = comparer(Path.GetFileName(a), Path.GetFileName(b));
                if (cmp != 0) return cmp;
                return string.Compare(a, b, StringComparison.OrdinalIgnoreCase);
            });
            int idx = -1;
            for (int i = 0; i < list.Count; i++)
            {
                if (string.Equals(list[i].TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar), full, StringComparison.OrdinalIgnoreCase))
                {
                    idx = i;
                    break;
                }
            }
            files.Clear();
            files.AddRange(list);
            directoryMode = true;
            currentDir = parent.FullName;
            currentIndex = idx;
            UpdateInfo();
            return current;
        }

        public SiblingNavInfo SyncToFile(string fullPath)
        {
            directoryMode = false;
            if (string.IsNullOrWhiteSpace(fullPath))
            {
                Clear();
                return null;
            }
            string full;
            try { full = Path.GetFullPath(fullPath); }
            catch (Exception) { Clear(); return null; }
            string dir = Path.GetDirectoryName(full);
            if (string.IsNullOrEmpty(dir) || !Directory.Exists(dir))
            {
                Clear();
                return null;
            }

            List<string> list = new List<string>();
            try
            {
                DirectoryInfo di = new DirectoryInfo(dir);
                FileInfo[] entries = di.GetFiles();
                for (int i = 0; i < entries.Length; i++)
                {
                    if (!ShouldSkip(entries[i], full))
                        list.Add(entries[i].FullName);
                }
            }
            catch (Exception)
            {
                files.Clear();
                currentDir = dir;
                files.Add(full);
                currentIndex = 0;
                UpdateInfo();
                return current;
            }

            list.Sort(delegate(string a, string b)
            {
                int cmp = comparer(Path.GetFileName(a), Path.GetFileName(b));
                if (cmp != 0) return cmp;
                return string.Compare(a, b, StringComparison.OrdinalIgnoreCase);
            });

            int idx = -1;
            for (int i = 0; i < list.Count; i++)
            {
                if (string.Equals(list[i], full, StringComparison.OrdinalIgnoreCase))
                {
                    idx = i;
                    break;
                }
            }
            if (idx < 0 && File.Exists(full))
            {
                list.Add(full);
                list.Sort(delegate(string a, string b)
                {
                    int cmp = comparer(Path.GetFileName(a), Path.GetFileName(b));
                    if (cmp != 0) return cmp;
                    return string.Compare(a, b, StringComparison.OrdinalIgnoreCase);
                });
                for (int i = 0; i < list.Count; i++)
                {
                    if (string.Equals(list[i], full, StringComparison.OrdinalIgnoreCase))
                    {
                        idx = i;
                        break;
                    }
                }
            }

            files.Clear();
            files.AddRange(list);
            currentDir = dir;
            currentIndex = idx;
            UpdateInfo();
            return current;
        }

        public string Step(int delta)
        {
            if (delta == 0 || files.Count <= 1 || currentIndex < 0) return null;
            int step = delta > 0 ? 1 : -1;
            string currentFile = files[currentIndex];
            int next = currentIndex + step;
            while (next >= 0 && next < files.Count)
            {
                bool exists = directoryMode ? Directory.Exists(files[next]) : File.Exists(files[next]);
                if (exists)
                {
                    currentIndex = next;
                    UpdateInfo();
                    return files[next];
                }
                files.RemoveAt(next);
                if (next < currentIndex) currentIndex--;
                if (step < 0) next--;
            }
            bool currentExists = directoryMode ? Directory.Exists(currentFile) : File.Exists(currentFile);
            if (currentExists)
            {
                if (directoryMode) SyncToDirectory(currentFile);
                else SyncToFile(currentFile);
            }
            else if (files.Count == 0)
            {
                Clear();
                return null;
            }
            else
            {
                currentIndex = Math.Max(0, Math.Min(files.Count - 1, currentIndex));
                UpdateInfo();
            }
            return null;
        }

        public void Clear()
        {
            files.Clear();
            directoryMode = false;
            currentDir = null;
            currentIndex = -1;
            current = null;
        }
    }
}
