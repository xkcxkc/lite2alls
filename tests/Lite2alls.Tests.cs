using System;
using System.Collections.Generic;
using System.Drawing;
using System.IO;
using System.Text;
using System.Threading;
using System.Web.Script.Serialization;
using Lite2alls.App;
using Lite2alls.Core;

internal static class Lite2allsTests
{
    private static string root;
    private static int passed, failed;
    private static readonly Encoding Utf8 = new UTF8Encoding(false);

    private static void Check(bool cond, string msg) { if (!cond) throw new Exception(msg); }
    private static void Equal<T>(T expected, T actual)
    {
        if (!object.Equals(expected, actual))
            throw new Exception(string.Format("期望 [{0}]，实际 [{1}]", expected, actual));
    }
    private static void Test(string name, Action act)
    {
        try { act(); passed++; Console.WriteLine("PASS " + name); }
        catch (Exception ex) { failed++; Console.WriteLine("FAIL " + name + Environment.NewLine + ex); }
    }

    private const int LeftCtrl = 0xA2, RightCtrl = 0xA3, CtrlInterval = 360;

    private static bool TapCtrl(DoubleCtrlDetector detector, long releaseMs, int key = LeftCtrl)
    {
        Check(!detector.OnKey(key, true, releaseMs - 20, CtrlInterval), "按下 Ctrl 时不应提前触发");
        return detector.OnKey(key, false, releaseMs, CtrlInterval);
    }

    private static void TestDoubleCtrl()
    {
        Test("双击 Ctrl 在间隔上限内仅第二次松开时触发", delegate
        {
            foreach (int key in new[] { LeftCtrl, RightCtrl })
            {
                var detector = new DoubleCtrlDetector();
                Check(!TapCtrl(detector, 1000, key), "单击不应触发");
                Check(TapCtrl(detector, 1000 + CtrlInterval, key), "间隔恰好等于上限时应触发");
            }
        });

        Test("双击 Ctrl 超时后从最近一次松开重新计数", delegate
        {
            var detector = new DoubleCtrlDetector();
            Check(!TapCtrl(detector, 1000), "单击不应触发");
            Check(!TapCtrl(detector, 1000 + CtrlInterval + 1), "两次松开间隔超限");
            Check(TapCtrl(detector, 1500), "超时后的两次单击应触发");
        });

        Test("双击 Ctrl 排除 Ctrl+C 组合键", delegate
        {
            var detector = new DoubleCtrlDetector();
            Check(!TapCtrl(detector, 1000), "单击不应触发");
            Check(!detector.OnKey(LeftCtrl, true, 1100, CtrlInterval), "按下 Ctrl");
            Check(!detector.OnKey('C', true, 1120, CtrlInterval), "按下 C");
            Check(!detector.OnKey('C', false, 1140, CtrlInterval), "松开 C");
            Check(!detector.OnKey(LeftCtrl, false, 1160, CtrlInterval), "组合键结束时误触发");
            Check(!TapCtrl(detector, 1250), "组合键不应计入下一次双击");
        });

        Test("双击 Ctrl 两次单击之间输入 A 应中断计数", delegate
        {
            var detector = new DoubleCtrlDetector();
            Check(!TapCtrl(detector, 1000), "单击不应触发");
            Check(!detector.OnKey('A', true, 1030, CtrlInterval), "按下 A");
            Check(!detector.OnKey('A', false, 1050, CtrlInterval), "松开 A");
            Check(!TapCtrl(detector, 1100), "Ctrl、A、Ctrl 误触发");
        });

        Test("双击 Ctrl 长按超过 350 毫秒且有重复按键事件时不计数", delegate
        {
            var detector = new DoubleCtrlDetector();
            Check(!detector.OnKey(LeftCtrl, true, 1000, CtrlInterval), "开始长按");
            Check(!detector.OnKey(LeftCtrl, true, 1300, CtrlInterval), "重复按下");
            Check(!detector.OnKey(LeftCtrl, false, 1351, CtrlInterval), "长按松开误触发");
            Check(!TapCtrl(detector, 1450), "重复按下不应重置长按起点");
        });

        Test("双击 Ctrl 鼠标活动取消候选并使当前按键失效", delegate
        {
            var detector = new DoubleCtrlDetector();
            Check(!TapCtrl(detector, 1000), "单击不应触发");
            detector.OnMouseActivity();
            Check(!TapCtrl(detector, 1100), "两次单击之间有鼠标活动");
            Check(!detector.OnKey(LeftCtrl, true, 1150, CtrlInterval), "按下 Ctrl");
            detector.OnMouseActivity();
            Check(!detector.OnKey(LeftCtrl, false, 1200, CtrlInterval), "按住 Ctrl 时有鼠标活动");
            Check(!TapCtrl(detector, 1300), "鼠标组合操作不应计入下一次双击");
        });

        Test("按住其他按键时禁止双击，恢复后兼容通用 Ctrl", delegate
        {
            var detector = new DoubleCtrlDetector();
            detector.OnKey(16, true, 100, CtrlInterval);
            Check(!TapCtrl(detector, 160) && !TapCtrl(detector, 250), "按住 Shift 时误触");
            detector.OnKey(16, false, 300, CtrlInterval);
            Check(!TapCtrl(detector, 400, 0x11) && TapCtrl(detector, 500, 0x11), "通用 Ctrl 未命中");
        });

        Test("双击 Ctrl 防抖期间快速连击不重复触发，随后恢复", delegate
        {
            var detector = new DoubleCtrlDetector();
            Check(!TapCtrl(detector, 1000) && TapCtrl(detector, 1100), "首次双击应触发");
            Check(!TapCtrl(detector, 1200) && !TapCtrl(detector, 1349), "250 毫秒内重复触发");
            Check(!TapCtrl(detector, 2000) && TapCtrl(detector, 2100), "防抖后无法再次触发");
        });
    }

