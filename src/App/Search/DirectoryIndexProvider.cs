using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading;
using Lite2alls.Core;

namespace Lite2alls.App
{
    internal sealed class DirectoryIndexProvider : IFileIndexProvider
    {
        private sealed class Change
        {
            public string Root, OldPath, Path;
        }

        // 每次扫描单独持有配置、监听器及待补应用的变更，旧线程不能覆盖新快照。
        private sealed class Session
        {
            public readonly CancellationTokenSource Stop = new CancellationTokenSource();
            public readonly CancellationToken Token;
            public readonly Stopwatch Clock = Stopwatch.StartNew();
            public readonly List<FileSystemWatcher> Watchers = new List<FileSystemWatcher>();
            public readonly Queue<Change> Pending = new Queue<Change>();
            public readonly Queue<Change> Replay = new Queue<Change>();
            public readonly SearchSettings Options;
            public CompactFileIndex Index, Progress;
            public bool Scanning = true, Truncated, Draining, HasSnapshot;
            public string Error;
            public Timer Retry;
            public Timer Changes;
            public long LastChangeAt = -2000;

            public Session(SearchSettings settings, CompactFileIndex index)
            {
                Token = Stop.Token;
                Index = index;
                Options = new SearchSettings {
                    MaxIndexedFiles = settings.MaxIndexedFiles, ShowHidden = settings.ShowHidden,
                    CustomRoots = new List<string>(settings.CustomRoots),
                    ExcludeDirNames = new List<string>(settings.ExcludeDirNames)
                };
            }

            public bool Matches(SearchSettings settings)
            {
                return Options.MaxIndexedFiles == settings.MaxIndexedFiles && Options.ShowHidden == settings.ShowHidden &&
                    Options.CustomRoots.SequenceEqual(settings.CustomRoots, StringComparer.OrdinalIgnoreCase) &&
                    Options.ExcludeDirNames.SequenceEqual(settings.ExcludeDirNames, StringComparer.OrdinalIgnoreCase);
            }

            public void Close()
            {
                Stop.Cancel();
                if (Retry != null) Retry.Dispose();
                if (Changes != null) Changes.Dispose();
                foreach (var watcher in Watchers) watcher.Dispose();
                Stop.Dispose();
            }
        }

        private readonly object gate = new object(), saveGate = new object();
        private readonly string cachePath;
        private readonly Action<string> log;
        private readonly Action mouseActivity;
        private readonly CompactFileIndex empty = new CompactFileIndex();
        private SearchSettings settings;
        private Session active;
        private bool disposed;

        public DirectoryIndexProvider(AppPaths paths, Action<string> log, Action mouseActivity)
        {
            cachePath = paths.SearchIndexPath;
            this.log = log;
            this.mouseActivity = mouseActivity;
        }

        public string ProviderName { get { return "DirectoryScanner"; } }
        public CompactFileIndex Snapshot { get { lock (gate) return active == null ? empty : active.Index; } }
        public event Action StatusChanged;

        public SearchIndexStatus Status
        {
            get
            {
                SearchIndexStatus status;
                CompactFileIndex index;
                lock (gate)
                {
                    if (active == null) return new SearchIndexStatus { ProviderName = ProviderName };
                    index = active.Progress ?? active.Index;
                    status = new SearchIndexStatus {
                        ProviderName = ProviderName, Enabled = true, Scanning = active.Scanning, HasSnapshot = active.HasSnapshot,
                        ElapsedMs = active.Clock.ElapsedMilliseconds, Error = active.Error, Truncated = active.Truncated
                    };
                }
                status.FileCount = index.FileCount;
                status.FolderCount = index.FolderCount;
                status.EstimatedMemoryBytes = index.EstimatedMemoryBytes;
                return status;
            }
        }

        public void Start(SearchSettings settings) { Reload(settings); }
        public void Reload(SearchSettings settings) { Restart(settings, false, null); }
        public void TriggerRebuild() { Restart(null, true, null); }

