using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;
using System.IO.Compression;
using System.Text;

namespace Lite2alls.App
{
    internal static class ScreenshotSamples
    {
        private static readonly Encoding Utf8 = new UTF8Encoding(false);

        // 仅供截图和自测使用。调用方为每次运行提供独立的空目录。
        internal static void Create(string root)
        {
            Directory.CreateDirectory(root);
            string png = Path.Combine(root, "sample.png");
            DrawLandscape(png);
            string gallery = Path.Combine(root, "Gallery");
            Directory.CreateDirectory(gallery);
            DrawLandscape(Path.Combine(gallery, "01_mountain.png"));
            DrawSunset(Path.Combine(gallery, "02_sunset.png"));
            DrawOcean(Path.Combine(gallery, "10_ocean.png"));
            File.WriteAllText(Path.Combine(root, "demo.html"), DemoHtml, Utf8);
            File.WriteAllText(Path.Combine(root, "floorplan.dxf"), FloorplanDxf, Utf8);
            File.WriteAllText(Path.Combine(root, "README.md"), Markdown, Utf8);
            File.WriteAllText(Path.Combine(root, "Sample.cs"), Code, Utf8);
            WriteReport(Path.Combine(root, "report.docx"), png);

            // 仅用本地样例构造可搜索的中英文文件名。
            string album = Directory.CreateDirectory(Path.Combine(root, "暮色湖畔")).FullName;
            File.Copy(Path.Combine(gallery, "02_sunset.png"), Path.Combine(album, "暮色湖畔 · 日落.png"));
            File.Copy(Path.Combine(root, "report.docx"), Path.Combine(album, "暮色勘景报告.docx"));
            File.Copy(Path.Combine(root, "README.md"), Path.Combine(album, "暮色湖畔 · 影像手记.md"));
            File.Copy(Path.Combine(root, "demo.html"), Path.Combine(album, "暮色湖畔 · 季度回顾.html"));

            string folder = Path.Combine(root, "SampleFolder");
            foreach (string name in new[] { "01 原始素材", "02 调色方案", "03 导出图集" })
                Directory.CreateDirectory(Path.Combine(folder, name));
            foreach (string file in new[] { "README.md", "Sample.cs", "sample.png", "report.docx" })
                File.Copy(Path.Combine(root, file), Path.Combine(folder, file));
            File.WriteAllText(Path.Combine(folder, "配色.json"),
                "{\"sky\":\"#4944A0\",\"sunset\":\"#FF8D79\",\"lake\":\"#395EAF\"}", Utf8);
            File.WriteAllText(Path.Combine(folder, "拍摄记录.csv"),
                "时间,地点,焦距\r\n17:20,湖心岛,35 mm\r\n17:45,栈桥,50 mm\r\n18:10,西岸,24 mm\r\n", Utf8);
        }