    private static void TestQuickSwitch()
    {
        var dialog = new IntPtr(101);
        var explorer = new IntPtr(202);
        var switcher = new IntPtr(303);
        string source = Directory.CreateDirectory(Path.Combine(root, "原目录")).FullName;
        string target = Directory.CreateDirectory(Path.Combine(root, "目标目录")).FullName;
        Func<QuickSwitchTracker> start = delegate
        {
            var tracker = new QuickSwitchTracker();
            Check(tracker.Observe(QuickSwitchWindow.FileDialog, dialog, source, 1000) == null, "仅激活对话框不应切换");
            return tracker;
        };
        Func<QuickSwitchTracker> visit = delegate
        {
            var tracker = start();
            Check(tracker.Observe(QuickSwitchWindow.Explorer, explorer, target, 1100) == null, "返回之前不应切换");
            return tracker;
        };

        Test("快速切换 从资源管理器返回原对话框时请求目标目录", delegate
        {
            var request = visit().Observe(QuickSwitchWindow.FileDialog, dialog, source, 1200);
            Check(request != null, "未产生切换请求");
            Equal(dialog, request.Dialog);
            Equal(target, request.Path);
        });

        Test("快速切换 往返途中的任务栏和切换器不打断候选", delegate
        {
            var tracker = start();
            Check(tracker.Observe(QuickSwitchWindow.TaskbarOrSwitcher, switcher, null, 1050) == null, "任务栏误触发");
            Check(tracker.Observe(QuickSwitchWindow.Explorer, explorer, target, 1100) == null, "资源管理器误触发");
            Check(tracker.Observe(QuickSwitchWindow.TaskbarOrSwitcher, switcher, null, 1150) == null, "切换器误触发");
            var request = tracker.Observe(QuickSwitchWindow.FileDialog, dialog, source, 1200);
            Check(request != null, "过渡窗口中断了切换");
            Equal(dialog, request.Dialog);
            Equal(target, request.Path);
        });

        Test("快速切换 15 秒内有效，超过 15 秒失效", delegate
        {
            Check(visit().Observe(QuickSwitchWindow.FileDialog, dialog, source, 16000) != null, "候选过早失效");
            Check(visit().Observe(QuickSwitchWindow.FileDialog, dialog, source, 16001) == null, "过期候选误触发");
        });

        Test("快速切换 路径相同或返回其他对话框时不切换", delegate
        {
            var tracker = start();
            tracker.Observe(QuickSwitchWindow.Explorer, explorer, source.ToUpperInvariant() + @"\", 1100);
            Check(tracker.Observe(QuickSwitchWindow.FileDialog, dialog, source, 1200) == null, "重复切换到相同路径");
            Check(visit().Observe(QuickSwitchWindow.FileDialog, new IntPtr(404), source, 1200) == null, "切换到了其他对话框");
        });

        Test("快速切换 无关应用或显式重置取消待切换目录", delegate
        {
            var tracker = visit();
            Check(tracker.Observe(QuickSwitchWindow.Other, new IntPtr(505), null, 1150) == null, "其他应用误触发");
            Check(tracker.Observe(QuickSwitchWindow.FileDialog, dialog, source, 1200) == null, "无关应用未取消候选");
            tracker = visit();
            tracker.Reset();
            Check(tracker.Observe(QuickSwitchWindow.FileDialog, dialog, source, 1200) == null, "重置后仍有候选");
        });

        Test("快速切换 请求只消费一次，重复前台事件不形成循环", delegate
        {
            var tracker = visit();
            Check(tracker.Observe(QuickSwitchWindow.FileDialog, dialog, source, 1200) != null, "首次切换失败");
            Check(tracker.Observe(QuickSwitchWindow.FileDialog, dialog, source, 1250) == null, "重复发起同一请求");
            Check(tracker.Observe(QuickSwitchWindow.FileDialog, dialog, target, 1300) == null, "切换完成后再次触发");
        });
    }

    private static List<SearchHit> Search(CompactFileIndex index, string query, SearchSettings settings = null)
    {
        return SearchQueryEngine.Search(index, new LauncherState(), settings ?? new SearchSettings(), query, "all");
    }

    private static SearchHit OnlyHit(CompactFileIndex index, string query)
    {
        var results = Search(index, query);
        Equal(1, results.Count);
        return results[0];
    }

    private static void TestFileSearch()
    {
        var modified = new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc);
        Test("文件搜索 多词按 AND 匹配且忽略顺序与大小写", delegate
        {
            var index = new CompactFileIndex();
            const string target = @"C:\docs\Alpha-Beta.txt";
            index.AddEntry(target, false, modified);
            index.AddEntry(@"C:\docs\alpha.txt", false, modified);
            index.AddEntry(@"C:\docs\beta.txt", false, modified);
            Equal(target, OnlyHit(index, "beta  ALPHA").FullPath);
            Equal(0, Search(index, "alpha missing").Count);
        });

        Test("文件搜索 中文名称返回高亮位置，拼音首字母匹配同一文件", delegate
        {
            var index = new CompactFileIndex();
            const string target = @"C:\docs\微信.txt";
            index.AddEntry(target, false, modified);
            index.AddEntry(@"C:\docs\记事本.txt", false, modified);
            var hit = OnlyHit(index, "微信");
            Equal(target, hit.FullPath);
            Equal(1, hit.MatchRanges.Length);
            Equal(0, hit.MatchRanges[0][0]);
            Equal(2, hit.MatchRanges[0][1]);
            Equal(target, OnlyHit(index, "wx").FullPath);
        });

        Test("文件搜索 中文目录毕业材料可按名称和拼音首字母定位", delegate
        {
            var index = new CompactFileIndex();
            const string target = @"C:\docs\毕业材料";
            index.AddEntry(target, true, modified);
            index.AddEntry(@"C:\docs\毕业设计", true, modified);
            var hit = OnlyHit(index, "毕业材料");
            Equal(target, hit.FullPath);
            Equal("folder", hit.Kind);
            Equal(target, OnlyHit(index, "bycl").FullPath);
        });

        Test("文件搜索 当前目录直接子项加 500，后代加 300，同前缀兄弟目录保留原分", delegate
        {
            var index = new CompactFileIndex();
            const string context = @"C:\docs\毕业材料";
            const string direct = context + @"\报告.pdf";
            const string nested = context + @"\初稿\附件\报告.pdf";
            const string sibling = @"C:\docs\毕业材料备份\报告.pdf";
            index.AddEntry(sibling, false, modified);
            index.AddEntry(nested, false, modified);
            index.AddEntry(direct, false, modified);
            var baseline = Search(index, "报告");
            var hits = SearchQueryEngine.Search(index, new LauncherState(), new SearchSettings(), "报告", "all", context);

            Equal(3, baseline.Count);
            Equal(3, hits.Count);
            Equal(direct, hits[0].FullPath);
            Equal(nested, hits[1].FullPath);
            Equal(sibling, hits[2].FullPath);
            Equal(500, hits[0].Score - baseline.Find(h => h.FullPath == direct).Score);
            Equal(300, hits[1].Score - baseline.Find(h => h.FullPath == nested).Score);
            Equal(0, hits[2].Score - baseline.Find(h => h.FullPath == sibling).Score);
        });

        Test("文件搜索 最近打开的同名文件应从第二位提升至首位", delegate
        {
            var index = new CompactFileIndex();
            index.AddEntry(@"C:\one\report.txt", false, modified);
            index.AddEntry(@"C:\two\report.txt", false, modified);
            var settings = new SearchSettings();
            var before = Search(index, "report", settings);
            Equal(2, before.Count);
            string recent = before[1].FullPath;
            Check(before[0].FullPath != recent, "同名文件应保留不同路径");
            settings.RecentOpened.Add(recent);
            var after = Search(index, "report", settings);
            Equal(2, after.Count);
            Equal(recent, after[0].FullPath);
        });

        Test("文件索引 二进制缓存校验配置指纹并还原多级中文路径", delegate
        {
            var index = new CompactFileIndex();
            int drive = index.AddEntry(-1, @"C:\docs", true, modified);
            int folder = index.AddEntry(drive, "项目", true, modified);
            index.AddEntry(folder, "预算表.xlsx", false, modified);
            string cache = Path.Combine(root, "search-index.bin");
            index.SaveBinary(cache, "roots-a");

            var loaded = new CompactFileIndex();
            Check(!loaded.TryLoadBinary(cache, "roots-b"), "不应加载配置指纹不符的索引");
            Check(loaded.Empty, "指纹不符时不应导入条目");
            Check(loaded.TryLoadBinary(cache, "roots-a"), "无法读取缓存");
            Check(!loaded.Empty, "缓存未恢复条目");
            Equal(@"C:\docs\项目\预算表.xlsx", OnlyHit(loaded, "预算表").FullPath);
        });

        Test("文件索引 增量添加、改名、删除和同路径重建立即反映在查询中", delegate
        {
            var index = new CompactFileIndex();
            const string original = @"C:\docs\draft.txt", renamed = @"C:\docs\final.txt";
            index.AddEntry(original, false, modified);
            Equal(original, OnlyHit(index, "draft").FullPath);
            Check(index.RenameEntry(original, renamed), "改名失败");
            Equal(0, Search(index, "draft").Count);
            Equal(renamed, OnlyHit(index, "final").FullPath);
            Check(index.MarkDeleted(renamed), "删除失败");
            Equal(0, Search(index, "final").Count);
            index.AddEntry(renamed, false, modified.AddHours(1));
            Equal(renamed, OnlyHit(index, "final").FullPath);
        });

        Test("文件搜索 路径片段、目录移动和递归删除", delegate
        {
            var index = new CompactFileIndex();
            int baseDir = index.AddEntry(-1, @"C:\docs", true, modified);
            int folder = index.AddEntry(baseDir, "宣传部", true, modified);
            int sub = index.AddEntry(folder, "images", true, modified);
            index.AddEntry(sub, "海报.png", false, modified);
            Equal("海报.png", OnlyHit(index, "images/海报").Name);
            Equal("海报.png", OnlyHit(index, "宣传 海报").Name);
            Check(index.RenameEntry(@"C:\docs\宣传部", @"C:\docs\宣传组"), "目录改名失败");
            Equal(@"C:\docs\宣传组\images\海报.png", OnlyHit(index, "海报").FullPath);
            Check(index.MarkDeleted(@"C:\docs\宣传组") && index.FileCount == 0, "子项未清空");
        });

        Test("文件搜索 空查询、常用应用与筛选", delegate
        {
            var index = new CompactFileIndex();
            const string path = @"C:\docs\report.pdf";
            index.AddEntry(path, false, modified);
            var settings = new SearchSettings();
            settings.RecentOpened.Add(path);
            var launcher = new LauncherState();
            var category = new CategoryItem();
            launcher.Categories.Add(category);
            category.Items.Add(new AppEntry { Name = "记事本", TargetPath = "notepad.exe" });
            category.Items.Add(new AppEntry { Name = "画图", TargetPath = "mspaint.exe", LaunchCount = 80 });
            var results = SearchQueryEngine.Search(index, launcher, settings, "", "all");
            Equal(3, results.Count);
            Equal(path, results[0].FullPath);
            Equal("画图", results[1].Name);
            Equal(2, SearchQueryEngine.Search(index, launcher, settings, "", "app").Count);
            settings.IncludeApps = false;
            Equal(1, SearchQueryEngine.Search(index, launcher, settings, "", "all").Count);
        });

        Test("文件搜索 IncludeFolders 关闭时仅返回文件", delegate
        {
            var index = new CompactFileIndex();
            index.AddEntry(@"C:\docs\archive", true, modified);
            index.AddEntry(@"C:\docs\archive.zip", false, modified);
            Equal(2, Search(index, "archive").Count);
            var files = Search(index, "archive", new SearchSettings { IncludeFolders = false });
            Equal(1, files.Count);
            Equal(@"C:\docs\archive.zip", files[0].FullPath);
        });
    }

