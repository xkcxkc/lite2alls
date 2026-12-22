using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Globalization;
using System.IO;
using System.Text;

namespace Lite2alls.Core
{
    public static class CadPreviewParser
    {
        private static readonly byte[] OdaPreviewSentinel = new byte[]
        {
            0x1F, 0x25, 0x6D, 0x07, 0xD4, 0x36, 0x28, 0x28,
            0x9D, 0x57, 0xCA, 0x3F, 0x9D, 0x44, 0x10, 0x2B
        };

        private const int MaxDxfBytes = 32 * 1024 * 1024;
        private const int MaxDxfEntities = 150000;
        private const int MaxPreviewImageBytes = 16 * 1024 * 1024;

        public static CadPreviewResult Parse(string path)
        {
            string ext = (Path.GetExtension(path) ?? "").ToLowerInvariant();
            if (ext == ".dwg") return ParseDwg(path);
            if (ext == ".dxf") return ParseDxf(path);
            return new CadPreviewResult
            {
                Format = ext.TrimStart('.').ToUpperInvariant(),
                HasPreview = false,
                Notice = "不支持的 CAD 格式"
            };
        }

        public static string DescribeDwgVersion(string code)
        {
            switch (code)
            {
                case "AC1032": return "AutoCAD 2018–2025 (AC1032)";
                case "AC1027": return "AutoCAD 2013–2017 (AC1027)";
                case "AC1024": return "AutoCAD 2010–2012 (AC1024)";
                case "AC1021": return "AutoCAD 2007–2009 (AC1021)";
                case "AC1018": return "AutoCAD 2004–2006 (AC1018)";
                case "AC1015": return "AutoCAD 2000–2002 (AC1015)";
                case "AC1014": return "AutoCAD R14 (AC1014)";
                case "AC1012": return "AutoCAD R13 (AC1012)";
                case "AC1009": return "AutoCAD R11/R12 (AC1009)";
                default: return string.IsNullOrEmpty(code) ? "未知版本" : code;
            }
        }

        private static bool IsPngMagic(byte[] data)
        {
            return data != null && data.Length >= 24 &&
                data[0] == 0x89 && data[1] == 0x50 && data[2] == 0x4E && data[3] == 0x47 &&
                data[4] == 0x0D && data[5] == 0x0A && data[6] == 0x1A && data[7] == 0x0A;
        }

        private static bool TryReadPngDimensions(byte[] png, out int width, out int height)
        {
            width = 0;
            height = 0;
            if (!IsPngMagic(png)) return false;
            width = (png[16] << 24) | (png[17] << 16) | (png[18] << 8) | png[19];
            height = (png[20] << 24) | (png[21] << 16) | (png[22] << 8) | png[23];
            return width > 0 && height > 0;
        }

        private static bool TryConvertDibToPng(byte[] dib, out byte[] png, out int width, out int height)
        {
            png = null;
            width = 0;
            height = 0;
            if (dib == null || dib.Length < 40) return false;
            int biSize = BitConverter.ToInt32(dib, 0);
            if (biSize < 40 || biSize > dib.Length) return false;
            int biWidth = BitConverter.ToInt32(dib, 4);
            int biHeight = BitConverter.ToInt32(dib, 8);
            ushort biBitCount = BitConverter.ToUInt16(dib, 14);
            uint biCompression = BitConverter.ToUInt32(dib, 16);
            uint biClrUsed = BitConverter.ToUInt32(dib, 32);
            if (biWidth <= 0 || biHeight == 0 || biWidth > 16384 || Math.Abs((long)biHeight) > 16384) return false;

            long paletteColors = biClrUsed;
            if (paletteColors == 0 && biBitCount > 0 && biBitCount <= 8)
                paletteColors = 1L << biBitCount;
            long maskBytes = (biCompression == 3 && biSize == 40) ? 12 : 0;
            long pixelOffset = 14L + biSize + paletteColors * 4L + maskBytes;
            if (pixelOffset < 54 || pixelOffset >= 14L + dib.Length) return false;

            byte[] bmp = new byte[14 + dib.Length];
            bmp[0] = (byte)'B';
            bmp[1] = (byte)'M';
            Buffer.BlockCopy(BitConverter.GetBytes(bmp.Length), 0, bmp, 2, 4);
            Buffer.BlockCopy(BitConverter.GetBytes((int)pixelOffset), 0, bmp, 10, 4);
            Buffer.BlockCopy(dib, 0, bmp, 14, dib.Length);

            try
            {
                using (var input = new MemoryStream(bmp, false))
                using (var img = new Bitmap(input))
                using (var output = new MemoryStream())
                {
                    width = img.Width;
                    height = img.Height;
                    img.Save(output, ImageFormat.Png);
                    png = output.ToArray();
                    return png.Length > 0;
                }
            }
            catch (Exception) { return false; }
        }

