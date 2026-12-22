using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Threading;
using Bytes = Lite2alls.Core.CompactFileIndex.Bytes;
using Entry = Lite2alls.Core.CompactFileIndex.IndexEntry;
using Storage = Lite2alls.Core.CompactFileIndex.Storage;

namespace Lite2alls.Core
{
    public sealed class LocalDirEntry
    {
        public string Name, FullPath;
        public bool IsDirectory;
        public DateTime ModifiedUtc;
    }

    public sealed class SearchHit
    {
        public string Kind, Name, FullPath, ParentPath, Extension, AppId, IconHash;
        public int Score;
        public bool InCurrentFolder;
        public int[][] MatchRanges;
    }

    public static class SearchQueryEngine
    {
        private static byte Fold(byte c)
        {
            return c >= 'A' && c <= 'Z' ? (byte)(c + 32) : c;
        }

        private sealed class Term
        {
            internal readonly string Text;
            internal readonly byte[] Pattern;
            internal readonly int[] Fallback;
            internal readonly bool PathTerm;

            internal Term(string text)
            {
                Text = text.Replace('/', '\\');
                PathTerm = Text.IndexOf('\\') >= 0;
                Pattern = Encoding.UTF8.GetBytes(Text);
                for (int i = 0; i < Pattern.Length; i++) Pattern[i] = Fold(Pattern[i]);
                if (!PathTerm) return;

                // 路径从叶节点向上读取，倒序模式和前缀表只需在每次查询时生成一次。
                Array.Reverse(Pattern);
                Fallback = new int[Pattern.Length];
                int matched = 0;
                for (int i = 1; i < Pattern.Length; i++)
                {
                    matched = Advance(matched, Pattern[i]);
                    Fallback[i] = matched;
                }
            }

            private int Advance(int matched, byte c)
            {
                while (matched > 0 && Pattern[matched] != c) matched = Fallback[matched - 1];
                return Pattern[matched] == c ? matched + 1 : 0;
            }

            internal bool InPath(Storage data, Entry e)
            {
                int matched = 0;
                while (true)
                {
                    Bytes name = data.Name(e);
                    for (int i = name.Start + name.Length - 1; i >= name.Start; i--)
                    {
                        matched = Advance(matched, Fold(name.Data[i]));
                        if (matched == Pattern.Length) return true;
                    }
                    if (e.ParentIndex < 0) return false;
                    e = data.Entries[e.ParentIndex];
                    Bytes parent = data.Name(e);
                    if (parent.Data[parent.Start + parent.Length - 1] != '\\')
                    {
                        matched = Advance(matched, (byte)'\\');
                        if (matched == Pattern.Length) return true;
                    }
                }
            }
        }

        private static int Position(Bytes text, byte[] pattern)
        {
            int last = text.Start + text.Length - pattern.Length;
            for (int i = text.Start; i <= last; i++)
            {
                if (Fold(text.Data[i]) != pattern[0]) continue;
                int j = 1;
                while (j < pattern.Length && Fold(text.Data[i + j]) == pattern[j]) j++;
                if (j == pattern.Length) return i - text.Start;
            }
            return -1;
        }

        private static int Quality(Bytes name, byte[] pattern, bool directory)
        {
            int pos = Position(name, pattern);
            if (pos < 0) return 0;
            if (pos == 0)
            {
                if (pattern.Length == name.Length) return 1200;
                if (!directory && name.Data[name.Start + pattern.Length] == '.' &&
                    Array.LastIndexOf(name.Data, (byte)'.', name.Start + name.Length - 1, name.Length)
                    == name.Start + pattern.Length) return 1200;
                return 1000;
            }
            byte previous = Fold(name.Data[name.Start + pos - 1]);
            bool word = previous >= 'a' && previous <= 'z' || previous >= '0' && previous <= '9' || previous >= 128;
            return word ? 600 : 800;
        }

