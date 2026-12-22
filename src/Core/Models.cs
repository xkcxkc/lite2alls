using System;
using System.Collections.Generic;
using System.Linq;

namespace Lite2alls.Core
{
    public sealed class AppState
    {
        public const int CurrentSchemaVersion = 3;
        public int SchemaVersion = CurrentSchemaVersion;
        public LauncherState Launcher = new LauncherState();
        public GlassSettings Glass = new GlassSettings();
        public GestureSettings Gesture = new GestureSettings();
        public PeekSettings Peek = new PeekSettings();
        public SearchSettings Search = new SearchSettings();
        public UpdateSettings Update = new UpdateSettings();
        public List<string> ImportedSources = new List<string>();

        public void Normalize()
        {
            bool migrateV1 = SchemaVersion < 2;
            bool migrateSearch = SchemaVersion < 3;
            SchemaVersion = CurrentSchemaVersion;
            ImportedSources = ImportedSources ?? new List<string>();
            Launcher = Launcher ?? new LauncherState();
            Launcher.Categories = Launcher.Categories ?? new List<CategoryItem>();
            Launcher.Categories.RemoveAll(c => c == null);
            foreach (CategoryItem category in Launcher.Categories)
            {
                if (string.IsNullOrWhiteSpace(category.Id)) category.Id = Guid.NewGuid().ToString("N");
                category.Items = category.Items ?? new List<AppEntry>();
                category.Items.RemoveAll(a => a == null);
                foreach (AppEntry entry in category.Items)
                {
                    if (string.IsNullOrWhiteSpace(entry.Id)) entry.Id = Guid.NewGuid().ToString("N");
                    entry.LaunchCount = Math.Max(0, entry.LaunchCount);
                }
            }
            if (Launcher.SortMode != "MostUsed" && Launcher.SortMode != "Name") Launcher.SortMode = "Manual";
            Launcher.Columns = Range(Launcher.Columns, 1, 30, 5);
            Launcher.IconSize = Range(Launcher.IconSize, 8, 512, 52);

            GlassSettings g = Glass = Glass ?? new GlassSettings();
            g.Normalize();

            GestureSettings s = Gesture = Gesture ?? new GestureSettings();
            s.ExcludeProcesses = s.ExcludeProcesses ?? new List<string> { "Photoshop.exe" };
            s.FullScreenAllowProcesses = s.FullScreenAllowProcesses == null
                ? new List<string> { "chrome.exe" }
                : s.FullScreenAllowProcesses.Where(name => !string.IsNullOrWhiteSpace(name))
                    .Select(name => name.Trim()).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
            s.Rules = s.Rules ?? new List<GestureRule>();
            s.Templates = s.Templates ?? new List<GestureTemplate>();
            s.Rules.RemoveAll(r => r == null || string.IsNullOrWhiteSpace(r.Sign));
            s.Templates.RemoveAll(t => t == null || !t.IsValid());
            s.StartDistance = Range(s.StartDistance, 1, 1000, 5);
            s.TimeoutMs = Range(s.TimeoutMs, 1, 60000, 1000);
            s.Sensitive = Math.Max(0, Math.Min(100, s.Sensitive));
            s.HudFontSize = Range(s.HudFontSize, 1, 256, 18);
            s.HudOffset = Range(s.HudOffset, 0, 4096, 150);
            if (!(s.TrailWidth > 0 && s.TrailWidth <= 128)) s.TrailWidth = 3.5;
            if (string.IsNullOrWhiteSpace(s.TrailColor)) s.TrailColor = "#F59E42";
            if (string.IsNullOrWhiteSpace(s.FailColor)) s.FailColor = "#94A3B8";

            PeekSettings p = Peek = Peek ?? new PeekSettings();
            if (migrateV1) p.CloseOnBlur = false;
            p.Normalize();
            Search = Search ?? new SearchSettings();
            if (migrateSearch) Search.UpgradeFromV2();
            Search.Normalize();
            Update = Update ?? new UpdateSettings();
            Update.Normalize();
        }

        internal static int Range(int value, int min, int max, int fallback)
        {
            return value >= min && value <= max ? value : fallback;
        }