        private static bool MatchSentinel(byte[] buffer)
        {
            if (buffer == null || buffer.Length < OdaPreviewSentinel.Length) return false;
            for (int i = 0; i < OdaPreviewSentinel.Length; i++)
                if (buffer[i] != OdaPreviewSentinel[i]) return false;
            return true;
        }

        public static CadPreviewResult ParseDwg(string path)
        {
            var result = new CadPreviewResult { Format = "DWG", HasPreview = false };
            try
            {
                using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                {
                    if (fs.Length < 20)
                    {
                        result.Notice = "DWG 文件过小或已损坏";
                        return result;
                    }
                    byte[] header = new byte[20];
                    if (ReadExact(fs, header, 0, 20) < 20)
                    {
                        result.Notice = "无法读取 DWG 文件头";
                        return result;
                    }
                    string sig = Encoding.ASCII.GetString(header, 0, 6);
                    result.Version = DescribeDwgVersion(sig);
                    uint previewOffset = BitConverter.ToUInt32(header, 0x0D);
                    if (previewOffset == 0 || (long)previewOffset + 21 > fs.Length)
                    {
                        result.Notice = "此 DWG 未内嵌缩略图（可能在保存时关闭了 THUMBSAVE）";
                        return result;
                    }

                    fs.Position = previewOffset;
                    byte[] sentinel = new byte[16];
                    if (ReadExact(fs, sentinel, 0, 16) < 16 || !MatchSentinel(sentinel))
                    {
                        result.Notice = "此 DWG 未包含标准预览缩略图段";
                        return result;
                    }

                    byte[] metaBuf = new byte[5];
                    if (ReadExact(fs, metaBuf, 0, 5) < 5)
                    {
                        result.Notice = "DWG 预览段元数据不完整";
                        return result;
                    }
                    int count = metaBuf[4];
                    if (count <= 0 || count > 32)
                    {
                        result.Notice = "此 DWG 未内嵌可用缩略图";
                        return result;
                    }

                    long pngStart = 0, pngSize = 0;
                    long dibStart = 0, dibSize = 0;
                    for (int i = 0; i < count; i++)
                    {
                        byte[] rec = new byte[9];
                        if (ReadExact(fs, rec, 0, 9) < 9) break;
                        byte code = rec[0];
                        uint start = BitConverter.ToUInt32(rec, 1);
                        uint size = BitConverter.ToUInt32(rec, 5);
                        if (size == 0 || size > MaxPreviewImageBytes || (long)start + size > fs.Length) continue;
                        if (code == 6 && pngSize == 0) { pngStart = start; pngSize = size; }
                        else if (code == 2 && dibSize == 0) { dibStart = start; dibSize = size; }
                    }

                    if (pngSize > 0)
                    {
                        fs.Position = pngStart;
                        byte[] png = new byte[pngSize];
                        if (ReadExact(fs, png, 0, png.Length) == png.Length && IsPngMagic(png))
                        {
                            int w, h;
                            TryReadPngDimensions(png, out w, out h);
                            result.Width = w;
                            result.Height = h;
                            result.ImageDataUrl = "data:image/png;base64," + Convert.ToBase64String(png);
                            result.HasPreview = true;
                            return result;
                        }
                    }

                    if (dibSize > 0)
                    {
                        fs.Position = dibStart;
                        byte[] dib = new byte[dibSize];
                        if (ReadExact(fs, dib, 0, dib.Length) == dib.Length)
                        {
                            byte[] png;
                            int w, h;
                            if (TryConvertDibToPng(dib, out png, out w, out h))
                            {
                                result.Width = w;
                                result.Height = h;
                                result.ImageDataUrl = "data:image/png;base64," + Convert.ToBase64String(png);
                                result.HasPreview = true;
                                return result;
                            }
                        }
                    }

                    result.Notice = "此 DWG 仅包含版本信息，未内嵌 PNG/BMP 缩略图";
                    return result;
                }
            }
            catch (Exception ex)
            {
                result.Notice = "读取 DWG 失败：" + ex.Message;
                return result;
            }
        }