        private static int Match(Storage data, Entry e, Term[] terms)
        {
            Bytes name = data.Name(e);
            int score = 0;
            foreach (Term term in terms)
            {
                if (term.PathTerm)
                {
                    if (!term.InPath(data, e)) return 0;
                    score += 250;
                    continue;
                }
                int value = Quality(name, term.Pattern, e.IsDirectory);
                if (value == 0 && e.PinyinLen > 0 && Position(data.Pinyin(e), term.Pattern) >= 0) value = 400;
                if (value == 0 && terms.Length > 1)
                {
                    for (int i = e.ParentIndex; i >= 0; i = data.Entries[i].ParentIndex)
                    {
                        Entry parent = data.Entries[i];
                        if (Position(data.Name(parent), term.Pattern) >= 0 ||
                            (parent.PinyinLen > 0 && Position(data.Pinyin(parent), term.Pattern) >= 0))
                        {
                            value = 200;
                            break;
                        }
                    }
                }
                if (value == 0) return 0;
                score += value;
            }
            return score;
        }

        private struct Candidate
        {
            internal int Id, Score;
            internal AppEntry App;
        }

        // 数组保持降序，分数相同则保留遍历顺序，未入选的候选不创建结果对象。
        private sealed class Top
        {
            internal readonly Candidate[] Items;
            internal int Count;
            internal Top(int capacity) { Items = new Candidate[capacity]; }

            internal void Offer(int id, AppEntry app, int score)
            {
                if (Count == Items.Length && score <= Items[Count - 1].Score) return;
                int pos = Math.Min(Count, Items.Length - 1);
                while (pos > 0 && Items[pos - 1].Score < score)
                {
                    Items[pos] = Items[pos - 1];
                    pos--;
                }
                Items[pos] = new Candidate { Id = id, App = app, Score = score };
                if (Count < Items.Length) Count++;
            }
        }

        private static string Target(AppEntry app)
        {
            return string.IsNullOrWhiteSpace(app.TargetPath) ? app.LnkPath ?? "" : app.TargetPath;
        }

        private static string AppName(AppEntry app)
        {
            return string.IsNullOrEmpty(app.Name) ? Target(app) : app.Name;
        }

        private static int Freshness(int today, int modified)
        {
            return Math.Max(0, 30 - Math.Max(0, today - modified));
        }

        private static void RankApps(LauncherState launcher, Top top, Term[] terms, int today,
            List<string> recent, CancellationToken token)
        {
            if (launcher == null || launcher.Categories == null) return;
            foreach (CategoryItem category in launcher.Categories)
            {
                if (category == null || category.Items == null) continue;
                foreach (AppEntry app in category.Items)
                {
                    token.ThrowIfCancellationRequested();
                    if (app == null) continue;
                    string target = Target(app), name = AppName(app);
                    int score = 140 + (int)(20 * Math.Log(1.0 + Math.Max(0, app.LaunchCount)));
                    if (app.LastLaunchedUtc.HasValue)
                        score += Freshness(today, CompactFileIndex.Days(app.LastLaunchedUtc.Value));
                    int rank = recent.FindIndex(p => string.Equals(p, target, StringComparison.OrdinalIgnoreCase));
                    if (rank >= 0) score += 180 - rank;
                    if (terms.Length > 0)
                    {
                        byte[] bytes = Encoding.UTF8.GetBytes(name);
                        foreach (Term term in terms)
                        {
                            int value = term.PathTerm ? 0 : Quality(new Bytes(bytes, 0, bytes.Length), term.Pattern, false);
                            if (value == 0 && !term.PathTerm && PinyinSearch.Score(term.Text, name, "", "") > 0)
                                value = 400;
                            if (value == 0 && target.IndexOf(term.Text, StringComparison.OrdinalIgnoreCase) >= 0)
                                value = 200;
                            if (value == 0) { score = 0; break; }
                            score += value;
                        }
                    }
                    if (score > 0) top.Offer(-1, app, score);
                }
            }
        }