        private void Restart(SearchSettings next, bool force, Session expected)
        {
            Session previous, current;
            lock (gate)
            {
                if (disposed || (expected != null && expected != active)) return;
                if (!force) settings = next;
                previous = active;
                if (settings == null || !settings.Enabled)
                {
                    if (previous == null) return;
                    current = null;
                }
                else
                {
                    bool same = previous != null && previous.Matches(settings);
                    if (!force && same) return;
                    current = new Session(settings, same ? previous.Index : new CompactFileIndex());
                }
                active = current;
            }
            if (previous != null) previous.Close();
            if (current != null)
            {
                var thread = new Thread(() => Build(current)) {
                    Name = "Lite2alls.DirectoryScanner", IsBackground = true, Priority = ThreadPriority.BelowNormal
                };
                thread.Start();
            }
            Notify();
        }

        public void RecordOpened(string path)
        {
            if (string.IsNullOrWhiteSpace(path)) return;
            lock (gate)
            {
                if (settings == null || disposed) return;
                var recent = new List<string>(settings.RecentOpened);
                recent.RemoveAll(p => string.Equals(p, path, StringComparison.OrdinalIgnoreCase));
                recent.Insert(0, path);
                if (recent.Count > 64) recent.RemoveRange(64, recent.Count - 64);
                settings.RecentOpened = recent;
            }
        }

        public void NotifyMouseActivity()
        {
            if (mouseActivity != null) mouseActivity();
        }

        private void Notify()
        {
            Action handler = StatusChanged;
            if (handler != null) handler();
        }

        private void Report(Session session, Exception error, bool retry)
        {
            lock (gate)
            {
                if (session != active) return;
                if (retry)
                {
                    if (session.Retry == null)
                        session.Retry = new Timer(_ => Restart(null, true, session), null, Timeout.Infinite, Timeout.Infinite);
                    session.Retry.Change(5000, Timeout.Infinite);
                    if (session.Error == error.Message) return;
                }
                session.Error = error.Message;
            }
            if (log != null) log("文件索引：" + error.Message);
            Notify();
        }

        private void Build(Session session)
        {
            try
            {
                var options = session.Options;
                var token = session.Token;
                token.ThrowIfCancellationRequested();
                var roots = SearchRootResolver.Resolve(options);
                roots.RemoveAll(root => !Win32DirectoryScanner.CanScanRoot(root, options));
                if (roots.Count == 0) throw new DirectoryNotFoundException("没有可用的文件搜索目录。");
                string fingerprint = "DirectoryScanner/1|" + options.MaxIndexedFiles + "|" + options.ShowHidden +
                    "|" + string.Join("|", roots) + "||" + string.Join("|", options.ExcludeDirNames);
                token.ThrowIfCancellationRequested();
                if (session.Index.Empty) session.Index.TryLoadBinary(cachePath, fingerprint);
                token.ThrowIfCancellationRequested();
                lock (gate) session.HasSnapshot = !session.Index.Empty;
                if (session.HasSnapshot) Notify();
                foreach (string root in roots)
                {
                    token.ThrowIfCancellationRequested();
                    Watch(session, root);
                }

                long last = 0;
                bool truncated;
                var fresh = Win32DirectoryScanner.Scan(roots, options, token, index => {
                    long now = session.Clock.ElapsedMilliseconds;
                    if (now - last < 500) return;
                    last = now;
                    lock (gate) session.Progress = index;
                    Notify();
                }, out truncated);

                // 监听先于枚举开始。处理完扫描期间到达的变更后，在同一把锁内切换快照。
                Drain(session, fresh, true, truncated);
                lock (saveGate)
                {
                    token.ThrowIfCancellationRequested();
                    fresh.SaveBinary(cachePath, fingerprint);
                }
            }
            catch (OperationCanceledException) { }
            catch (Exception ex)
            {
                lock (gate)
                {
                    session.Clock.Stop();
                    session.Scanning = false;
                    session.Progress = null;
                    session.Replay.Clear();
                }
                Report(session, ex, false);
            }
        }

        private void Watch(Session session, string root)
        {
            FileSystemWatcher watcher = null;
            try
            {
                watcher = new FileSystemWatcher(root);
                watcher.IncludeSubdirectories = true;
                watcher.InternalBufferSize = 65536;
                watcher.NotifyFilter = NotifyFilters.FileName | NotifyFilters.DirectoryName;
                watcher.Created += (s, e) => Enqueue(session, root, null, e.FullPath);
                watcher.Deleted += (s, e) => Enqueue(session, root, e.FullPath, null);
                watcher.Renamed += (s, e) => Enqueue(session, root, e.OldFullPath, e.FullPath);
                watcher.Error += (s, e) => Report(session, e.GetException(), true);
                watcher.EnableRaisingEvents = true;
                lock (gate)
                {
                    if (active != session) watcher.Dispose();
                    else session.Watchers.Add(watcher);
                }
            }
            catch (Exception ex)
            {
                if (watcher != null) watcher.Dispose();
                Report(session, ex, false);
            }
        }