        private static int ReadExact(Stream stream, byte[] buffer, int offset, int count)
        {
            int total = 0;
            while (total < count)
            {
                int n = stream.Read(buffer, offset + total, count - total);
                if (n <= 0) break;
                total += n;
            }
            return total;
        }

        private struct BoundsBox
        {
            public double MinX, MinY, MaxX, MaxY;
            public bool Valid;
            public void Expand(double x, double y)
            {
                if (double.IsNaN(x) || double.IsInfinity(x) || double.IsNaN(y) || double.IsInfinity(y)) return;
                if (!Valid) { MinX = MaxX = x; MinY = MaxY = y; Valid = true; }
                else
                {
                    if (x < MinX) MinX = x;
                    if (x > MaxX) MaxX = x;
                    if (y < MinY) MinY = y;
                    if (y > MaxY) MaxY = y;
                }
            }
        }

        private sealed class DxfEntity
        {
            public string Type = "";
            public string Layer = "0";
            public int Color = 7;
            public bool Closed;
            public double X1, Y1, X2, Y2, X3, Y3, X4, Y4;
            public double Radius, StartAngle, EndAngle, Ratio;
            public bool Has3, Has4;
            public List<PointD> Points = new List<PointD>();
        }

        private struct PointD
        {
            public double X, Y;
            public PointD(double x, double y) { X = x; Y = y; }
        }

        private static string AciColor(int aci)
        {
            switch (aci)
            {
                case 1: return "#ef4444";
                case 2: return "#eab308";
                case 3: return "#22c55e";
                case 4: return "#06b6d4";
                case 5: return "#3b82f6";
                case 6: return "#d946ef";
                case 7: return "currentColor";
                case 8: return "#94a3b8";
                case 9: return "#cbd5e1";
                case 30: return "#f97316";
                case 40: return "#f59e0b";
                case 140: return "#0ea5e9";
                case 150: return "#6366f1";
                case 210: return "#ec4899";
                default: return aci > 0 && aci < 256 ? "#60a5fa" : "currentColor";
            }
        }

        private static string Fmt(double v)
        {
            return v.ToString("0.###", CultureInfo.InvariantCulture);
        }

        private static double ParseDouble(string s)
        {
            double v;
            return double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out v) ? v : 0;
        }