        private static bool Allowed(Entry e, bool files, bool folders)
        {
            return !e.Deleted && e.ParentIndex >= 0 && (e.IsDirectory ? folders : files);
        }

        private sealed class DirectoryContext
        {
            private readonly int directoryId;
            private readonly string prefix;
            private readonly Dictionary<int, bool> nestedRoots = new Dictionary<int, bool>();

            private DirectoryContext(Storage data, string path)
            {
                directoryId = data.Find(path);
                prefix = path.TrimEnd('\\') + "\\";
            }

            internal static DirectoryContext Create(Storage data, string path)
            {
                if (string.IsNullOrWhiteSpace(path)) return null;
                try { return new DirectoryContext(data, CompactFileIndex.Normalize(path)); }
                catch (ArgumentException) { return null; }
                catch (NotSupportedException) { return null; }
                catch (PathTooLongException) { return null; }
            }

            internal int Boost(Storage data, Entry entry)
            {
                int parent = entry.ParentIndex;
                if (parent == directoryId) return 500;
                // 只沿编号回溯。上下文也可能在多个索引根上方，每个根最多解码一次。
                while (data.Entries[parent].ParentIndex >= 0)
                {
                    parent = data.Entries[parent].ParentIndex;
                    if (parent == directoryId) return 300;
                }
                bool nested;
                if (!nestedRoots.TryGetValue(parent, out nested))
                {
                    nested = data.Name(data.Entries[parent]).ToString().StartsWith(prefix, StringComparison.OrdinalIgnoreCase);
                    nestedRoots.Add(parent, nested);
                }
                return nested ? 300 : 0;
            }
        }

        private static void RankFiles(Storage data, Top top, Term[] terms, bool files, bool folders,
            List<string> recent, int today, string contextDir, CancellationToken token)
        {
            var context = DirectoryContext.Create(data, contextDir);
            var boosts = new Dictionary<int, int>();
            for (int i = 0; i < recent.Count; i++)
            {
                if (string.IsNullOrWhiteSpace(recent[i])) continue;
                int id;
                try { id = data.Find(recent[i].Replace('/', '\\')); }
                catch (ArgumentException) { continue; }
                catch (NotSupportedException) { continue; }
                catch (PathTooLongException) { continue; }
                if (id < 0 || boosts.ContainsKey(id) || !Allowed(data.Entries[id], files, folders)) continue;
                boosts.Add(id, 180 - i);
                if (terms.Length == 0)
                    top.Offer(id, null, 1000 - i + (context == null ? 0 : context.Boost(data, data.Entries[id])));
            }
            if (terms.Length == 0) return;
            for (int i = 0; i < data.Entries.Count; i++)
            {
                if ((i & 255) == 0) token.ThrowIfCancellationRequested();
                Entry e = data.Entries[i];
                if (!Allowed(e, files, folders)) continue;
                int score = Match(data, e, terms);
                if (score == 0) continue;
                int boost;
                boosts.TryGetValue(i, out boost);
                score += boost + Freshness(today, e.ModifiedDays) + Math.Max(0, 24 - (int)e.Depth);
                if (context != null) score += context.Boost(data, e);
                top.Offer(i, null, score);
            }
        }

