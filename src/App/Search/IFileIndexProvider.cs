using System;
using Lite2alls.Core;

namespace Lite2alls.App
{
    // 后续的 MFT/USN 实现也通过此接口发布索引，查询层无需感知扫描方式。
    internal interface IFileIndexProvider : IDisposable
    {
        string ProviderName { get; }
        CompactFileIndex Snapshot { get; }
        SearchIndexStatus Status { get; }
        event Action StatusChanged;
        void Start(SearchSettings settings);
        void Reload(SearchSettings settings);
        void TriggerRebuild();
        void RecordOpened(string path);
        void NotifyMouseActivity();
    }

    internal sealed class SearchIndexStatus
    {
        public string ProviderName { get; set; }
        public bool Enabled { get; set; }
        public bool Scanning { get; set; }
        public bool HasSnapshot { get; set; }
        public int FileCount { get; set; }
        public int FolderCount { get; set; }
        public long EstimatedMemoryBytes { get; set; }
        public long ElapsedMs { get; set; }
        public string Error { get; set; }
        public bool Truncated { get; set; }
    }
}