        private static int ParseInt(string s)
        {
            int v;
            return int.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out v) ? v : 0;
        }

        private static void ExpandEntityBounds(DxfEntity e, ref BoundsBox box)
        {
            switch (e.Type)
            {
                case "LINE":
                    box.Expand(e.X1, -e.Y1);
                    box.Expand(e.X2, -e.Y2);
                    break;
                case "LWPOLYLINE":
                case "POLYLINE":
                    for (int i = 0; i < e.Points.Count; i++) box.Expand(e.Points[i].X, -e.Points[i].Y);
                    break;
                case "CIRCLE":
                case "ARC":
                    box.Expand(e.X1 - e.Radius, -(e.Y1 - e.Radius));
                    box.Expand(e.X1 + e.Radius, -(e.Y1 + e.Radius));
                    break;
                case "ELLIPSE":
                    double maj = Math.Sqrt(e.X2 * e.X2 + e.Y2 * e.Y2);
                    double min = maj * Math.Max(0.05, Math.Abs(e.Ratio));
                    double ext = Math.Max(maj, min);
                    box.Expand(e.X1 - ext, -(e.Y1 - ext));
                    box.Expand(e.X1 + ext, -(e.Y1 + ext));
                    break;
                case "POINT":
                    box.Expand(e.X1, -e.Y1);
                    break;
                case "SOLID":
                case "3DFACE":
                    box.Expand(e.X1, -e.Y1);
                    box.Expand(e.X2, -e.Y2);
                    if (e.Has3) box.Expand(e.X3, -e.Y3);
                    if (e.Has4) box.Expand(e.X4, -e.Y4);
                    break;
            }
        }

        private static void AppendEntitySvg(StringBuilder sb, DxfEntity e, double strokeW)
        {
            string color = AciColor(e.Color);
            string attrs = " stroke=\"" + color + "\" stroke-width=\"" + Fmt(strokeW) + "\" fill=\"none\"";
            switch (e.Type)
            {
                case "LINE":
                    sb.Append("<line x1=\"").Append(Fmt(e.X1)).Append("\" y1=\"").Append(Fmt(-e.Y1))
                        .Append("\" x2=\"").Append(Fmt(e.X2)).Append("\" y2=\"").Append(Fmt(-e.Y2))
                        .Append("\"").Append(attrs).Append("/>");
                    break;
                case "LWPOLYLINE":
                case "POLYLINE":
                    if (e.Points.Count < 2) break;
                    sb.Append(e.Closed ? "<polygon points=\"" : "<polyline points=\"");
                    for (int i = 0; i < e.Points.Count; i++)
                    {
                        if (i > 0) sb.Append(' ');
                        sb.Append(Fmt(e.Points[i].X)).Append(',').Append(Fmt(-e.Points[i].Y));
                    }
                    sb.Append("\"").Append(attrs).Append("/>");
                    break;
                case "CIRCLE":
                    if (e.Radius <= 0) break;
                    sb.Append("<circle cx=\"").Append(Fmt(e.X1)).Append("\" cy=\"").Append(Fmt(-e.Y1))
                        .Append("\" r=\"").Append(Fmt(e.Radius)).Append("\"").Append(attrs).Append("/>");
                    break;
                case "ARC":
                    if (e.Radius <= 0) break;
                    double delta = e.EndAngle - e.StartAngle;
                    while (delta <= 0) delta += 360.0;
                    while (delta > 360.0) delta -= 360.0;
                    double a0 = e.StartAngle * Math.PI / 180.0;
                    double a1 = e.EndAngle * Math.PI / 180.0;
                    double sx = e.X1 + e.Radius * Math.Cos(a0);
                    double sy = -(e.Y1 + e.Radius * Math.Sin(a0));
                    double ex = e.X1 + e.Radius * Math.Cos(a1);
                    double ey = -(e.Y1 + e.Radius * Math.Sin(a1));
                    int largeArc = delta > 180.0 ? 1 : 0;
                    sb.Append("<path d=\"M ").Append(Fmt(sx)).Append(' ').Append(Fmt(sy))
                        .Append(" A ").Append(Fmt(e.Radius)).Append(' ').Append(Fmt(e.Radius))
                        .Append(" 0 ").Append(largeArc).Append(" 0 ")
                        .Append(Fmt(ex)).Append(' ').Append(Fmt(ey))
                        .Append("\"").Append(attrs).Append("/>");
                    break;
                case "ELLIPSE":
                    double rx = Math.Sqrt(e.X2 * e.X2 + e.Y2 * e.Y2);
                    double ry = rx * Math.Max(0.01, Math.Abs(e.Ratio));
                    if (rx <= 0 || ry <= 0) break;
                    double rotDeg = -Math.Atan2(e.Y2, e.X2) * 180.0 / Math.PI;
                    sb.Append("<ellipse cx=\"").Append(Fmt(e.X1)).Append("\" cy=\"").Append(Fmt(-e.Y1))
                        .Append("\" rx=\"").Append(Fmt(rx)).Append("\" ry=\"").Append(Fmt(ry))
                        .Append("\" transform=\"rotate(").Append(Fmt(rotDeg)).Append(' ')
                        .Append(Fmt(e.X1)).Append(' ').Append(Fmt(-e.Y1)).Append(")\"").Append(attrs).Append("/>");
                    break;
                case "POINT":
                    sb.Append("<circle cx=\"").Append(Fmt(e.X1)).Append("\" cy=\"").Append(Fmt(-e.Y1))
                        .Append("\" r=\"").Append(Fmt(strokeW * 1.4)).Append("\" fill=\"").Append(color).Append("\" stroke=\"none\"/>");
                    break;
                case "SOLID":
                case "3DFACE":
                    sb.Append("<polygon points=\"")
                        .Append(Fmt(e.X1)).Append(',').Append(Fmt(-e.Y1)).Append(' ')
                        .Append(Fmt(e.X2)).Append(',').Append(Fmt(-e.Y2));
                    if (e.Has3) sb.Append(' ').Append(Fmt(e.X3)).Append(',').Append(Fmt(-e.Y3));
                    if (e.Has4) sb.Append(' ').Append(Fmt(e.X4)).Append(',').Append(Fmt(-e.Y4));
                    sb.Append("\"").Append(attrs).Append(" fill=\"").Append(color).Append("\" fill-opacity=\"0.12\"/>");
                    break;
            }
        }

        private static bool IsBinaryDxf(string path)
        {
            using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
            {
                byte[] buf = new byte[Math.Min(22, (int)fs.Length)];
                int n = fs.Read(buf, 0, buf.Length);
                if (n >= 18)
                {
                    string prefix = Encoding.ASCII.GetString(buf, 0, 18);
                    if (prefix == "AutoCAD Binary DXF") return true;
                }
            }
            return false;
        }

        public static CadPreviewResult ParseDxf(string path)
        {
            var result = new CadPreviewResult { Format = "DXF", Version = "ASCII DXF", HasPreview = false };
            try
            {
                FileInfo info = new FileInfo(path);
                if (!info.Exists) { result.Notice = "DXF 文件不存在"; return result; }
                if (info.Length > MaxDxfBytes) { result.Notice = "DXF 文件超过 32 MB，已跳过矢量解析（可切换源码查看）"; return result; }
                if (IsBinaryDxf(path)) { result.Version = "Binary DXF"; result.Notice = "暂不支持二进制 DXF 矢量解析"; return result; }

                var entities = new List<DxfEntity>();
                var layerSet = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                bool inEntities = false;
                bool expectSectionName = false;
                bool inPolyline = false;
                DxfEntity current = null;
                DxfEntity activePoly = null;
                double pendingX = 0;
                bool hasPendingX = false;

                using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                using (var reader = new StreamReader(fs, Encoding.UTF8, true))
                {
                    string codeLine;
                    while ((codeLine = reader.ReadLine()) != null)
                    {
                        string valLine = reader.ReadLine();
                        if (valLine == null) break;
                        int code = ParseInt(codeLine.Trim());
                        string val = valLine.Trim();

                        if (code == 0)
                        {
                            if (hasPendingX && current != null && current.Type == "LWPOLYLINE")
                            {
                                current.Points.Add(new PointD(pendingX, 0));
                                hasPendingX = false;
                            }
                            if (current != null && !inPolyline)
                            {
                                if (entities.Count < MaxDxfEntities) entities.Add(current);
                                current = null;
                            }

                            if (val == "SECTION") { expectSectionName = true; continue; }
                            if (val == "ENDSEC")
                            {
                                if (inEntities) break;
                                inEntities = false;
                                expectSectionName = false;
                                continue;
                            }
                            if (!inEntities) continue;

                            if (val == "SEQEND")
                            {
                                if (activePoly != null && entities.Count < MaxDxfEntities) entities.Add(activePoly);
                                activePoly = null;
                                inPolyline = false;
                                current = null;
                                continue;
                            }
                            if (val == "VERTEX" && inPolyline && activePoly != null)
                            {
                                current = new DxfEntity { Type = "VERTEX" };
                                continue;
                            }
                            if (val == "POLYLINE")
                            {
                                activePoly = new DxfEntity { Type = "POLYLINE" };
                                inPolyline = true;
                                current = activePoly;
                                continue;
                            }
                            if (entities.Count >= MaxDxfEntities) break;
                            if (val == "LINE" || val == "LWPOLYLINE" || val == "CIRCLE" ||
                                val == "ARC" || val == "ELLIPSE" || val == "POINT" ||
                                val == "SOLID" || val == "3DFACE")
                            {
                                current = new DxfEntity { Type = val };
                            }
                            else
                            {
                                current = null;
                            }
                            continue;
                        }

                        if (expectSectionName && code == 2)
                        {
                            expectSectionName = false;
                            inEntities = string.Equals(val, "ENTITIES", StringComparison.OrdinalIgnoreCase);
                            continue;
                        }
                        if (!inEntities || current == null) continue;

                        if (inPolyline && current.Type == "VERTEX")
                        {
                            if (code == 10) current.X1 = ParseDouble(val);
                            else if (code == 20)
                            {
                                current.Y1 = ParseDouble(val);
                                activePoly.Points.Add(new PointD(current.X1, current.Y1));
                            }
                            continue;
                        }

                        switch (code)
                        {
                            case 8:
                                current.Layer = val;
                                if (!string.IsNullOrEmpty(val)) layerSet.Add(val);
                                break;
                            case 62:
                                current.Color = ParseInt(val);
                                break;
                            case 70:
                                if ((ParseInt(val) & 1) != 0) current.Closed = true;
                                break;
                            case 10:
                                if (current.Type == "LWPOLYLINE")
                                {
                                    pendingX = ParseDouble(val);
                                    hasPendingX = true;
                                }
                                else current.X1 = ParseDouble(val);
                                break;
                            case 20:
                                if (current.Type == "LWPOLYLINE" && hasPendingX)
                                {
                                    current.Points.Add(new PointD(pendingX, ParseDouble(val)));
                                    hasPendingX = false;
                                }
                                else current.Y1 = ParseDouble(val);
                                break;
                            case 11: current.X2 = ParseDouble(val); break;
                            case 21: current.Y2 = ParseDouble(val); break;
                            case 12: current.X3 = ParseDouble(val); current.Has3 = true; break;
                            case 22: current.Y3 = ParseDouble(val); current.Has3 = true; break;
                            case 13: current.X4 = ParseDouble(val); current.Has4 = true; break;
                            case 23: current.Y4 = ParseDouble(val); current.Has4 = true; break;
                            case 40:
                                if (current.Type == "ELLIPSE") current.Ratio = ParseDouble(val);
                                else current.Radius = ParseDouble(val);
                                break;
                            case 50: current.StartAngle = ParseDouble(val); break;
                            case 51: current.EndAngle = ParseDouble(val); break;
                        }
                    }
                }
                if (current != null && !inPolyline && entities.Count < MaxDxfEntities) entities.Add(current);
                if (activePoly != null && entities.Count < MaxDxfEntities) entities.Add(activePoly);

                BoundsBox box = new BoundsBox();
                for (int i = 0; i < entities.Count; i++) ExpandEntityBounds(entities[i], ref box);
                result.EntityCount = entities.Count;
                result.Layers.AddRange(layerSet);
                result.Layers.Sort(StringComparer.OrdinalIgnoreCase);
                result.LayerCount = result.Layers.Count;

                if (!box.Valid || entities.Count == 0)
                {
                    result.Notice = "未在 DXF 的 ENTITIES 段中发现可绘制的 2D 图元";
                    return result;
                }

                double w = Math.Max(0.001, box.MaxX - box.MinX);
                double h = Math.Max(0.001, box.MaxY - box.MinY);
                double pad = Math.Max(w, h) * 0.05;
                double vx = box.MinX - pad, vy = box.MinY - pad, vw = w + pad * 2, vh = h + pad * 2;
                double strokeW = Math.Max(0.001, Math.Max(vw, vh) / 550.0);

                var sb = new StringBuilder(entities.Count * 64 + 256);
                sb.Append("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"")
                    .Append(Fmt(vx)).Append(' ').Append(Fmt(vy)).Append(' ')
                    .Append(Fmt(vw)).Append(' ').Append(Fmt(vh))
                    .Append("\" preserveAspectRatio=\"xMidYMid meet\" stroke-linecap=\"round\" stroke-linejoin=\"round\">");
                for (int i = 0; i < entities.Count; i++) AppendEntitySvg(sb, entities[i], strokeW);
                sb.Append("</svg>");

                result.SvgMarkup = sb.ToString();
                result.Width = 1200;
                result.Height = Math.Max(400, Math.Min(1200, (int)Math.Round(1200.0 * vh / vw)));
                result.HasPreview = true;
                return result;
            }
            catch (Exception ex)
            {
                result.Notice = "读取 DXF 失败：" + ex.Message;
                return result;
            }
        }
    }
}