    private static void TestDirectoryScan()
    {
        Test("目录扫描 单个根的顶层文件多于上限时仍轮询下一个根", delegate
        {
            string large = Directory.CreateDirectory(Path.Combine(root, "平铺A")).FullName;
            string small = Directory.CreateDirectory(Path.Combine(root, "平铺B")).FullName;
            string target = Directory.CreateDirectory(Path.Combine(small, "小根目录")).FullName;
            File.WriteAllText(Path.Combine(small, "乙样本.txt"), "B", Utf8);
            const int total = 12, cap = 6;
            for (int i = 0; i < total; i++)
                File.WriteAllText(Path.Combine(large, "甲样本" + i + ".txt"), "A", Utf8);

            var settings = new SearchSettings { MaxIndexedFiles = cap, CustomRoots = new List<string> { large, small } };
            var index = Win32DirectoryScanner.Scan(settings.CustomRoots, settings, CancellationToken.None);
            int fromA = Search(index, "甲样本").Count;
            int fromB = Search(index, "乙样本").Count;
            Console.WriteLine("顶层轮询 上限 {0}，A 文件 {1}/{2}，B 文件 {3}/1", cap, fromA, total, fromB);
            Equal(cap, index.FileCount);
            Equal(cap - 1, fromA);
            Equal(1, fromB);
            Equal(target, OnlyHit(index, "小根目录").FullPath);
        });

        Test("目录扫描 多根轮询与广度优先确保小根顶层目录可搜", delegate
        {
            string large = Directory.CreateDirectory(Path.Combine(root, "A")).FullName;
            string small = Directory.CreateDirectory(Path.Combine(root, "B")).FullName;
            string target = Directory.CreateDirectory(Path.Combine(small, "毕业材料")).FullName;
            File.WriteAllText(Path.Combine(target, "小根样本.txt"), "B", Utf8);
            const int branches = 4, perBranch = 12, cap = 8;
            for (int i = 0; i < branches; i++)
            {
                string leaf = Directory.CreateDirectory(Path.Combine(large, "分支" + i, "二级目录" + i)).FullName;
                for (int j = 0; j < perBranch; j++)
                    File.WriteAllText(Path.Combine(leaf, "大根样本" + j + ".txt"), "A", Utf8);
            }

            // 直接给扫描器传入低上限，复现大根耗尽名额，避免创建数万份文件。
            var settings = new SearchSettings { MaxIndexedFiles = cap, CustomRoots = new List<string> { large, small } };
            var index = Win32DirectoryScanner.Scan(settings.CustomRoots, settings, CancellationToken.None);
            int fromA = Search(index, "大根样本").Count;
            int fromB = Search(index, "小根样本").Count;
            var folders = Search(index, "毕业材料");
            Console.WriteLine("扫描公平性 上限 {0}，已索引 {1}，A 文件 {2}/{3}，B 文件 {4}/1，B 顶层目录 {5}/1",
                cap, index.FileCount, fromA, branches * perBranch, fromB, folders.Count);
            Equal(cap, index.FileCount);
            Equal(1, folders.Count);
            Equal(target, folders[0].FullPath);
            Equal(1, fromB);
            Equal(cap - 1, fromA);
            Equal(branches, Search(index, "二级目录").Count);

            settings.MaxIndexedFiles = 0;
            var unlimited = Win32DirectoryScanner.Scan(settings.CustomRoots, settings, CancellationToken.None);
            Equal(branches * perBranch + 1, unlimited.FileCount);
            Equal(target, OnlyHit(unlimited, "毕业材料").FullPath);
        });
    }

    private static void CheckSearchV3(SearchSettings settings)
    {
        Check(settings.ExplorerTypeToSearch && settings.FileDialogDock && settings.QuickSwitch, "搜索联动开关默认应开启");
        Equal(2000000, settings.MaxIndexedFiles);
        string[] additions = {
            "site-packages", "Code Cache", "GPUCache", "Crashpad", "Service Worker", "CacheStorage",
            "Temp", "tmp", ".gradle", ".m2", ".cargo", "target", ".nuget"
        };
        foreach (string name in additions)
            Check(settings.IsExcludedDirectory(name), "缺少排除目录 " + name);
        Equal(settings.ExcludeDirNames.Count, new HashSet<string>(settings.ExcludeDirNames, StringComparer.OrdinalIgnoreCase).Count);
    }

