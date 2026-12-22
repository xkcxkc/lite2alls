using System;
using System.IO;

namespace Lite2alls.Core
{
    public sealed class AppPaths
    {
        public string Root { get; private set; }
        public string ConfigPath { get; private set; }
        public string SearchIndexPath { get; private set; }
        public string IconsDir { get; private set; }
        public string LogsDir { get; private set; }
        public string LogPath { get; private set; }
        public string BackupsDir { get; private set; }
        public string UpdatesDir { get; private set; }

        public AppPaths() : this(Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Lite2alls")) { }

        public AppPaths(string root)
        {
            Root = Path.GetFullPath(root);
            ConfigPath = Path.Combine(Root, "config.json");
            SearchIndexPath = Path.Combine(Root, "search.idx");
            IconsDir = Path.Combine(Root, "icons");
            LogsDir = Path.Combine(Root, "logs");
            LogPath = Path.Combine(LogsDir, "lite2alls.log");
            BackupsDir = Path.Combine(Root, "backups");
            UpdatesDir = Path.Combine(Root, "updates");
        }

        public void EnsureDirectories()
        {
            Directory.CreateDirectory(IconsDir);
            Directory.CreateDirectory(LogsDir);
            Directory.CreateDirectory(BackupsDir);
        }
    }
}