        internal static void PopulateSyntheticBackdrop(BackdropCapture capture, Rectangle bounds)
        {
            using (var bmp = new Bitmap(bounds.Width, bounds.Height, PixelFormat.Format32bppArgb))
            using (Graphics g = Graphics.FromImage(bmp))
            {
                g.SmoothingMode = SmoothingMode.AntiAlias;
                using (var bg = new LinearGradientBrush(new Point(0, 0), new Point(bounds.Width, bounds.Height),
                    Color.FromArgb(196, 222, 250), Color.FromArgb(248, 214, 214)))
                    g.FillRectangle(bg, 0, 0, bounds.Width, bounds.Height);
                using (var path = new GraphicsPath())
                {
                    path.AddEllipse(-180, -140, 1280, 920);
                    using (var fill = new PathGradientBrush(path))
                    {
                        fill.CenterColor = Color.FromArgb(190, 108, 206, 240);
                        fill.SurroundColors = new[] { Color.FromArgb(0, 108, 206, 240) };
                        g.FillPath(fill, path);
                    }
                }
                using (var path = new GraphicsPath())
                {
                    path.AddEllipse(bounds.Width - 1100, bounds.Height - 900, 1380, 1120);
                    using (var fill = new PathGradientBrush(path))
                    {
                        fill.CenterColor = Color.FromArgb(195, 174, 152, 248);
                        fill.SurroundColors = new[] { Color.FromArgb(0, 174, 152, 248) };
                        g.FillPath(fill, path);
                    }
                }
                BitmapData bits = bmp.LockBits(new Rectangle(0, 0, bounds.Width, bounds.Height),
                    ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
                try
                {
                    byte[] raw = new byte[bounds.Width * bounds.Height * 4];
                    System.Runtime.InteropServices.Marshal.Copy(bits.Scan0, raw, 0, raw.Length);
                    capture.SetSyntheticScreen(raw, bounds);
                }
                finally { bmp.UnlockBits(bits); }
            }
        }

        private const string FloorplanDxf = @"0
SECTION
2
ENTITIES
0
LWPOLYLINE
8
WALLS
62
7
70
1
10
0
20
0
10
160
20
0
10
160
20
100
10
0
20
100
0
LINE
8
WALLS
62
7
10
92
20
0
11
92
21
100
0
LINE
8
WALLS
62
7
10
0
20
52
11
92
21
52
0
ARC
8
DOORS
62
3
10
92
20
18
40
18
50
0
51
90
0
LINE
8
DOORS
62
3
10
92
20
18
11
110
21
18
0
CIRCLE
8
FIXTURES
62
4
10
44
20
76
40
14
0
CIRCLE
8
FIXTURES
62
4
10
126
20
50
40
18
0
LWPOLYLINE
8
GRID
62
8
70
0
10
10
20
10
10
80
20
10
10
80
20
42
10
10
20
42
10
10
20
10
0
LINE
8
DIMENSIONS
62
2
10
0
20
-12
11
160
21
-12
0
LINE
8
DIMENSIONS
62
2
10
0
20
-15
11
0
21
-9
0
LINE
8
DIMENSIONS
62
2
10
160
20
-15
11
160
21
-9
0
ENDSEC
0
EOF
";

        private const string DemoHtml = @"<!doctype html>
<html lang='zh-CN'>
<head>
<meta charset='utf-8'>
<title>Lite2alls 视觉规范示例</title>
<style>
  * { box-sizing: border-box; margin: 0; }
  body { font: 14px/1.6 'Segoe UI', 'Microsoft YaHei UI', sans-serif; color: #152033;
    background: linear-gradient(145deg, #f3f7ff 0%, #f9f5ff 52%, #eefaf8 100%); padding: 36px; min-height: 100vh; }
  .wrap { max-width: 780px; margin: 0 auto; }
  .hero { background: #fff; border-radius: 22px; padding: 32px; box-shadow: 0 12px 36px rgba(18, 42, 82, .08);
    border: 1px solid rgba(30, 62, 120, .08); margin-bottom: 20px; }
  .badge { display: inline-flex; align-items: center; gap: 6px; padding: 4px 12px; border-radius: 99px;
    background: #e6f2ff; color: #0b63cc; font-size: 12px; font-weight: 600; margin-bottom: 14px; }
  h1 { font-size: 28px; letter-spacing: -.4px; margin-bottom: 10px; }
  p { color: #475569; }
  .grid { display: grid; grid-template-columns: repeat(3, 1fr); gap: 16px; }
  .card { background: #fff; border-radius: 18px; padding: 20px; border: 1px solid rgba(30, 62, 120, .07);
    box-shadow: 0 8px 24px rgba(18, 42, 82, .05); }
  .kpi { font-size: 26px; font-weight: 700; color: #0b63cc; margin: 6px 0 4px; }
  .label { font-size: 12px; color: #64748b; }
  #js-status { margin-top: 18px; padding: 10px 14px; border-radius: 12px; background: #ecfdf5;
    color: #047857; font-weight: 600; font-size: 13px; display: inline-block; }
</style>
</head>
<body>
  <div class='wrap'>
    <section class='hero'>
      <span class='badge'>HTML 默认渲染预览 · 沙箱隔离</span>
      <h1>暮色湖畔 · 季度视觉回顾</h1>
      <p>右上角可在「渲染」与「源码」视图间实时切换。脚本仅在无同源权限的独立沙箱中运行，无法访问宿主接口或本地文件。</p>
      <div id='js-status'>等待脚本检测...</div>
    </section>
    <div class='grid'>
      <div class='card'><div class='label'>精选样片</div><div class='kpi'>24 张</div><p>支持方向键快速翻页</p></div>
      <div class='card'><div class='label'>响应耗时</div><div class='kpi'>&lt; 15 ms</div><p>进程内自然排序切换</p></div>
      <div class='card'><div class='label'>窗口策略</div><div class='kpi'>自适应</div><p>图片轻巧 · 文档宽敞</p></div>
    </div>
  </div>
  <script>
    document.getElementById('js-status').textContent = '✓ 沙箱内脚本运行正常（已隔离宿主权限）';
  </script>
</body>
</html>";

        private static void DrawSunset(string file)
        {
            using (var image = new Bitmap(960, 640, PixelFormat.Format24bppRgb))
            using (Graphics g = Graphics.FromImage(image))
            {
                using (var sky = new LinearGradientBrush(new Point(0, 0), new Point(0, 640),
                    Color.FromArgb(46, 54, 128), Color.FromArgb(255, 168, 122)))
                    g.FillRectangle(sky, 0, 0, 960, 640);
                using (var sun = new SolidBrush(Color.FromArgb(255, 240, 195)))
                    g.FillEllipse(sun, 370, 210, 220, 220);
                image.Save(file, ImageFormat.Png);
            }
        }

        private static void DrawOcean(string file)
        {
            using (var image = new Bitmap(960, 640, PixelFormat.Format24bppRgb))
            using (Graphics g = Graphics.FromImage(image))
            {
                using (var sky = new LinearGradientBrush(new Point(0, 0), new Point(0, 640),
                    Color.FromArgb(142, 214, 248), Color.FromArgb(28, 72, 146)))
                    g.FillRectangle(sky, 0, 0, 960, 640);
                using (var sun = new SolidBrush(Color.FromArgb(255, 255, 242)))
                    g.FillEllipse(sun, 180, 110, 130, 130);
                image.Save(file, ImageFormat.Png);
            }
        }

        private const string Markdown = @"# 暮色湖畔 · 影像手记

**湖光系列** · 第 03 辑　 /　*日落前后的五十分钟*

> 太阳落到山脊时，湖面还留着一道金色的光。等风停下来，再按一次快门。

## 取景计划

| 时刻 | 机位 | 焦距 | 画面重点 |
| --- | --- | --- | --- |
| 17:20 | 湖心岛 | 35 mm | 远山的轮廓 |
| 17:45 | 栈桥 | 50 mm | 落日与倒影 |
| 18:10 | 西岸 | 24 mm | 暮色中的松林 |

## 后期笔记

- 保留天空从 **蓝紫** 到 **珊瑚橙** 的自然过渡。
- 导出时使用 `sRGB` 色彩空间，长边设为 `1440 px`。

```json
{
  ""series"": ""Lake at Dusk"",
  ""palette"": [""#4944A0"", ""#FF8D79"", ""#395EAF""]
}
```
";

        private const string Code = @"using System;
using System.Drawing;

namespace LakeAtDusk
{
    public static class Palette
    {
        // 在天光和晚霞之间平滑过渡。
        public static Color Sky(double height)
        {
            var twilight = Color.FromArgb(73, 68, 160);
            var sunset = Color.FromArgb(255, 141, 121);
            double t = Math.Max(0, Math.Min(1, height));
            t = t * t * (3 - 2 * t);

            return Color.FromArgb(
                Blend(twilight.R, sunset.R, t),
                Blend(twilight.G, sunset.G, t),
                Blend(twilight.B, sunset.B, t));
        }

        private static int Blend(int from, int to, double t)
        {
            return (int)Math.Round(from + (to - from) * t);
        }
    }
}
";

        private static void DrawLandscape(string file)
        {
            using (var image = new Bitmap(1440, 810, PixelFormat.Format24bppRgb))
            using (Graphics g = Graphics.FromImage(image))
            {
                g.SmoothingMode = SmoothingMode.AntiAlias;
                using (var sky = new LinearGradientBrush(new Point(0, 0), new Point(0, 500),
                    Color.Empty, Color.Empty))
                {
                    sky.InterpolationColors = new ColorBlend {
                        Positions = new[] { 0f, .42f, .78f, 1f },
                        Colors = new[] { Color.FromArgb(73, 68, 160), Color.FromArgb(199, 105, 166),
                            Color.FromArgb(255, 141, 121), Color.FromArgb(255, 207, 139) }
                    };
                    g.FillRectangle(sky, 0, 0, 1440, 500);
                }
                using (var sun = new SolidBrush(Color.FromArgb(255, 241, 182)))
                    g.FillEllipse(sun, 832, 235, 212, 212);
                using (var birds = new Pen(Color.FromArgb(54, 44, 101), 4))
                    foreach (Point p in new[] { new Point(380, 193), new Point(450, 159), new Point(474, 217) })
                    {
                        g.DrawArc(birds, p.X - 20, p.Y, 22, 14, 210, 135);
                        g.DrawArc(birds, p.X, p.Y, 22, 14, 195, 135);
                    }

                // 保持山脊与湖面的交界平直，利用多层曲线形成远近层次。
                Ridge(g, 500, Color.FromArgb(166, 90, 154), 345, 210, 340, 390, 318, 425, 465, 325, 384, 259, 295);
                Ridge(g, 500, Color.FromArgb(108, 71, 151), 261, 330, 390, 445, 389, 423, 475, 422, 431, 365, 320);
                Ridge(g, 500, Color.FromArgb(65, 57, 132), 360, 382, 438, 420, 467, 482, 497, 477, 465, 430, 395);
                using (var lake = new LinearGradientBrush(new Point(0, 500), new Point(0, 810),
                    Color.FromArgb(255, 159, 148), Color.FromArgb(57, 94, 175)))
                    g.FillRectangle(lake, 0, 500, 1440, 310);
                var random = new Random(17);
                using (var light = new SolidBrush(Color.FromArgb(165, 255, 226, 150)))
                    for (int y = 502; y < 810; y += random.Next(3, 10))
                    {
                        int width = random.Next(15, 145) * (850 - y) / 350;
                        g.FillEllipse(light, 938 - width / 2 + random.Next(-30, 31), y, width, 3);
                    }
                Ridge(g, 810, Color.FromArgb(43, 46, 110), 455, 525, 612, 663, 727, 758, 790, 701, 650, 587, 536);
                Ridge(g, 810, Color.FromArgb(23, 28, 74), 550, 593, 694, 713, 764, 793, 804, 771, 722, 698, 604);
                image.Save(file, ImageFormat.Png);
            }
        }

        private static void Ridge(Graphics g, int bottom, Color color, params int[] heights)
        {
            var points = new Point[heights.Length];
            for (int i = 0; i < points.Length; i++)
                points[i] = new Point(i * 1440 / (points.Length - 1), heights[i]);
            using (var path = new GraphicsPath())
            using (var brush = new SolidBrush(color))
            {
                path.AddCurve(points);
                path.AddLine(1440, bottom, 0, bottom);
                path.CloseFigure();
                g.FillPath(brush, path);
            }
        }

        private static void AddXml(ZipArchive archive, string path, string xml)
        {
            using (var writer = new StreamWriter(archive.CreateEntry(path).Open(), Utf8))
                writer.Write(xml);
        }

        private static void WriteReport(string file, string png)
        {
            using (var stream = File.Open(file, FileMode.CreateNew))
            using (var archive = new ZipArchive(stream, ZipArchiveMode.Create))
            {
                AddXml(archive, "[Content_Types].xml", @"
<Types xmlns='http://schemas.openxmlformats.org/package/2006/content-types'>
  <Default Extension='rels' ContentType='application/vnd.openxmlformats-package.relationships+xml'/>
  <Default Extension='png' ContentType='image/png'/>
  <Override PartName='/word/document.xml' ContentType='application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml'/>
  <Override PartName='/word/numbering.xml' ContentType='application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml'/>
</Types>");
                AddXml(archive, "_rels/.rels", @"
<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'>
  <Relationship Id='rId1' Type='http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument' Target='word/document.xml'/>
</Relationships>");
                AddXml(archive, "word/_rels/document.xml.rels", @"
<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'>
  <Relationship Id='rId1' Type='http://schemas.openxmlformats.org/officeDocument/2006/relationships/image' Target='media/lake.png'/>
  <Relationship Id='rId2' Type='http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering' Target='numbering.xml'/>
</Relationships>");
                AddXml(archive, "word/numbering.xml", @"
<w:numbering xmlns:w='http://schemas.openxmlformats.org/wordprocessingml/2006/main'>
  <w:abstractNum w:abstractNumId='0'>
    <w:lvl w:ilvl='0'><w:start w:val='1'/><w:numFmt w:val='decimal'/><w:lvlText w:val='%1.'/></w:lvl>
  </w:abstractNum>
  <w:num w:numId='1'><w:abstractNumId w:val='0'/></w:num>
</w:numbering>");
                AddXml(archive, "word/document.xml", Document);
                using (var source = File.OpenRead(png))
                using (Stream target = archive.CreateEntry("word/media/lake.png", CompressionLevel.NoCompression).Open())
                    source.CopyTo(target);
            }
        }

        private const string Document = @"
<w:document xmlns:w='http://schemas.openxmlformats.org/wordprocessingml/2006/main'
 xmlns:r='http://schemas.openxmlformats.org/officeDocument/2006/relationships'
 xmlns:wp='http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing'
 xmlns:a='http://schemas.openxmlformats.org/drawingml/2006/main'
 xmlns:pic='http://schemas.openxmlformats.org/drawingml/2006/picture'>
 <w:body>
  <w:p><w:pPr><w:outlineLvl w:val='0'/></w:pPr>
   <w:r><w:rPr><w:b/><w:sz w:val='40'/></w:rPr><w:t>暮色湖畔 · 勘景报告</w:t></w:r>
  </w:p>
  <w:p>
   <w:r><w:rPr><w:b/></w:rPr><w:t>湖光系列</w:t></w:r>
   <w:r><w:t xml:space='preserve'>　/　第三辑　</w:t></w:r>
   <w:r><w:rPr><w:i/></w:rPr><w:t>Lake at Dusk</w:t></w:r>
  </w:p>
  <w:p><w:r><w:t>日落前后，西岸的山脊逐渐隐入蓝紫色的天光。栈桥尽头可以同时拍到落日和湖面的倒影。</w:t></w:r></w:p>
  <w:tbl>
   <w:tblPr><w:tblW w:type='pct' w:w='5000'/></w:tblPr>
   <w:tblGrid><w:gridCol w:w='2400'/><w:gridCol w:w='2400'/><w:gridCol w:w='3600'/></w:tblGrid>
   <w:tr>
    <w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>时刻</w:t></w:r></w:p></w:tc>
    <w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>机位</w:t></w:r></w:p></w:tc>
    <w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>推荐镜头</w:t></w:r></w:p></w:tc>
   </w:tr>
   <w:tr>
    <w:tc><w:p><w:r><w:t>17:45</w:t></w:r></w:p></w:tc>
    <w:tc><w:p><w:r><w:t>栈桥</w:t></w:r></w:p></w:tc>
    <w:tc><w:p><w:r><w:t>50 mm 定焦</w:t></w:r></w:p></w:tc>
   </w:tr>
   <w:tr>
    <w:tc><w:p><w:r><w:t>18:10</w:t></w:r></w:p></w:tc>
    <w:tc><w:p><w:r><w:t>西岸</w:t></w:r></w:p></w:tc>
    <w:tc><w:p><w:r><w:t>24 mm 广角</w:t></w:r></w:p></w:tc>
   </w:tr>
  </w:tbl>
  <w:p><w:pPr><w:numPr><w:ilvl w:val='0'/><w:numId w:val='1'/></w:numPr></w:pPr>
   <w:r><w:t>提前抵达栈桥，确认落日与山谷的位置。</w:t></w:r>
  </w:p>
  <w:p><w:pPr><w:numPr><w:ilvl w:val='0'/><w:numId w:val='1'/></w:numPr></w:pPr>
   <w:r><w:t>转场西岸，保留远山与近景的层次。</w:t></w:r>
  </w:p>
  <w:p><w:r><w:drawing><wp:inline>
   <wp:extent cx='5120640' cy='2880360'/><wp:docPr id='1' name='暮色湖畔'/>
   <a:graphic><a:graphicData uri='http://schemas.openxmlformats.org/drawingml/2006/picture'>
    <pic:pic>
     <pic:nvPicPr><pic:cNvPr id='0' name='lake.png'/><pic:cNvPicPr/></pic:nvPicPr>
     <pic:blipFill><a:blip r:embed='rId1'/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
     <pic:spPr>
      <a:xfrm><a:off x='0' y='0'/><a:ext cx='5120640' cy='2880360'/></a:xfrm>
      <a:prstGeom prst='rect'><a:avLst/></a:prstGeom>
     </pic:spPr>
    </pic:pic>
   </a:graphicData></a:graphic>
  </wp:inline></w:drawing></w:r></w:p>
 </w:body>
</w:document>";
    }
}
