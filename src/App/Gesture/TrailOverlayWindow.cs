using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Windows.Forms;
using Lite2alls.Core;

namespace Lite2alls.App
{

    // 使用同一块预乘透明度位图供 GDI+ 绘制和系统合成，避免逐帧复制整块屏幕。
    internal abstract class LayeredOverlay : NativeWindow, IDisposable
    {
        private IntPtr dc, dib, previous;
        private Bitmap surface;
        private bool visible;

        protected LayeredOverlay()
        {
            CreateHandle(new CreateParams {
                Style = unchecked((int)0x80000000),
                // 不激活、分层、工具窗口、穿透鼠标、置顶。
                ExStyle = 0x08000000 | 0x80000 | 0x80 | 0x20 | 0x08
            });
        }

        protected static Color ParseColor(string hex, bool matched)
        {
            int rgb;
            if (hex != null && hex.Length == 7 && hex[0] == '#' &&
                int.TryParse(hex.Substring(1), System.Globalization.NumberStyles.HexNumber,
                    System.Globalization.CultureInfo.InvariantCulture, out rgb))
                return Color.FromArgb(255, Color.FromArgb(rgb));
            return matched ? Color.FromArgb(245, 158, 66) : Color.FromArgb(148, 163, 184);
        }

        private void Allocate(Size size)
        {
            if (surface != null && surface.Width >= size.Width && surface.Height >= size.Height) return;
            Release();
            int width = (size.Width + 127) & ~127, height = (size.Height + 63) & ~63;
            var header = new Win32Interop.BitmapHeader {
                Size = 40, Width = width, Height = -height, Planes = 1, Bits = 32
            };
            dc = Win32Interop.CreateCompatibleDC(IntPtr.Zero);
            if (dc == IntPtr.Zero) throw new Win32Exception();
            IntPtr pixels;
            dib = Win32Interop.CreateDIBSection(dc, ref header, 0, out pixels, IntPtr.Zero, 0);
            if (dib == IntPtr.Zero || pixels == IntPtr.Zero) throw new Win32Exception();
            previous = Win32Interop.SelectObject(dc, dib);
            if (previous == IntPtr.Zero) throw new Win32Exception();
            surface = new Bitmap(width, height, width * 4, PixelFormat.Format32bppPArgb, pixels);
        }

        private Rectangle lastInk;

        protected void PaintFrame(Rectangle area, Action<Graphics> render, Rectangle? ink = null)
        {
            if (area.Width <= 0 || area.Height <= 0) { Hide(); return; }
            Size size = area.Size;
            Allocate(size);
            using (Graphics g = Graphics.FromImage(surface))
            {
                if (!ink.HasValue || lastInk.IsEmpty) g.Clear(Color.Transparent);
                else
                {
                    // 扩展 +16px 清除区域，彻底杜绝抗锯齿光晕残留像素。
                    Rectangle clearRect = Rectangle.Inflate(lastInk, 16, 16);
                    clearRect.Intersect(new Rectangle(0, 0, surface.Width, surface.Height));
                    g.CompositingMode = CompositingMode.SourceCopy;
                    g.FillRectangle(Brushes.Transparent, clearRect);
                    g.CompositingMode = CompositingMode.SourceOver;
                }
                lastInk = ink.GetValueOrDefault();
                g.SmoothingMode = SmoothingMode.AntiAlias;
                g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                render(g);
            }
            Point dest = area.Location, src = Point.Empty;
            uint blend = 0x01FF0000;
            if (!Win32Interop.UpdateLayeredWindow(Handle, IntPtr.Zero, ref dest, ref size,
                dc, ref src, 0, ref blend, 2)) throw new Win32Exception();
            if (!visible) Win32Interop.ShowLayer(Handle, 4);
            visible = true;
        }

        private void Release()
        {
            if (surface != null) surface.Dispose();
            surface = null;
            lastInk = Rectangle.Empty;
            if (previous != IntPtr.Zero) Win32Interop.SelectObject(dc, previous);
            if (dib != IntPtr.Zero) Win32Interop.DeleteObject(dib);
            if (dc != IntPtr.Zero) Win32Interop.DeleteDC(dc);
            dc = dib = previous = IntPtr.Zero;
        }

        public virtual void Hide()
        {
            if (visible) Win32Interop.ShowLayer(Handle, 0);
            visible = false;
            Release();
        }

