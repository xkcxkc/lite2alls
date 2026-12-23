using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Threading;

namespace Lite2alls.App
{
    internal sealed class SearchIconJob
    {
        internal int Row;
        internal string Path;
    }

    internal sealed class SearchIconUpdate
    {
        public int row;
        public string src;
    }

    internal sealed class SearchIconLoader : IDisposable
    {
        private sealed class Entry
        {
            internal string Path;
            internal string Src;
            internal DateTime Expires;
        }

        private sealed class Batch
        {
            internal int Version;
            internal List<SearchIconJob> Jobs;
            internal CancellationToken Token;
            internal Action<int, List<SearchIconUpdate>> Publish;
        }

        private readonly int capacity;
        private readonly Func<string, string> extractor;
        private readonly object cacheGate = new object();
        private readonly LinkedList<Entry> lru = new LinkedList<Entry>();
        private readonly Dictionary<string, LinkedListNode<Entry>> cache =
            new Dictionary<string, LinkedListNode<Entry>>(StringComparer.OrdinalIgnoreCase);
        private readonly object workGate = new object();
        private Batch pendingBatch;
        private Thread worker;
        private bool stopped;

        internal SearchIconLoader(int capacity = 512, Func<string, string> extractor = null)
        {
            if (capacity < 1) throw new ArgumentOutOfRangeException("capacity");
            this.capacity = capacity;
            this.extractor = extractor ?? ShellIconExtractor.ExtractSearchIconDataUrl;
        }

        internal int CacheCount { get { lock (cacheGate) return cache.Count; } }

        internal void ClearCache()
        {
            lock (cacheGate)
            {
                cache.Clear();
                lru.Clear();
            }
        }

        internal bool TryGetCached(string path, out string dataUrl)
        {
            lock (cacheGate)
            {
                dataUrl = "";
                LinkedListNode<Entry> node;
                if (!cache.TryGetValue(path, out node)) return false;
                lru.Remove(node);
                if (node.Value.Expires <= DateTime.UtcNow)
                {
                    cache.Remove(path);
                    return false;
                }
                lru.AddFirst(node);
                dataUrl = node.Value.Src;
                return true;
            }
        }

        internal string GetOrExtractSync(string path)
        {
            string src;
            if (TryGetCached(path, out src)) return src;
            // Shell 调用期间不占用缓存锁，避免拖慢新查询。
            try { src = extractor(path) ?? ""; }
            catch (Exception) { src = ""; }
            lock (cacheGate)
            {
                LinkedListNode<Entry> old;
                if (cache.TryGetValue(path, out old)) lru.Remove(old);
                cache[path] = lru.AddFirst(new Entry
                {
                    Path = path, Src = src,
                    Expires = DateTime.UtcNow.AddSeconds(src.Length == 0 ? 30 : 600)
                });
                if (cache.Count > capacity)
                {
                    cache.Remove(lru.Last.Value.Path);
                    lru.RemoveLast();
                }
            }
            return src;
        }

        internal void CancelPending()
        {
            lock (workGate) pendingBatch = null;
        }

        internal void Enqueue(int version, List<SearchIconJob> jobs, CancellationToken token,
            Action<int, List<SearchIconUpdate>> publish)
        {
            lock (workGate)
            {
                if (stopped) throw new ObjectDisposedException("SearchIconLoader");
                if (worker == null)
                {
                    worker = new Thread(Work) { IsBackground = true, Name = "Lite2alls.SearchIconWorker" };
                    worker.SetApartmentState(ApartmentState.STA);
                    worker.Start();
                }
                pendingBatch = new Batch { Version = version, Jobs = jobs, Token = token, Publish = publish };
                Monitor.Pulse(workGate);
            }
        }

        public void Dispose()
        {
            lock (workGate)
            {
                stopped = true;
                pendingBatch = null;
                Monitor.Pulse(workGate);
            }
            if (worker != null && worker != Thread.CurrentThread) worker.Join();
        }

        private void Work()
        {
            while (true)
            {
                Batch batch;
                lock (workGate)
                {
                    while (!stopped && pendingBatch == null) Monitor.Wait(workGate);
                    if (stopped) return;
                    batch = pendingBatch;
                    pendingBatch = null;
                }
                ProcessBatch(batch);
            }
        }

        private bool Superseded(Batch batch)
        {
            lock (workGate) return stopped || pendingBatch != null || batch.Token.IsCancellationRequested;
        }

        private void ProcessBatch(Batch batch)
        {
            var ready = new List<SearchIconUpdate>();
            var timer = new Stopwatch();
            batch.Jobs.Sort((a, b) => a.Row.CompareTo(b.Row));
            foreach (SearchIconJob job in batch.Jobs)
            {
                if (Superseded(batch)) return;
                string src = GetOrExtractSync(job.Path);
                if (src.Length != 0)
                {
                    if (ready.Count == 0) timer.Restart();
                    ready.Add(new SearchIconUpdate { row = job.Row, src = src });
                }
                if (ready.Count >= 4 || (ready.Count > 0 && timer.ElapsedMilliseconds >= 25))
                {
                    if (Superseded(batch)) return;
                    batch.Publish(batch.Version, ready);
                    ready = new List<SearchIconUpdate>();
                }
            }
            if (ready.Count > 0 && !Superseded(batch)) batch.Publish(batch.Version, ready);
        }
    }
}
