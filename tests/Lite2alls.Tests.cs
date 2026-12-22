using System;
using System.Drawing;
using System.IO;
using System.Text;
using System.Threading;
using System.Web.Script.Serialization;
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

    public static int Main()
    {
        string name = "Lite2alls-Test-" + Guid.NewGuid().ToString("N");
        root = Path.Combine(Path.GetTempPath(), name);
        Directory.CreateDirectory(root);
        try
        {
            Test("统一配置 默认值、归一化与 5 份滚动备份", delegate
            {
                var paths = new AppPaths(Path.Combine(root, "cfg"));
                var store = new AtomicConfigStore(paths);
                var s = DefaultStateFactory.CreateDefault();
                Check(s.Peek.Enabled && !s.Peek.CloseOnBlur && s.Peek.AutoSizeByContent && s.Peek.HtmlDefaultRendered && s.Peek.TriggerHotkey == "Space", "Peek 默认项");
                Check(s.SchemaVersion == 2 && s.Glass.WindowWidth == 940 && s.Glass.PeekWidth == 960, "Glass 默认尺寸");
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
                Equal(2, migrated.SchemaVersion);
                Check(!migrated.Peek.CloseOnBlur, "v1 迁移应关闭 Peek.CloseOnBlur");
                migrated.Peek.CloseOnBlur = true;
                v1Store.Save(migrated);
                Check(v1Store.Load().Peek.CloseOnBlur, "v2 用户手动开启 CloseOnBlur 应保留");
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

            Test("GeekDesk NRBF 只读解析", delegate
            {
                string dataPath = @"D:\geekdesk\Data";
                if (!File.Exists(dataPath)) return;
                var summary = GeekDeskNrbfReader.Preview(dataPath);
                Check(summary.Categories.Count > 0 && summary.TotalApps > 0, "未解析出分类或应用");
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
        }
        finally
        {
            if (Directory.Exists(root)) Directory.Delete(root, true);
        }
        Console.WriteLine("TOTAL {0}  PASS {1}  FAIL {2}", passed + failed, passed, failed);
        return failed == 0 ? 0 : 1;
    }
}