    private static void TestSearchSettings()
    {
        Test("搜索设置 默认值和排除目录按完整名称匹配", delegate
        {
            var settings = new SearchSettings();
            Check(settings.Enabled && settings.IncludeApps && settings.IncludeFolders &&
                !settings.ShowHidden && settings.CloseOnBlur, "搜索默认开关错误");
            Equal(360, settings.DoubleCtrlIntervalMs);
            Equal(40, settings.MaxResults);
            CheckSearchV3(settings);
            Check(settings.IsExcludedDirectory(".git"), "应排除 .git");
            Check(settings.IsExcludedDirectory("NODE_MODULES"), "排除目录应忽略大小写");
            Check(!settings.IsExcludedDirectory("node_modules_backup"), "不应按前缀排除目录");
        });

        Test("搜索设置 越界数值分别限制在允许的上下限", delegate
        {
            var settings = new SearchSettings { DoubleCtrlIntervalMs = 149, MaxResults = 9, MaxIndexedFiles = 49999 };
            settings.Normalize();
            Equal(150, settings.DoubleCtrlIntervalMs);
            Equal(10, settings.MaxResults);
            Equal(50000, settings.MaxIndexedFiles);
            settings.DoubleCtrlIntervalMs = 801;
            settings.MaxResults = 101;
            settings.MaxIndexedFiles = 5000001;
            settings.Normalize();
            Equal(800, settings.DoubleCtrlIntervalMs);
            Equal(100, settings.MaxResults);
            Equal(5000000, settings.MaxIndexedFiles);
            settings.MaxIndexedFiles = 0;
            settings.Normalize();
            Equal(0, settings.MaxIndexedFiles);
        });

        Test("搜索设置 v2 迁移升级旧默认上限，合并去重排除项并写回 v3", delegate
        {
            var paths = new AppPaths(Path.Combine(root, "v2"));
            paths.EnsureDirectories();
            File.WriteAllText(paths.ConfigPath,
                "{\"SchemaVersion\":2,\"Search\":{\"MaxIndexedFiles\":500000,\"ExcludeDirNames\":[\"自定义\",\"TEMP\",\"temp\"]}}", Utf8);
            var store = new AtomicConfigStore(paths);
            var migrated = store.Load();
            Equal(3, migrated.SchemaVersion);
            CheckSearchV3(migrated.Search);
            Check(migrated.Search.IsExcludedDirectory("自定义"), "迁移丢失了自定义排除项");
            var written = new JavaScriptSerializer().Deserialize<AppState>(File.ReadAllText(paths.ConfigPath, Utf8));
            Equal(3, written.SchemaVersion);
            CheckSearchV3(written.Search);

            migrated.Search.MaxIndexedFiles = 500000;
            migrated.Search.ExcludeDirNames.Clear();
            migrated.Search.ExplorerTypeToSearch = migrated.Search.FileDialogDock = migrated.Search.QuickSwitch = false;
            store.Save(migrated);
            var saved = store.Load().Search;
            Equal(500000, saved.MaxIndexedFiles);
            Equal(0, saved.ExcludeDirNames.Count);
            Check(!saved.ExplorerTypeToSearch && !saved.FileDialogDock && !saved.QuickSwitch, "v3 重新加载不应恢复默认开关");
        });

        Test("搜索设置 v2 迁移保留自定义索引上限", delegate
        {
            var state = new AppState { SchemaVersion = 2, Search = new SearchSettings { MaxIndexedFiles = 750000 } };
            state.Normalize();
            Equal(3, state.SchemaVersion);
            Equal(750000, state.Search.MaxIndexedFiles);
        });

        Test("搜索设置 清除空白与重复项，最近打开只保留前 64 项", delegate
        {
            var settings = new SearchSettings
            {
                CustomRoots = new List<string> { null, @"C:\docs", " ", @"C:\docs" },
                ExcludeDirNames = new List<string> { "", "temp", "temp" },
                RecentOpened = new List<string> { null, @"C:\docs\0.txt", " " }
            };
            for (int i = 0; i < 70; i++) settings.RecentOpened.Add(@"C:\docs\" + i + ".txt");
            settings.Normalize();
            Equal(1, settings.CustomRoots.Count);
            Equal(@"C:\docs", settings.CustomRoots[0]);
            Equal(1, settings.ExcludeDirNames.Count);
            Check(settings.IsExcludedDirectory("temp"), "自定义排除目录未生效");
            Equal(64, settings.RecentOpened.Count);
            Equal(@"C:\docs\0.txt", settings.RecentOpened[0]);
            Equal(@"C:\docs\63.txt", settings.RecentOpened[63]);
        });

        Test("手势 ToggleQuickSearch 无需附加参数", delegate
        {
            Equal("ToggleQuickSearch", GestureActionType.ToggleQuickSearch);
            Check(ShortcutParser.ValidateAction(GestureActionType.ToggleQuickSearch, null, "*"), "快速搜索动作校验失败");
        });
    }

    // 只构造预览所需的 NRBF 对象字段，避免依赖本机安装或外部数据。
    private static void WriteNrbfObject(BinaryWriter writer, int id, string type, params string[] fields)
    {
        writer.Write((byte)4); // 带成员类型的系统类
        writer.Write(id);
        writer.Write(type);
        writer.Write(fields.Length);
        foreach (string field in fields) writer.Write(field);
        for (int i = 0; i < fields.Length; i++) writer.Write((byte)2); // 对象字段
    }

    private static void WriteNrbfSingleItemList(BinaryWriter writer, int id)
    {
        WriteNrbfObject(writer, id, "List", "_size", "_items");
        writer.Write((byte)8); // 带类型的基本值
        writer.Write((byte)8); // Int32
        writer.Write(1);
        writer.Write((byte)16); // 以下对象作为数组的唯一元素
        writer.Write(id + 1);
        writer.Write(1);
    }

    private static void TestGeekDeskPreview()
    {
        Test("GeekDesk NRBF 只读预览项目内的单分类单应用样例", delegate
        {
            string path = Path.Combine(root, "sample.nrbf");
            using (var writer = new BinaryWriter(File.Create(path), Utf8))
            {
                writer.Write((byte)0); // 流头、根对象编号、头编号、主次版本
                writer.Write(1);
                writer.Write(-1);
                writer.Write(1);
                writer.Write(0);
                WriteNrbfObject(writer, 1, "Root", "menuList");
                WriteNrbfSingleItemList(writer, 2);
                WriteNrbfObject(writer, 4, "Menu", "menuName", "iconList");
                writer.Write((byte)6); // 字符串对象
                writer.Write(5);
                writer.Write("测试分类");
                WriteNrbfSingleItemList(writer, 6);
                WriteNrbfObject(writer, 8, "Icon", "name");
                writer.Write((byte)6);
                writer.Write(9);
                writer.Write("测试应用");
                writer.Write((byte)11); // 流结束
            }

            byte[] before = File.ReadAllBytes(path);
            var summary = GeekDeskNrbfReader.Preview(path);
            Equal(1, summary.Categories.Count);
            Equal("测试分类", summary.Categories[0].Name);
            Equal(1, summary.Categories[0].AppCount);
            Equal(1, summary.TotalApps);
            Check(System.Linq.Enumerable.SequenceEqual(before, File.ReadAllBytes(path)), "预览修改了源文件");
        });

        Test("GeekDesk NRBF 应拒绝非法文件头", delegate
        {
            string path = Path.Combine(root, "invalid.nrbf");
            File.WriteAllBytes(path, new byte[] { 0xFF });
            try { GeekDeskNrbfReader.Preview(path); }
            catch (InvalidDataException) { return; }
            throw new Exception("非法文件头未被拒绝");
        });
    }

    public static int Main()
    {
        string name = "Lite2alls-Test-" + Guid.NewGuid().ToString("N");
        root = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, name);
        Directory.CreateDirectory(root);
        try
        {
            TestDoubleCtrl();
            TestQuickSwitch();
            TestSearchSettings();
            TestFileSearch();
            TestDirectoryScan();
            TestGeekDeskPreview();

            Test("统一配置 默认值、归一化与 5 份滚动备份", delegate
            {
                var paths = new AppPaths(Path.Combine(root, "cfg"));
                var store = new AtomicConfigStore(paths);
                var s = DefaultStateFactory.CreateDefault();
                Check(s.Peek.Enabled && !s.Peek.CloseOnBlur && s.Peek.AutoSizeByContent && s.Peek.HtmlDefaultRendered && s.Peek.TriggerHotkey == "Space", "Peek 默认项");
                Equal(3, s.SchemaVersion);
                Check(s.Glass.WindowWidth == 940 && s.Glass.PeekWidth == 960, "Glass 默认尺寸");
                for (int i = 1; i <= 7; i++)
                {
                    s.Glass.WindowWidth = 900 + i;
                    s.Peek.TriggerHotkey = i == 7 ? "Ctrl+Space" : "Space";
                    store.Save(s);
                }
                var loaded = store.Load();
                Equal(907, loaded.Glass.WindowWidth);
                Equal("Ctrl+Space", loaded.Peek.TriggerHotkey);
                Equal(5, Directory.GetFiles(paths.BackupsDir).Length);
                var v1Paths = new AppPaths(Path.Combine(root, "v1"));
                v1Paths.EnsureDirectories();
                File.WriteAllText(v1Paths.ConfigPath, "{\"SchemaVersion\":1,\"Peek\":{\"CloseOnBlur\":true,\"TriggerHotkey\":\"Space\"}}", Utf8);
                var v1Store = new AtomicConfigStore(v1Paths);
                var migrated = v1Store.Load();
                Equal(3, migrated.SchemaVersion);
                Check(!migrated.Peek.CloseOnBlur, "v1 迁移应关闭 Peek.CloseOnBlur");
                migrated.Peek.CloseOnBlur = true;
                v1Store.Save(migrated);
                Check(v1Store.Load().Peek.CloseOnBlur, "v3 用户手动开启 CloseOnBlur 应保留");
            });

            Test("手势 全屏放行默认豁免 Chrome 且支持自定义全屏豁免名单", delegate
            {
                var state = DefaultStateFactory.CreateDefault();
                var g = state.Gesture;
                Check(!g.ShouldIgnoreFullScreen("chrome.exe"), "Chrome 全屏应启用手势");
                Check(!g.ShouldIgnoreFullScreen("Chrome.exe"), "进程名应忽略大小写");
                Check(g.ShouldIgnoreFullScreen("game.exe"), "其他全屏程序应放行右键");

                g.FullScreenAllowProcesses = null;
                state.Normalize();
                Equal(1, g.FullScreenAllowProcesses.Count);
                Equal("chrome.exe", g.FullScreenAllowProcesses[0]);

                g.FullScreenAllowProcesses = new List<string> { " Edge.exe ", "edge.exe", null, " " };
                state.Normalize();
                Equal(1, g.FullScreenAllowProcesses.Count);
                Equal("Edge.exe", g.FullScreenAllowProcesses[0]);
                Check(!g.ShouldIgnoreFullScreen("EDGE.EXE"), "自定义全屏豁免应生效");
                Check(g.ShouldIgnoreFullScreen("chrome.exe"), "自定义名单应替换默认名单");

                g.FullScreenAllowProcesses.Clear();
                state.Normalize();
                Equal(0, g.FullScreenAllowProcesses.Count);
                Check(g.ShouldIgnoreFullScreen("chrome.exe"), "清空名单后 Chrome 全屏应放行右键");
                g.IgnoreFullScreen = false;
                Check(!g.ShouldIgnoreFullScreen("game.exe"), "关闭全屏放行后应启用手势");
            });

            Test("手势 全屏判定排除桌面、普通最大化窗口及非全屏客户端", delegate
            {
                var g = DefaultStateFactory.CreateDefault().Gesture;
                const uint popup = 0x80000000u;
                const uint maximized = 0x01000000u | 0x00C00000u | 0x00040000u;
                foreach (string cls in new[] { "Progman", "WorkerW", "workerw" })
                    Check(!FullScreenPolicy.IsFullScreenWindow(cls, "explorer.exe", popup,
                        0, 0, 1920, 1080, 0, 0, 1920, 1080, false, g), cls + " 桌面应启用手势");
                Check(!FullScreenPolicy.IsFullScreenWindow("Other", "explorer.exe", popup,
                    0, 0, 1920, 1080, 0, 0, 1920, 1080, true, g), "桌面或外壳句柄应启用手势");
                Check(!FullScreenPolicy.IsFullScreenWindow("App", "app.exe", maximized,
                    0, 0, 1920, 1080, 0, 0, 1920, 1080, false, g), "普通最大化窗口应启用手势");
                Check(!FullScreenPolicy.IsFullScreenWindow("Chrome_WidgetWin_1", "LeagueClientUx.exe", popup,
                    320, 180, 1600, 900, 0, 0, 1920, 1080, false, g), "窗口化客户端应启用手势");
                Check(FullScreenPolicy.IsFullScreenWindow("Game", "League of Legends.exe", popup,
                    0, 0, 1920, 1080, 0, 0, 1920, 1080, false, g), "全屏游戏应放行右键");
                Check(!FullScreenPolicy.IsFullScreenWindow("Chrome_WidgetWin_1", "chrome.exe", popup,
                    0, 0, 1920, 1080, 0, 0, 1920, 1080, false, g), "Chrome F11 应启用手势");
                Check(FullScreenPolicy.IsSystemIgnoredClass("Shell_TrayWnd"), "应跳过任务栏");
                Check(!FullScreenPolicy.IsSystemIgnoredClass("Chrome_WidgetWin_1"), "不应跳过浏览器窗口");
                Check(FullScreenPolicy.IsFullScreenWindow("Game", popup,
                    -1921, 0, 0, 1080, -1920, 0, 0, 1080, false, true, false), "应识别左侧副屏全屏");
                g.IgnoreFullScreen = false;
                Check(!FullScreenPolicy.IsFullScreenWindow("Game", "game.exe", popup,
                    0, 0, 1920, 1080, 0, 0, 1920, 1080, false, g), "关闭全屏放行后应启用手势");
            });

            Test("手势 DTW 匹配与 QuickPeekSelected 动作校验", delegate
            {
                var s = DefaultStateFactory.CreateDefault();
                Check(ShortcutParser.ValidateAction(GestureActionType.QuickPeekSelected, null, "*"), "QuickPeekSelected 校验失败");
                var m = DtwRecognizer.Match(new[] { new Point(100, 0), new Point(50, 0), Point.Empty }, "*", s.Gesture);
                Check(m != null && m.ActionType == GestureActionType.ToggleLauncher, "LEFT 应匹配 ToggleLauncher");
            });

            Test("拼音首字母检索", delegate
            {
                Equal("wx", PinyinSearch.Initials("微信"));
                Check(PinyinSearch.Score("wx", "微信", "", "") > 0, "wx 应匹配 微信");
                Check(PinyinSearch.Score("wx", "记事本", "", "") <= 0, "wx 不应匹配 记事本");
            });

            Test("旧版 RightDesk / RightPeek 无损迁移", delegate
            {
                string rdDir = Directory.CreateDirectory(Path.Combine(root, "rd")).FullName;
                string rpDir = Directory.CreateDirectory(Path.Combine(root, "rp")).FullName;
                var rdState = DefaultStateFactory.CreateDefault();
                rdState.Launcher.Categories[0].Items.Add(new AppEntry { Name = "测试程序", TargetPath = @"C:\Windows\notepad.exe" });
                File.WriteAllText(Path.Combine(rdDir, "config.json"), new JavaScriptSerializer().Serialize(rdState), Utf8);
                File.WriteAllText(Path.Combine(rpDir, "config.json"),
                    "{\"Enabled\":true,\"TriggerHotkey\":\"Alt+Space\",\"WordPreviewMode\":\"office\",\"AutoSizeByContent\":true,\"HtmlDefaultRendered\":false,\"Glass\":{\"MaterialMode\":\"frosted\",\"WindowWidth\":1100,\"WindowHeight\":780}}", Utf8);

                var merged = DefaultStateFactory.CreateDefault();
                var r1 = LegacySuiteMigrator.ImportRightDesk(rdDir, merged, new IconCacheStore(new AppPaths(Path.Combine(root, "l2a"))), false);
                var r2 = LegacySuiteMigrator.ImportRightPeek(rpDir, merged, true);
                Equal(1, r1.AppsAdded);
                Equal("Alt+Space", merged.Peek.TriggerHotkey);
                Equal("office", merged.Peek.WordPreviewMode);
                Check(!merged.Peek.HtmlDefaultRendered && r2.GlassSettingsImported, "RightPeek 迁移状态错误");
                Equal("frosted", merged.Glass.MaterialMode);
                Equal(1100, merged.Glass.PeekWidth);
                Check(File.Exists(Path.Combine(rdDir, "config.json")) && File.Exists(Path.Combine(rpDir, "config.json")), "源文件被修改");
            });

            Test("文件分类 含 HTML 独立类型", delegate
            {
                Equal(PreviewKind.Html, FileTypeClassifier.Classify("a.html").Kind);
                Equal(PreviewKind.Html, FileTypeClassifier.Classify("b.HTM").Kind);
                Equal(PreviewKind.Image, FileTypeClassifier.Classify("c.png").Kind);
                Equal(PreviewKind.WordDocx, FileTypeClassifier.Classify("d.docx").Kind);
                Equal(PreviewKind.OfficeNative, FileTypeClassifier.Classify("e.xlsx").Kind);
            });

            Test("快捷键解析", delegate
            {
                HotkeySpec spec;
                string err;
                Check(HotkeySpec.TryParse("Space", out spec, out err) && spec.Matches(32, false, false, false, false), "Space");
                Check(!HotkeySpec.TryParse("A", out spec, out err), "应拒绝单字母 A");
            });

            Test("文本多编码读取 UTF-8 与 GB18030", delegate
            {
                string f = Path.Combine(root, "gb.txt");
                File.WriteAllText(f, "中文测试123", Encoding.GetEncoding(54936));
                var r = TextEncodingReader.Read(f);
                Equal("中文测试123", r.Text);
                Equal("GB18030", r.EncodingName);
            });

            Test("同目录自然排序切换 SiblingNavigator", delegate
            {
                string dir = Directory.CreateDirectory(Path.Combine(root, "nav")).FullName;
                File.WriteAllBytes(Path.Combine(dir, "img10.png"), new byte[] { 1 });
                File.WriteAllBytes(Path.Combine(dir, "img2.png"), new byte[] { 1 });
                File.WriteAllBytes(Path.Combine(dir, "img1.png"), new byte[] { 1 });
                var nav = new SiblingNavigator();
                Equal(3, nav.SyncToFile(Path.Combine(dir, "img1.png")).Total);
                Equal("img2.png", Path.GetFileName(nav.Step(1)));
                Equal("img10.png", Path.GetFileName(nav.Step(1)));
                Check(nav.Step(1) == null, "末项应停止");

                string parent = Directory.CreateDirectory(Path.Combine(root, "dirs")).FullName;
                string d1 = Directory.CreateDirectory(Path.Combine(parent, "dir1")).FullName;
                Directory.CreateDirectory(Path.Combine(parent, "dir10"));
                Directory.CreateDirectory(Path.Combine(parent, "dir2"));
                string hidden = Directory.CreateDirectory(Path.Combine(parent, "dirHidden")).FullName;
                File.SetAttributes(hidden, FileAttributes.Directory | FileAttributes.Hidden);
                Equal(3, nav.SyncToDirectory(d1).Total);
                Equal("dir2", Path.GetFileName(nav.Step(1)));
                Equal("dir10", Path.GetFileName(nav.Step(1)));
                Check(nav.Step(1) == null, "子目录末项应停止");
            });

            Test("同目录跟随资源管理器排序切换 SiblingNavigator", delegate
            {
                string dir = Directory.CreateDirectory(Path.Combine(root, "ordered")).FullName;
                string a = Path.Combine(dir, "a.txt"), b = Path.Combine(dir, "b.txt"), c = Path.Combine(dir, "c.txt");
                string temp = Path.Combine(dir, "~$temp.docx");
                foreach (string path in new[] { a, b, c, temp }) File.WriteAllBytes(path, new byte[0]);
                string da = Directory.CreateDirectory(Path.Combine(dir, "dirA")).FullName;
                string db = Directory.CreateDirectory(Path.Combine(dir, "dirB")).FullName;
                string dc = Directory.CreateDirectory(Path.Combine(dir, "dirC")).FullName;
                var nav = new SiblingNavigator();
                SiblingNavInfo info;
                Equal(3, nav.SyncWithOrderedPaths(c, false, new[] { c, temp, da, null, " ", "a.txt", a, a.ToUpperInvariant(), b }).Total);
                Equal(a, nav.Step(1));
                Equal(b, nav.Step(1));
                Check(nav.TrySelectExisting(a, false, out info) && info.Index == 1, "重选应保留视图顺序");
                Equal(c, nav.Step(-1));
                File.Delete(a);
                Equal(b, nav.Step(1));
                Check(nav.Step(1) == null && nav.Current.Total == 2, "删除中间项后在末尾停止");
                Equal(c, nav.Step(-1));
                File.WriteAllBytes(a, new byte[0]);
                nav.SyncWithOrderedPaths(b, false, new[] { c, b, a });
                File.Delete(a);
                Check(nav.Step(1) == null && nav.Current.Index == 1, "跳过已删除末项后保留位置");
                Equal(c, nav.Step(-1));
                File.WriteAllBytes(a, new byte[0]);
                Equal(2, nav.SyncWithOrderedPaths(temp, false, new[] { temp, c }).Total);
                Equal(0, nav.SyncWithOrderedPaths(a, false, new string[0]).Index);
                Equal(b, nav.Step(1));
                Check(!nav.TrySelectExisting(b, false, out info), "回退应清除视图顺序");
                Equal(2, nav.SyncWithOrderedPaths(c, false, new[] { b, a }).Index);
                Equal(b, nav.Step(-1));

                Equal(3, nav.SyncWithOrderedPaths(dc + "\\", true, new[] { dc, da + "/", b, db }).Total);
                Equal(da, nav.Step(1));
                Equal(db, nav.Step(1));
                string shared = Path.Combine(da, "shared.txt");
                File.WriteAllBytes(shared, new byte[0]);
                nav.SyncWithOrderedPaths(c, false, new[] { c, shared, a });
                Equal(shared, nav.Step(1));
                Check(nav.TrySelectExisting(shared, false, out info), "合并桌面应允许跨目录重选");
                Equal(a, nav.Step(1));
            });

            Test("内容自适应窗口尺寸 WindowSizePlanner", delegate
            {
                var area = new Rectangle(0, 0, 1920, 1040);
                var g = new GlassSettings { PeekWidth = 960, PeekHeight = 680 };
                Size img = WindowSizePlanner.ComputeSize(PreviewKind.Image, 400, 300, area, 1.0, g, true);
                Size pdf = WindowSizePlanner.ComputeSize(PreviewKind.Pdf, 0, 0, area, 1.0, g, true);
                Size cad = WindowSizePlanner.ComputeSize(PreviewKind.Cad, 0, 0, area, 1.0, g, true);
                Size audio = WindowSizePlanner.ComputeSize(PreviewKind.Audio, 0, 0, area, 1.0, g, true);
                Size info = WindowSizePlanner.ComputeSize(PreviewKind.InfoOnly, 0, 0, area, 1.0, g, true);
                Size fixedSz = WindowSizePlanner.ComputeSize(PreviewKind.Pdf, 0, 0, area, 1.0, g, false);
                Check(img.Width == 520 && img.Height == 420 && pdf.Height >= 900 && cad.Width >= 1000 &&
                    audio.Width == 540 && audio.Height == 470 && info.Width == 660 && info.Height == 560 &&
                    fixedSz.Width == 960, "尺寸计算异常");
            });

            Test("CAD 离线解析 DWG (PNG/DIB/无缩略图) 与 DXF", delegate
            {
                byte[] sentinel = { 0x1F, 0x25, 0x6D, 0x07, 0xD4, 0x36, 0x28, 0x28, 0x9D, 0x57, 0xCA, 0x3F, 0x9D, 0x44, 0x10, 0x2B };
                byte[] samplePng;
                byte[] sampleDib;
                using (var bmp = new Bitmap(8, 6, System.Drawing.Imaging.PixelFormat.Format24bppRgb))
                {
                    using (var g = Graphics.FromImage(bmp)) g.Clear(Color.CornflowerBlue);
                    using (var msPng = new MemoryStream())
                    {
                        bmp.Save(msPng, System.Drawing.Imaging.ImageFormat.Png);
                        samplePng = msPng.ToArray();
                    }
                    using (var msBmp = new MemoryStream())
                    {
                        bmp.Save(msBmp, System.Drawing.Imaging.ImageFormat.Bmp);
                        byte[] rawBmp = msBmp.ToArray();
                        sampleDib = new byte[rawBmp.Length - 14];
                        Buffer.BlockCopy(rawBmp, 14, sampleDib, 0, sampleDib.Length);
                    }
                }

                string dwgPngPath = Path.Combine(root, "png.dwg");
                using (var ms = new MemoryStream())
                using (var bw = new BinaryWriter(ms))
                {
                    bw.Write(Encoding.ASCII.GetBytes("AC1032"));
                    bw.Write(new byte[7]);
                    bw.Write((uint)64);
                    bw.Write(new byte[64 - 17]);
                    bw.Write(sentinel);
                    bw.Write((uint)(9 + samplePng.Length));
                    bw.Write((byte)1);
                    uint imgStart = (uint)(64 + 16 + 5 + 9);
                    bw.Write((byte)6);
                    bw.Write(imgStart);
                    bw.Write((uint)samplePng.Length);
                    bw.Write(samplePng);
                    File.WriteAllBytes(dwgPngPath, ms.ToArray());
                }
                CadPreviewResult rPng = CadPreviewParser.Parse(dwgPngPath);
                Check(rPng.HasPreview && rPng.Format == "DWG" && rPng.Version.Contains("AC1032") &&
                    rPng.Width == 8 && rPng.Height == 6 && rPng.ImageDataUrl.StartsWith("data:image/png;base64,"), "DWG PNG 解析失败");

                string dwgDibPath = Path.Combine(root, "dib.dwg");
                using (var ms = new MemoryStream())
                using (var bw = new BinaryWriter(ms))
                {
                    bw.Write(Encoding.ASCII.GetBytes("AC1018"));
                    bw.Write(new byte[7]);
                    bw.Write((uint)64);
                    bw.Write(new byte[64 - 17]);
                    bw.Write(sentinel);
                    bw.Write((uint)(9 + sampleDib.Length));
                    bw.Write((byte)1);
                    uint imgStart = (uint)(64 + 16 + 5 + 9);
                    bw.Write((byte)2);
                    bw.Write(imgStart);
                    bw.Write((uint)sampleDib.Length);
                    bw.Write(sampleDib);
                    File.WriteAllBytes(dwgDibPath, ms.ToArray());
                }
                CadPreviewResult rDib = CadPreviewParser.Parse(dwgDibPath);
                Check(rDib.HasPreview && rDib.Version.Contains("AC1018") && rDib.Width == 8 && rDib.Height == 6, "DWG DIB 解析失败");

                string dwgNonePath = Path.Combine(root, "none.dwg");
                byte[] none = new byte[32];
                Buffer.BlockCopy(Encoding.ASCII.GetBytes("AC1027"), 0, none, 0, 6);
                File.WriteAllBytes(dwgNonePath, none);
                CadPreviewResult rNone = CadPreviewParser.Parse(dwgNonePath);
                Check(!rNone.HasPreview && rNone.Version.Contains("AC1027") && !string.IsNullOrEmpty(rNone.Notice), "无缩略图 DWG 状态错误");

                string dxfPath = Path.Combine(root, "sample.dxf");
                File.WriteAllText(dxfPath,
                    "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nWALL\n62\n1\n10\n0\n20\n0\n11\n10\n21\n0\n" +
                    "0\nCIRCLE\n8\nDOOR\n62\n3\n10\n5\n20\n5\n40\n2\n" +
                    "0\nARC\n8\nDOOR\n62\n4\n10\n0\n20\n0\n40\n3\n50\n0\n51\n90\n" +
                    "0\nLWPOLYLINE\n8\nGRID\n70\n1\n10\n0\n20\n0\n10\n10\n20\n0\n10\n10\n20\n10\n0\nENDSEC\n0\nEOF\n", Utf8);
                CadPreviewResult rDxf = CadPreviewParser.Parse(dxfPath);
                Check(rDxf.HasPreview && rDxf.Format == "DXF" && rDxf.EntityCount == 4 && rDxf.LayerCount == 3 &&
                    rDxf.SvgMarkup.Contains("<svg") && rDxf.SvgMarkup.Contains("<line") && rDxf.SvgMarkup.Contains("<circle") &&
                    rDxf.SvgMarkup.Contains("<path") && rDxf.SvgMarkup.Contains("<polygon"), "DXF 矢量解析失败");
            });

            Test("目录浏览与统计", delegate
            {
                string dir = Directory.CreateDirectory(Path.Combine(root, "fld")).FullName;
                File.WriteAllBytes(Path.Combine(dir, "a.txt"), new byte[12]);
                Directory.CreateDirectory(Path.Combine(dir, "sub"));
                var list = FolderInspector.InspectDirect(dir, "name", false);
                Check(list.Items.Count == 2 && list.Items[0].IsDirectory, "目录应置顶");
                var stats = FolderInspector.ComputeStats(dir, CancellationToken.None);
                Equal(1, stats.TotalFiles);
                Equal(12L, stats.TotalBytes);
            });

            Test("资源管理器本文件夹实时匹配置顶去重与外部回退", delegate
            {
                string dir = Directory.CreateDirectory(Path.Combine(root, "exp_local")).FullName;
                string otherDir = Directory.CreateDirectory(Path.Combine(root, "exp_other")).FullName;
                string localFile = Path.Combine(dir, "照片_001.jpg");
                string otherFile = Path.Combine(otherDir, "照片_002.jpg");
                string nestedDir = Directory.CreateDirectory(Path.Combine(dir, "nested")).FullName;
                File.WriteAllBytes(localFile, new byte[4]);
                File.WriteAllBytes(otherFile, new byte[4]);
                File.WriteAllBytes(Path.Combine(nestedDir, "照片_003.jpg"), new byte[4]);

                var direct = Win32DirectoryScanner.ListDirectEntries(dir, false);
                Check(direct.Count == 2 && direct.Exists(e => e.Name == "照片_001.jpg") &&
                    direct.Exists(e => e.Name == "nested" && e.IsDirectory), "ListDirectEntries 应仅返回直接子项");

                var idx = new CompactFileIndex();
                idx.AddEntry(localFile, false, DateTime.UtcNow);
                idx.AddEntry(otherFile, false, DateTime.UtcNow);

                var hits = SearchQueryEngine.Search(idx, null, new SearchSettings(), "照片", "all", dir, direct, CancellationToken.None);
                Check(hits.Count == 2 && hits[0].Name == "照片_001.jpg" && hits[0].InCurrentFolder &&
                    hits[1].Name == "照片_002.jpg" && !hits[1].InCurrentFolder, "本文件夹命中应置顶并去重");

                var pyHits = SearchQueryEngine.Search(idx, null, new SearchSettings(), "zp", "file", dir, direct, CancellationToken.None);
                Check(pyHits.Count >= 1 && pyHits[0].Name == "照片_001.jpg" && pyHits[0].InCurrentFolder, "本文件夹拼音首字母应命中");

                var fallbackHits = SearchQueryEngine.Search(idx, null, new SearchSettings(), "002", "file", dir, direct, CancellationToken.None);
                Check(fallbackHits.Count == 1 && fallbackHits[0].Name == "照片_002.jpg" && !fallbackHits[0].InCurrentFolder,
                    "本文件夹无匹配时应回退全局结果并标记为外部");
            });

            Test("在线更新 SemVer 解析与比较", delegate
            {
                Version v;
                Check(UpdateLogic.TryParseSemVer("v1.2.3", out v) && v.Major == 1 && v.Minor == 2 && v.Build == 3, "带 v 前缀解析失败");
                Check(UpdateLogic.TryParseSemVer("1.2", out v) && v.Build == 0, "两段版本号补零失败");
                Check(!UpdateLogic.TryParseSemVer("bad", out v) && !UpdateLogic.TryParseSemVer("1.-2.0", out v), "应拒绝非法版本号");
                Check(UpdateLogic.IsNewer("v1.10.0", "1.2.0"), "1.10.0 应大于 1.2.0");
                Check(!UpdateLogic.IsNewer("v1.2.0", "1.2.0"), "同版本不应提示更新");
                Check(!UpdateLogic.IsNewer("v1.1.9", "1.2.0"), "旧版本不应提示更新");
            });

            Test("在线更新 SHA-256 提取与镜像地址校验", delegate
            {
                string sha = "3A945B896E6DF4B8CA366E1587CC6630DC1589D744F99DB3E4567E342BE04FAE";
                Equal(sha, UpdateLogic.ExtractSha256("- SHA-256：`" + sha.ToLowerInvariant() + "`"));
                Equal(sha, UpdateLogic.ExtractSha256("SHA256: " + sha));
                Check(UpdateLogic.ExtractSha256("无校验码") == null, "无校验码应返回 null");
                Equal("https://mirror.example.com/", UpdateLogic.NormalizeMirrorPrefix("mirror.example.com", false));
                Check(UpdateLogic.NormalizeMirrorPrefix("ftp://bad.host", true) == "", "silentFallback 应清空非法协议");
                bool rejected = false;
                try { UpdateLogic.NormalizeMirrorPrefix("javascript:alert(1)", false); }
                catch (ArgumentException) { rejected = true; }
                Check(rejected, "应拒绝非 http/https 镜像协议");
                Check(UpdateLogic.IsAllowedOfficialHost(new Uri(AppVersion.LatestReleaseApiUrl)), "官方 API 主机应受信任");
                Check(!UpdateLogic.IsAllowedOfficialHost(new Uri("https://evil.example.com/file.zip")), "应拒绝非官方主机");
                Equal("https://mirror.example.com/" + AppVersion.LatestReleaseApiUrl,
                    UpdateLogic.BuildRequestUrl(AppVersion.LatestReleaseApiUrl, "mirror.example.com"));
            });

            Test("在线更新 Zip 安全解压、ZipSlip 拦截与校验", delegate
            {
                string upDir = Directory.CreateDirectory(Path.Combine(root, "upd")).FullName;
                string goodZip = Path.Combine(upDir, "good.zip");
                using (var archive = System.IO.Compression.ZipFile.Open(goodZip, System.IO.Compression.ZipArchiveMode.Create))
                {
                    foreach (string entryName in new[] {
                        "Lite2alls/Lite2alls.exe",
                        "Lite2alls/Microsoft.Web.WebView2.Core.dll",
                        "Lite2alls/Microsoft.Web.WebView2.WinForms.dll",
                        "Lite2alls/WebView2Loader.dll",
                        "Lite2alls/web/index.html",
                        "Lite2alls/web/peek.html",
                        "Lite2alls/web/search.html" })
                    {
                        var entry = archive.CreateEntry(entryName);
                        using (var writer = new StreamWriter(entry.Open())) writer.Write("ok");
                    }
                }
                string extracted = UpdateLogic.SafeExtractZip(goodZip, Path.Combine(upDir, "stage"));
                string err;
                Check(UpdateLogic.ValidateStagedPayload(extracted, out err), "合法更新包校验失败: " + err);
                Equal(64, UpdateLogic.ComputeFileSha256(goodZip).Length);

                string badZip = Path.Combine(upDir, "evil.zip");
                using (var archive = System.IO.Compression.ZipFile.Open(badZip, System.IO.Compression.ZipArchiveMode.Create))
                {
                    var entry = archive.CreateEntry("../escape.txt");
                    using (var writer = new StreamWriter(entry.Open())) writer.Write("bad");
                }
                bool blocked = false;
                try { UpdateLogic.SafeExtractZip(badZip, Path.Combine(upDir, "evil-stage")); }
                catch (InvalidDataException) { blocked = true; }
                Check(blocked, "应拦截 ZipSlip 路径穿越");
            });

            Test("在线更新 设置归一化与中文路径替换脚本", delegate
            {
                var st = new AppState();
                st.Update.MirrorPrefix = "invalid host with spaces";
                st.Normalize();
                Equal("", st.Update.MirrorPrefix);
                string script = UpdateLogic.BuildApplyScript(1234, @"F:\杂\Lite2alls's", @"C:\stage\Lite2alls",
                    @"C:\stage", @"C:\dl.zip", @"C:\log.txt", @"C:\done.txt", "1.2.0");
                Check(script.Contains(@"'F:\杂\Lite2alls''s'") && script.Contains("Rollback failed") &&
                    script.Contains("$markerPath"), "替换脚本应安全转义单引号与中文路径并含回滚逻辑");
            });
        }
        finally
        {
            if (Directory.Exists(root)) Directory.Delete(root, true);
        }
        Console.WriteLine("TOTAL {0}  PASS {1}  FAIL {2}", passed + failed, passed, failed);
        return failed == 0 ? 0 : 1;
    }
}