        internal static double Unit(double value, double fallback)
        {
            if (double.IsNaN(value) || double.IsInfinity(value)) return fallback;
            return Math.Min(1, Math.Max(0, value));
        }
    }

    public sealed class SearchSettings
    {
        public bool Enabled = true, IncludeApps = true, IncludeFolders = true, ShowHidden, CloseOnBlur = true;
        public bool ExplorerTypeToSearch = true, FileDialogDock = true, QuickSwitch = true;
        public int DoubleCtrlIntervalMs = 360, MaxResults = 40, MaxIndexedFiles = 2000000;
        public List<string> CustomRoots = new List<string>(), RecentOpened = new List<string>();
        private static readonly string[] AddedExclusions = {
            "site-packages", "Code Cache", "GPUCache", "Crashpad", "Service Worker", "CacheStorage",
            "Temp", "tmp", ".gradle", ".m2", ".cargo", "target", ".nuget"
        };
        public List<string> ExcludeDirNames = new List<string>(AddedExclusions) {
            "Windows", "$Recycle.Bin", "System Volume Information", "WinSxS", "node_modules",
            ".git", ".hg", ".svn", "__pycache__", ".venv", "venv", ".conda", ".cache", ".npm",
            ".pnpm-store", "obj", "bin", "AppData", "ProgramData"
        };

        internal void UpgradeFromV2()
        {
            if (MaxIndexedFiles == 500000) MaxIndexedFiles = 2000000;
            if (ExcludeDirNames != null) ExcludeDirNames.AddRange(AddedExclusions);
        }

        private static List<string> Clean(List<string> values, int limit)
        {
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var result = new List<string>();
            if (values != null) foreach (string value in values)
            {
                if (!string.IsNullOrWhiteSpace(value) && seen.Add(value.Trim())) result.Add(value.Trim());
                if (result.Count == limit) break;
            }
            return result;
        }

        public bool IsExcludedDirectory(string name)
        {
            return ExcludeDirNames.Exists(n => string.Equals(n, name, StringComparison.OrdinalIgnoreCase));
        }

        public void Normalize()
        {
            DoubleCtrlIntervalMs = Math.Max(150, Math.Min(800, DoubleCtrlIntervalMs));
            MaxResults = Math.Max(10, Math.Min(100, MaxResults));
            if (MaxIndexedFiles != 0) MaxIndexedFiles = Math.Max(50000, Math.Min(5000000, MaxIndexedFiles));
            CustomRoots = Clean(CustomRoots, int.MaxValue);
            ExcludeDirNames = Clean(ExcludeDirNames ?? new SearchSettings().ExcludeDirNames, int.MaxValue);
            RecentOpened = Clean(RecentOpened, 64);
        }
    }

    public sealed class UpdateSettings
    {
        public bool AutoCheck = true;
        public string MirrorPrefix = "";
        public string LastCheckedUtc = "";

        public void Normalize()
        {
            MirrorPrefix = UpdateLogic.NormalizeMirrorPrefix(MirrorPrefix, true);
            LastCheckedUtc = string.IsNullOrWhiteSpace(LastCheckedUtc) ? "" : LastCheckedUtc.Trim();
        }
    }

    public sealed class LauncherState
    {
        public List<CategoryItem> Categories = new List<CategoryItem>();
        public string SortMode = "Manual", LastCategoryId;
        public int Columns = 5, IconSize = 52;
        public bool HideAfterLaunch = true, CloseOnBlur = true;
    }

    public sealed class CategoryItem
    {
        public string Id = Guid.NewGuid().ToString("N"), Name, IconKey, Color;
        public List<AppEntry> Items = new List<AppEntry>();
    }

    public sealed class AppEntry
    {
        public string Id = Guid.NewGuid().ToString("N"), Name, TargetPath, LnkPath;
        public string Arguments, WorkingDirectory, IconHash, SourceKey;
        public bool RunAsAdmin;
        public int LaunchCount;
        public DateTime? LastLaunchedUtc;
        public DateTime CreatedUtc = DateTime.UtcNow;
    }