        private static bool ExcludedParent(string root, string path, SearchSettings options)
        {
            if (path == null || !SearchRootResolver.Within(path, root)) return true;
            int start = root.Length;
            if (start < path.Length && path[start] == '\\') start++;
            int end;
            while ((end = path.IndexOf('\\', start)) >= 0)
            {
                if (options.IsExcludedDirectory(path.Substring(start, end - start))) return true;
                start = end + 1;
            }
            return false;
        }

        private void Enqueue(Session session, string root, string oldPath, string path)
        {
            // 依赖安装或编译会在已排除的目录中产生大量事件。跨边界移动仍需处理另一端。
            if (ExcludedParent(root, oldPath, session.Options)) oldPath = null;
            if (ExcludedParent(root, path, session.Options)) path = null;
            if (oldPath == null && path == null) return;
            lock (gate)
            {
                if (active != session) return;
                if (session.Pending.Count < 32768 && session.Replay.Count < 32768)
                {
                    var change = new Change { Root = root, OldPath = oldPath, Path = path };
                    // 已加载的快照在后台重扫期间也要实时更新。
                    if (session.Scanning) session.Replay.Enqueue(change);
                    if (!session.HasSnapshot) return;
                    session.Pending.Enqueue(change);
                    if (!session.Draining)
                    {
                        session.Draining = true;
                        var snapshot = session.Index;
                        ThreadPool.QueueUserWorkItem(_ => Drain(session, snapshot, false, false));
                    }
                    return;
                }
            }
            Report(session, new InternalBufferOverflowException("目录变更队列已满，将重建文件索引。"), true);
        }

        private void Drain(Session session, CompactFileIndex target, bool publish, bool truncated)
        {
            var queue = publish ? session.Replay : session.Pending;
            while (true)
            {
                Change change;
                lock (gate)
                {
                    if (active != session || (!publish && target != session.Index)) return;
                    if (queue.Count == 0)
                    {
                        if (publish)
                        {
                            session.Pending.Clear();
                            session.Index = target;
                            session.HasSnapshot = true;
                            session.Progress = null;
                            session.Scanning = false;
                            session.Clock.Stop();
                        }
                        session.Truncated = truncated || (!publish && session.Truncated);
                        session.Draining = false;
                        break;
                    }
                    change = queue.Dequeue();
                }
                try
                {
                    truncated |= Win32DirectoryScanner.ApplyChange(target, change.Root, change.OldPath,
                        change.Path, session.Options, session.Token);
                }
                catch (OperationCanceledException) { return; }
                catch (Exception ex) { Report(session, ex, true); }
            }
            // 删除和改名只标记旧项。失效记录较多时在后台重建，避免长期累积。
            if (!publish && target.NeedsCompaction)
            {
                lock (gate)
                {
                    if (active == session && !session.Scanning && session.Retry == null)
                    {
                        session.Retry = new Timer(_ => Restart(null, true, session), null, 5000, Timeout.Infinite);
                    }
                }
            }
            if (publish) Notify();
            else NotifyChanges(session);
        }

        // 增量事件合并到两秒一次，保留末次更新。首次快照、扫描完成和错误仍直接发布。
        private void NotifyChanges(Session session)
        {
            lock (gate)
            {
                if (active != session) return;
                long now = Stopwatch.GetTimestamp() * 1000L / Stopwatch.Frequency;
                long wait = 2000 - (now - session.LastChangeAt);
                if (wait > 0)
                {
                    if (session.Changes == null)
                        session.Changes = new Timer(_ => NotifyChanges(session), null, Timeout.Infinite, Timeout.Infinite);
                    session.Changes.Change((int)wait, Timeout.Infinite);
                    return;
                }
                session.LastChangeAt = now;
            }
            Notify();
        }

        public void Dispose()
        {
            Session previous;
            lock (gate)
            {
                disposed = true;
                previous = active;
                active = null;
                settings = null;
            }
            if (previous != null) previous.Close();
        }
    }
}