        private static int[][] Ranges(string name, Term[] terms)
        {
            var result = new List<int[]>();
            foreach (Term term in terms)
            {
                string text = term.Text;
                if (term.PathTerm) text = text.Substring(text.LastIndexOf('\\') + 1);
                if (text.Length == 0) continue;
                int start = name.IndexOf(text, StringComparison.OrdinalIgnoreCase);
                if (start >= 0) result.Add(new[] { start, text.Length });
                else
                {
                    int pos = PinyinSearch.Initials(name).IndexOf(text, StringComparison.OrdinalIgnoreCase);
                    if (pos < 0) continue;
                    int offset = 0;
                    for (int i = 0; i < name.Length; i++)
                    {
                        if (PinyinSearch.Initials(name[i].ToString()).Length == 0) continue;
                        if (offset == pos) start = i;
                        if (++offset == pos + text.Length)
                        {
                            result.Add(new[] { start, i - start + 1 });
                            break;
                        }
                    }
                }
            }
            result.Sort((a, b) => a[0].CompareTo(b[0]));
            for (int i = result.Count - 1; i > 0; i--)
            {
                int[] left = result[i - 1], right = result[i];
                if (left[0] + left[1] < right[0]) continue;
                left[1] = Math.Max(left[1], right[0] + right[1] - left[0]);
                result.RemoveAt(i);
            }
            return result.ToArray();
        }

        private static SearchHit Hit(Storage data, Candidate candidate, Term[] terms)
        {
            AppEntry app = candidate.App;
            var hit = new SearchHit { Score = candidate.Score };
            if (app == null)
            {
                Entry e = data.Entries[candidate.Id];
                hit.Kind = e.IsDirectory ? "folder" : "file";
                hit.Name = data.Name(e).ToString();
                hit.ParentPath = data.ParentPath(candidate.Id);
                hit.FullPath = Path.Combine(hit.ParentPath, hit.Name);
            }
            else
            {
                hit.Kind = "app";
                hit.Name = AppName(app);
                hit.FullPath = Target(app);
                hit.AppId = app.Id;
                hit.IconHash = app.IconHash;
                hit.ParentPath = "";
                try { hit.ParentPath = Path.GetDirectoryName(hit.FullPath) ?? ""; }
                catch (ArgumentException) { }
                catch (NotSupportedException) { }
                catch (PathTooLongException) { }
            }
            hit.Extension = "";
            if (hit.Kind != "folder")
            {
                try { hit.Extension = Path.GetExtension(hit.FullPath).ToLowerInvariant(); }
                catch (ArgumentException) { }
            }
            hit.MatchRanges = Ranges(hit.Name, terms);
            return hit;
        }

        public static List<SearchHit> Search(CompactFileIndex index, LauncherState launcher,
            SearchSettings settings, string query, string filterMode)
        {
            return Search(index, launcher, settings, query, filterMode, CancellationToken.None);
        }

        public static List<SearchHit> Search(CompactFileIndex index, LauncherState launcher,
            SearchSettings settings, string query, string filterMode, CancellationToken token)
        {
            return Search(index, launcher, settings, query, filterMode, null, token);
        }

        public static List<SearchHit> Search(CompactFileIndex index, LauncherState launcher,
            SearchSettings settings, string query, string filterMode, string contextDir)
        {
            return Search(index, launcher, settings, query, filterMode, contextDir, CancellationToken.None);
        }

        public static List<SearchHit> Search(CompactFileIndex index, LauncherState launcher,
            SearchSettings settings, string query, string filterMode, string contextDir, CancellationToken token)
        {
            return Search(index, launcher, settings, query, filterMode, contextDir, null, token);
        }