    public sealed class GlassSettings
    {
        public string MaterialMode = "liquid", Appearance = "auto";
        public int BlurRadius = 16, CornerRadius = 24;
        public int WindowWidth = 940, WindowHeight = 620;
        public int PeekWidth = 960, PeekHeight = 680;
        public double RefractionStrength = 0.55, DispersionStrength = 0.28, TintOpacity = 0.42;
        public bool LowMemoryMode, LiveDragRefraction = true;

        public void Normalize()
        {
            if (MaterialMode != "frosted") MaterialMode = "liquid";
            if (Appearance != "dark" && Appearance != "light") Appearance = "auto";
            BlurRadius = AppState.Range(BlurRadius, 0, 256, 16);
            CornerRadius = AppState.Range(CornerRadius, 0, 256, 24);
            RefractionStrength = AppState.Unit(RefractionStrength, 0.55);
            DispersionStrength = AppState.Unit(DispersionStrength, 0.28);
            TintOpacity = AppState.Unit(TintOpacity, 0.42);
            WindowWidth = AppState.Range(WindowWidth, 480, 16384, 940);
            WindowHeight = AppState.Range(WindowHeight, 360, 16384, 620);
            PeekWidth = AppState.Range(PeekWidth, 480, 16384, 960);
            PeekHeight = AppState.Range(PeekHeight, 360, 16384, 680);
        }
    }

    public sealed class PeekSettings
    {
        public bool Enabled = true;
        public string TriggerHotkey = "Space";
        public string WordPreviewMode = "fast";
        public bool CloseOnBlur = false;
        public bool PinByDefault = false;
        public bool EnableArrowNavigation = true;
        public bool AutoSizeByContent = true;
        public bool HtmlDefaultRendered = true;
        public int MaxTextPreviewBytes = 524288;

        public void Normalize()
        {
            HotkeySpec spec;
            string error;
            if (!HotkeySpec.TryParse(TriggerHotkey, out spec, out error)) TriggerHotkey = "Space";
            WordPreviewMode = string.Equals(WordPreviewMode, "office", StringComparison.OrdinalIgnoreCase)
                ? "office" : "fast";
            if (MaxTextPreviewBytes <= 0 || MaxTextPreviewBytes > 4 * 1024 * 1024) MaxTextPreviewBytes = 524288;
        }
    }

    public sealed class GestureSettings
    {
        public bool Enabled = true, IgnoreFullScreen = true;
        public List<string> ExcludeProcesses = new List<string> { "Photoshop.exe" };
        public List<string> FullScreenAllowProcesses = new List<string> { "chrome.exe" };
        public int StartDistance = 5, TimeoutMs = 1000, Sensitive = 50, HudFontSize = 18, HudOffset = 150;
        public string TrailColor = "#F59E42", FailColor = "#94A3B8";
        public double TrailWidth = 3.5;
        public List<GestureRule> Rules = new List<GestureRule>();
        public List<GestureTemplate> Templates = new List<GestureTemplate>();

        public bool ShouldIgnoreFullScreen(string processName)
        {
            if (!IgnoreFullScreen) return false;
            if (!string.IsNullOrWhiteSpace(processName) && FullScreenAllowProcesses != null &&
                FullScreenAllowProcesses.Contains(processName, StringComparer.OrdinalIgnoreCase)) return false;
            return true;
        }
    }

    public static class GestureActionType
    {
        public const string ToggleLauncher = "ToggleLauncher", LaunchApp = "LaunchApp";
        public const string Shortcut = "Shortcut", OpenSettings = "OpenSettings";
        public const string QuickPeekSelected = "QuickPeekSelected";
        public const string ToggleQuickSearch = "ToggleQuickSearch";
    }

    public sealed class GestureRule
    {
        public string Id = Guid.NewGuid().ToString("N"), App = "*", Sign, Name;
        public string ActionType = GestureActionType.Shortcut, ActionValue, AppEntryId;
    }

    public sealed class GestureTemplate
    {
        public string Sign;
        public double[] Data;

        public bool IsValid()
        {
            return !string.IsNullOrWhiteSpace(Sign) && Data != null && Data.Length >= 4 &&
                Data.Length % 2 == 0 && Array.TrueForAll(Data, x => Math.Abs(x) <= float.MaxValue);
        }
    }