        public void Dispose()
        {
            Hide();
            if (Handle != IntPtr.Zero) DestroyHandle();
        }
    }

    internal sealed class TrailOverlayWindow : LayeredOverlay
    {
        private static double DistanceSquared(PointF a, PointF b)
        {
            double x = a.X - b.X, y = a.Y - b.Y;
            return x * x + y * y;
        }

        private static PointF Control(PointF edge, PointF vertex)
        {
            return new PointF((edge.X + 2 * vertex.X) / 3, (edge.Y + 2 * vertex.Y) / 3);
        }

        private static void Stroke(Graphics g, GraphicsPath path, Color color, float width)
        {
            using (var pen = new Pen(color, width))
            {
                pen.LineJoin = LineJoin.Round;
                pen.StartCap = pen.EndCap = LineCap.Round;
                g.DrawPath(pen, path);
            }
        }

        internal void Render(IList<PointF> raw, GestureSettings settings, bool matched)
        {
            if (raw.Count < 2) return;
            float width = (float)settings.TrailWidth;
            Color color = ParseColor(matched ? settings.TrailColor : settings.FailColor, matched);
            // 仅过滤显示用的点，识别器仍使用原始轨迹。坐标允许位于主屏左侧或上方。
            var points = new List<PointF>(raw.Count) { raw[0] };
            float left = raw[0].X, right = left, top = raw[0].Y, bottom = top;
            for (int i = 1; i < raw.Count; i++)
            {
                PointF p = raw[i];
                double d = DistanceSquared(points[points.Count - 1], p);
                if (d == 0 || (i < raw.Count - 1 && d < 2.8 * 2.8)) continue;
                points.Add(p);
                left = Math.Min(left, p.X);
                top = Math.Min(top, p.Y);
                right = Math.Max(right, p.X);
                bottom = Math.Max(bottom, p.Y);
            }
            if (points.Count < 2) { Hide(); return; }
            int pad = (int)Math.Ceiling(width * 6 + 8);
            Rectangle area = SystemInformation.VirtualScreen;
            Rectangle ink = Rectangle.FromLTRB((int)left - pad, (int)top - pad, (int)right + pad, (int)bottom + pad);
            ink.Intersect(area);
            ink.Offset(-area.X,-area.Y);
            using (var path = new GraphicsPath())
            {
                PointF prev = points[0], end = points[points.Count - 1];
                for (int i = 1; i < points.Count - 1; i++)
                {
                    PointF a = points[i - 1], b = points[i], c = points[i + 1];
                    PointF next = new PointF((b.X + c.X) * .5f, (b.Y + c.Y) * .5f);
                    // 保留折返尖角，其余用等价三次控制点绘制二次贝塞尔曲线。
                    if ((b.X - a.X) * (c.X - b.X) + (b.Y - a.Y) * (c.Y - b.Y) <= 0)
                    {
                        path.AddLine(prev, b);
                        path.AddLine(b, next);
                    }
                    else path.AddBezier(prev, Control(prev, b), Control(next, b), next);
                    prev = next;
                }
                path.AddLine(prev, end);
                PaintFrame(area, g => {
                    g.TranslateTransform(-area.X, -area.Y);
                    Stroke(g, path, Color.FromArgb(18, color), width * 3 + 5);
                    Stroke(g, path, Color.FromArgb(38, color), width * 2 + 2);
                    Stroke(g, path, Color.FromArgb(78, color), width + 2);
                    Stroke(g, path, color, width);
                    Stroke(g, path, Color.FromArgb(142, Color.White), Math.Max(.6f, width * .32f));
                    int k = points.Count - 2;
                    while (k > 0 && DistanceSquared(points[k], end) < width * width * 16) k--;
                    float length = (float)Math.Sqrt(DistanceSquared(points[k], end));
                    if (length < 2) return;
                    float dx = (end.X - points[k].X) / length, dy = (end.Y - points[k].Y) / length;
                    float len = Math.Min(width * 4.6f, length + width), half = len * .39f;
                    float x = end.X - dx * len, y = end.Y - dy * len;
                    using (var brush = new SolidBrush(color))
                        g.FillPolygon(brush, new[] {
                            new PointF(end.X + dx * width * .6f, end.Y + dy * width * .6f),
                            new PointF(x - dy * half, y + dx * half),
                            new PointF(x + dx * len * .18f, y + dy * len * .18f),
                            new PointF(x + dy * half, y - dx * half)
                        });
                }, ink);
            }
        }
    }
}