        private static List<SearchHit> MatchLocal(IList<LocalDirEntry> localEntries, Term[] terms,
            bool files, bool folders, int today, int maxResults, HashSet<string> matchedPaths, CancellationToken token)
        {
            var localHits = new List<SearchHit>();
            if (localEntries == null || localEntries.Count == 0 || terms.Length == 0) return localHits;
            for (int i = 0; i < localEntries.Count; i++)
            {
                if ((i & 255) == 0) token.ThrowIfCancellationRequested();
                LocalDirEntry entry = localEntries[i];
                if (entry == null || string.IsNullOrEmpty(entry.Name) || string.IsNullOrEmpty(entry.FullPath)) continue;
                if (entry.IsDirectory ? !folders : !files) continue;
                byte[] nameBytes = Encoding.UTF8.GetBytes(entry.Name);
                var bytes = new Bytes(nameBytes, 0, nameBytes.Length);
                int score = 0;
                bool matched = true;
                foreach (Term term in terms)
                {
                    if (term.PathTerm) { matched = false; break; }
                    int value = Quality(bytes, term.Pattern, entry.IsDirectory);
                    if (value == 0 && PinyinSearch.Score(term.Text, entry.Name, "", "") > 0) value = 400;
                    if (value == 0) { matched = false; break; }
                    score += value;
                }
                if (!matched) continue;
                score += 2000 + Freshness(today, CompactFileIndex.Days(entry.ModifiedUtc));
                string parent = "";
                try { parent = Path.GetDirectoryName(entry.FullPath) ?? ""; }
                catch (ArgumentException) { }
                catch (NotSupportedException) { }
                catch (PathTooLongException) { }
                string ext = "";
                if (!entry.IsDirectory)
                {
                    try { ext = Path.GetExtension(entry.Name).ToLowerInvariant(); }
                    catch (ArgumentException) { }
                }
                localHits.Add(new SearchHit {
                    Kind = entry.IsDirectory ? "folder" : "file",
                    Name = entry.Name,
                    FullPath = entry.FullPath,
                    ParentPath = parent,
                    Extension = ext,
                    Score = score,
                    InCurrentFolder = true,
                    MatchRanges = Ranges(entry.Name, terms)
                });
                matchedPaths.Add(entry.FullPath);
            }
            localHits.Sort((a, b) =>
            {
                int cmp = b.Score.CompareTo(a.Score);
                return cmp != 0 ? cmp : StringComparer.OrdinalIgnoreCase.Compare(a.Name, b.Name);
            });
            if (localHits.Count > maxResults) localHits.RemoveRange(maxResults, localHits.Count - maxResults);
            return localHits;
        }

        public static List<SearchHit> Search(CompactFileIndex index, LauncherState launcher,
            SearchSettings settings, string query, string filterMode, string contextDir,
            IList<LocalDirEntry> localEntries, CancellationToken token)
        {
            token.ThrowIfCancellationRequested();
            settings = settings ?? new SearchSettings();
            string mode = (filterMode ?? "all").ToLowerInvariant();
            bool all = mode == "all" || mode.Length == 0;
            bool files = all || mode == "file";
            bool folders = settings.IncludeFolders && (all || mode == "folder");
            string[] words = (query ?? "").Split((char[])null, StringSplitOptions.RemoveEmptyEntries);
            Term[] terms = Array.ConvertAll(words, word => new Term(word));
            int today = CompactFileIndex.Days(DateTime.UtcNow);
            int limit = Math.Max(1, Math.Min(100, settings.MaxResults));
            var localPaths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var localHits = MatchLocal(localEntries, terms, files, folders, today, limit, localPaths, token);
            int remaining = limit - localHits.Count;
            if (remaining <= 0) return localHits;

            var top = new Top(Math.Min(100, limit));
            var recent = settings.RecentOpened ?? new List<string>();
            if (settings.IncludeApps && (all || mode == "app"))
                RankApps(launcher, top, terms, today, recent, token);

            Func<Storage, List<SearchHit>> collect = delegate(Storage data)
            {
                if (data != null) RankFiles(data, top, terms, files, folders, recent, today, contextDir, token);
                var hits = new List<SearchHit>(localHits.Count + remaining);
                hits.AddRange(localHits);
                for (int i = 0; i < top.Count && hits.Count < limit; i++)
                {
                    token.ThrowIfCancellationRequested();
                    SearchHit hit = Hit(data, top.Items[i], terms);
                    if (localPaths.Count > 0 && localPaths.Contains(hit.FullPath)) continue;
                    hits.Add(hit);
                }
                return hits;
            };
            return index != null && (files || folders) ? index.Read(collect) : collect(null);
        }
    }
}