    public static class PreviewKind
    {
        public const string Image = "Image", Pdf = "Pdf", Markdown = "Markdown", Html = "Html", TextCode = "TextCode",
            WordDocx = "WordDocx", OfficeNative = "OfficeNative", Video = "Video", Audio = "Audio",
            Folder = "Folder", Cad = "Cad", InfoOnly = "InfoOnly";
    }

    public sealed class CadPreviewResult
    {
        public string Format = "", Version = "", ImageDataUrl = "", SvgMarkup = "", Notice = "";
        public int Width, Height, EntityCount, LayerCount;
        public List<string> Layers = new List<string>();
        public bool HasPreview;
    }

    public sealed class PreviewMetadata
    {
        public string Kind, Language, Extension, Name, FullPath, MimeType;
        public long Size;
        public DateTime ModifiedUtc;
    }

    public sealed class TextPreviewResult
    {
        public string Text = "", EncodingName = "";
        public long TotalBytes, NextOffset;
        public int ReadBytes, LineCount;
        public bool HasMore, IsCsv, IsBinary;
    }

    public sealed class DocxRenderResult
    {
        public string Html = "";
        public int ParagraphCount, TableCount, ImageCount, WordCount;
        public List<string> Warnings = new List<string>();
    }

    public sealed class FolderItemInfo
    {
        public string Name, FullPath;
        public bool IsDirectory;
        public long Size;
        public DateTime ModifiedUtc;
    }

    public sealed class FolderListing
    {
        public List<FolderItemInfo> Items = new List<FolderItemInfo>();
        public int TotalDirectItems, InaccessibleCount;
        public bool Truncated;
    }

    public sealed class FolderStats
    {
        public int TotalFiles, TotalFolders, InaccessibleCount;
        public long TotalBytes;
        public bool Capped;
    }

    public static class DefaultStateFactory
    {
        private const string StarterJson = @"{""Rules"":[{""App"":""*"",""Sign"":""UP"",""Name"":""复制"",""Action"":""Ctrl+C""},
            {""App"":""*"",""Sign"":""DOWN"",""Name"":""粘贴"",""Action"":""Ctrl+V""},
            {""App"":""*"",""Sign"":""RIGHT"",""Name"":""微信"",""Action"":""CTRL+ALT+W""},
            {""App"":""*"",""Sign"":""LEFT"",""Name"":""面板"",""Action"":""ALT+Z""},
            {""App"":""*"",""Sign"":""Z"",""Name"":""任务管理器"",""Action"":""CTRL+SHIFT+ESC""},
            {""App"":""*"",""Sign"":""M"",""Name"":""手势设置"",""Action"":""Settings""},
            {""App"":""Chrome.exe"",""Sign"":""P"",""Name"":""隐私窗口"",""Action"":""Ctrl+Shift+N""},
            {""App"":""Chrome.exe"",""Sign"":""R"",""Name"":""扩展程序"",""Action"":""274 40022""},
            {""App"":""Firefox.exe"",""Sign"":""P"",""Name"":""隐私窗口"",""Action"":""Ctrl+Shift+P""}],""Templates"":[{""Data"":[0,100,0,0],""Sign"":""UP""},
            {""Data"":[0,0,0,100],""Sign"":""DOWN""},
            {""Data"":[100,0,0,0],""Sign"":""LEFT""},
            {""Data"":[0,0,100,0],""Sign"":""RIGHT""},
            {""Data"":[0,100,25,0,50,100,75,0,100,105],""Sign"":""M""},
            {""Data"":[30,100,30,0,70,0,70,50,40,50],""Sign"":""P""},
            {""Data"":[30,100,30,0,70,0,70,50,40,50,70,105],""Sign"":""R""},
            {""Data"":[0,0,70,0,0,100,75,100],""Sign"":""Z""}]}";

        public static AppState CreateDefault()
        {
            AppState state = new AppState();
            foreach (string name in new[] { "系统", "工具", "社交" })
                state.Launcher.Categories.Add(new CategoryItem { Name = name });
            state.Launcher.LastCategoryId = state.Launcher.Categories[0].Id;
            using (var stream = new System.IO.MemoryStream(System.Text.Encoding.UTF8.GetBytes(StarterJson), false))
                RightInkMigrator.ImportJson(stream, state);
            return state;
        }
    }
}
