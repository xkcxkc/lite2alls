using System;
using System.Collections.Generic;
using System.IO;
using System.Security;
using System.Threading;

namespace Lite2alls.Core
{
    public static class FolderInspector
    {
        private sealed class ItemComparer : IComparer<FolderItemInfo>
        {
            private readonly string sort;
            private readonly bool descending;

            public ItemComparer(string sortBy, bool desc)
            {
                sort = (sortBy ?? "name").ToLowerInvariant();
                descending = desc;
            }

            public int Compare(FolderItemInfo x, FolderItemInfo y)
            {
                if (x.IsDirectory != y.IsDirectory) return x.IsDirectory ? -1 : 1;
                int value = 0;
                if (sort == "size") value = x.Size.CompareTo(y.Size);
                if (sort == "modified") value = x.ModifiedUtc.CompareTo(y.ModifiedUtc);
                if (value == 0) value = StringComparer.OrdinalIgnoreCase.Compare(x.Name, y.Name);
                if (value == 0) value = StringComparer.Ordinal.Compare(x.Name, y.Name);
                return descending ? -value : value;
            }
        }

        private static bool IsAccessFailure(Exception ex)
        {
            return ex is IOException || ex is UnauthorizedAccessException || ex is SecurityException;
        }

        // 枚举器本身和单项元数据均可能因删除、路径过长或权限变化而抛错。
        private static int Visit(string path, CancellationToken token, Func<FileSystemInfo, bool> visit)
        {
            int failed = 0;
            try
            {
                DirectoryInfo directory = new DirectoryInfo(path);
                if ((directory.Attributes & FileAttributes.ReparsePoint) != 0 && directory.Exists)
                    return 0;
                foreach (FileSystemInfo child in directory.EnumerateFileSystemInfos())
                {
                    token.ThrowIfCancellationRequested();
                    try
                    {
                        if (!visit(child)) break;
                    }
                    catch (Exception ex)
                    {
                        if (!IsAccessFailure(ex)) throw;
                        failed++;
                    }
                }
            }
            catch (Exception ex)
            {
                if (!IsAccessFailure(ex)) throw;
                failed++;
            }
            return failed;
        }

        public static FolderListing InspectDirect(string folderPath, string sortBy, bool desc, int maxItems = 500)
        {
            if (maxItems < 0) throw new ArgumentOutOfRangeException("maxItems");
            FolderListing result = new FolderListing();
            // 仅保留排序最靠前的 maxItems 项，同时遍历到末尾以获取准确总数。
            SortedSet<FolderItemInfo> first = new SortedSet<FolderItemInfo>(new ItemComparer(sortBy, desc));
            result.InaccessibleCount = Visit(folderPath, CancellationToken.None, delegate(FileSystemInfo child)
            {
                result.TotalDirectItems++;
                if (maxItems == 0) return true;
                FileInfo file = child as FileInfo;
                bool link = (child.Attributes & FileAttributes.ReparsePoint) != 0;
                first.Add(new FolderItemInfo
                {
                    Name = child.Name, FullPath = child.FullName, IsDirectory = file == null,
                    Size = file == null || link ? 0 : file.Length, ModifiedUtc = child.LastWriteTimeUtc
                });
                if (first.Count > maxItems) first.Remove(first.Max);
                return true;
            });
            result.Items.AddRange(first);
            result.Truncated = result.TotalDirectItems > maxItems;
            return result;
        }

        public static FolderStats ComputeStats(string folderPath, CancellationToken token, int maxEntries = 50000)
        {
            token.ThrowIfCancellationRequested();
            if (maxEntries < 0) throw new ArgumentOutOfRangeException("maxEntries");
            FolderStats result = new FolderStats();
            Stack<string> pending = new Stack<string>();
            pending.Push(folderPath);
            int visited = 0;
            while (pending.Count > 0 && !result.Capped)
            {
                token.ThrowIfCancellationRequested();
                result.InaccessibleCount += Visit(pending.Pop(), token, delegate(FileSystemInfo child)
                {
                    if (visited >= maxEntries)
                    {
                        result.Capped = true;
                        return false;
                    }
                    visited++;
                    if ((child.Attributes & FileAttributes.ReparsePoint) != 0) return true;
                    FileInfo file = child as FileInfo;
                    if (file == null)
                    {
                        pending.Push(child.FullName);
                        result.TotalFolders++;
                    }
                    else
                    {
                        result.TotalBytes += file.Length;
                        result.TotalFiles++;
                    }
                    return true;
                });
            }
            return result;
        }
    }
}
