using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Drawing.Text;
using System.Windows.Forms;
using Lite2alls.Core;

namespace Lite2alls.App
{
    internal sealed class GestureHudWindow : LayeredOverlay
    {
        private string previousText, previousAccent;
        private int previousSize, previousOffset;
        private bool previousMatched;

        internal bool Render(GestureRule rule, GestureSettings settings)
        {
            bool matched = rule != null;
            string label = matched ? rule.Name : "未匹配";
            string accent = matched ? settings.TrailColor : settings.FailColor;
            if (previousText == label && previousSize == settings.HudFontSize &&
                previousAccent == accent && previousOffset == settings.HudOffset && previousMatched == matched)
            {
                if (!IsVisibleOverlay || IsDemotedBelowNonTopmost())
                {
                    PromoteTopMost(true);
                    return true;
                }
                return false;
            }
            Rectangle screen = Screen.PrimaryScreen.Bounds;
            using (Bitmap image = DrawHud(label, null, matched, accent, settings.HudFontSize, screen.Width))
            {
                int y = screen.Bottom - settings.HudOffset - image.Height / 2;
                y = Math.Max(screen.Top, Math.Min(screen.Bottom - image.Height, y));
                Rectangle area = new Rectangle(screen.Left + (screen.Width - image.Width) / 2,
                    y, image.Width, image.Height);
                PaintFrame(area, g => g.DrawImageUnscaled(image, Point.Empty));
            }
            previousText = label;
            previousAccent = accent;
            previousSize = settings.HudFontSize;
            previousOffset = settings.HudOffset;
            previousMatched = matched;
            return true;
        }

        public override void Hide()
        {
            previousSize = 0;
            base.Hide();
        }

        public static Bitmap RenderToBitmap(string label, string sublabel, bool matched,
            string accentHex, double fontSize)
        {
            return DrawHud(label, sublabel, matched, accentHex, fontSize, 4096);
        }

        private static GraphicsPath Capsule(RectangleF rect)
        {
            var path = new GraphicsPath();
            path.AddArc(rect.Left, rect.Top, rect.Height, rect.Height, 90, 180);
            path.AddArc(rect.Right - rect.Height, rect.Top, rect.Height, rect.Height, -90, 180);
            path.CloseFigure();
            return path;
        }

        private static void DrawGlass(Graphics g, RectangleF rect, Color accent)
        {
            for (int i = 12; i >= 1; --i)
            {
                RectangleF layer = RectangleF.Inflate(rect, i, i);
                layer.Offset(0, 4);
                using (var shadow = new SolidBrush(Color.FromArgb(2 + (13 - i) * 2, 6, 10, 19)))
                using (var path = Capsule(layer)) g.FillPath(shadow, path);
            }
            using (var path = Capsule(rect))
            using (var glass = new LinearGradientBrush(rect, Color.FromArgb(229, 49, 53, 65),
                Color.FromArgb(240, 18, 21, 29), LinearGradientMode.Vertical))
            using (var rim = new Pen(Color.FromArgb(48, Color.White)))
            {
                g.FillPath(glass, path);
                GraphicsState clip = g.Save();
                g.SetClip(path);
                float d = rect.Height * 2.4f;
                using (var halo = new GraphicsPath())
                {
                    halo.AddEllipse(rect.Left + (rect.Height - d) / 2, rect.Top - d * .44f, d, d);
                    using (var fill = new PathGradientBrush(halo))
                    {
                        fill.CenterColor = Color.FromArgb(57, accent);
                        fill.SurroundColors = new[] { Color.FromArgb(0, accent) };
                        g.FillPath(fill, halo);
                    }
                }
                g.Restore(clip);
                g.DrawPath(rim, path);
                using (var highlight = new LinearGradientBrush(rect, Color.Transparent,
                    Color.Transparent, LinearGradientMode.Horizontal))
                {
                    highlight.InterpolationColors = new ColorBlend {
                        Positions = new[] { 0f, .28f, .62f, 1f },
                        Colors = new[] { Color.FromArgb(0, Color.White), Color.FromArgb(156, Color.White),
                            Color.FromArgb(92, Color.White), Color.FromArgb(0, Color.White) }
                    };
                    g.SetClip(path);
                    g.FillRectangle(highlight, rect.X, rect.Y, rect.Width, 1);
                    g.ResetClip();
                }
            }
        }

        private static void DrawBadge(Graphics g, RectangleF box, Color accent, bool matched)
        {
            using (var fill = new LinearGradientBrush(box, Color.FromArgb(100, accent),
                Color.FromArgb(25, accent), LinearGradientMode.Vertical))
            using (var rim = new Pen(Color.FromArgb(139, accent)))
            {
                g.FillEllipse(fill, box);
                g.DrawEllipse(rim, box);
            }
            float d = box.Width;
            float x = box.X + d / 2, y = box.Y + d / 2;
            using (var pen = new Pen(accent, Math.Max(1.5f, d * .077f)))
            using (var dot = new SolidBrush(accent))
            {
                pen.StartCap = pen.EndCap = LineCap.Round;
                pen.LineJoin = LineJoin.Round;
                if (matched)
                {
                    // 与托盘图标呼应的起点和右上方向笔画。
                    g.FillEllipse(dot, x - .26f * d, y + .11f * d, .15f * d, .15f * d);
                    g.DrawLine(pen, x - .06f * d, y + .06f * d, x + .18f * d, y - .18f * d);
                    g.DrawLines(pen, new[] { new PointF(x - .11f * d, y - .18f * d),
                        new PointF(x + .18f * d, y - .18f * d), new PointF(x + .18f * d, y + .11f * d) });
                }
                else
                {
                    for (int i = -1; i <= 1; i++)
                        g.FillEllipse(dot, x + d * (.17f * i - .054f), y - .054f * d, .108f * d, .108f * d);
                }
            }
        }

        private static Bitmap DrawHud(string label, string sublabel, bool matched, string accentHex,
            double fontSize, int maxWidth)
        {
            bool detail = !string.IsNullOrWhiteSpace(sublabel);
            if (string.IsNullOrWhiteSpace(label)) label = matched ? "手势" : "未匹配";
            Color accent = ParseColor(accentHex, matched);
            float em = (float)Math.Max(1, Math.Min(256, double.IsNaN(fontSize) ? 18 : fontSize));
            const int margin = 18;
            using (var title = new Font("Microsoft YaHei UI", em, FontStyle.Bold, GraphicsUnit.Pixel))
            using (var small = new Font("Microsoft YaHei UI", Math.Max(10, em * .68f), GraphicsUnit.Pixel))
            using (var format = new StringFormat(StringFormatFlags.NoWrap) {
                LineAlignment = StringAlignment.Center, Trimming = StringTrimming.EllipsisCharacter
            })
            {
                float textWidth, lineHeight, detailHeight;
                using (var measure = new Bitmap(1, 1))
                using (Graphics g = Graphics.FromImage(measure))
                {
                    g.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
                    textWidth = g.MeasureString(label, title, maxWidth, format).Width;
                    if (detail) textWidth = Math.Max(textWidth, g.MeasureString(sublabel, small, maxWidth, format).Width);
                    lineHeight = (float)Math.Ceiling(title.GetHeight(g));
                    detailHeight = detail ? (float)Math.Ceiling(small.GetHeight(g)) : 0;
                }
                float height = Math.Max(46, (float)Math.Ceiling(lineHeight + detailHeight + em * 1.14));
                float badge = Math.Max(26, em * 1.68f);
                float inset = (height - badge) / 2;
                float textX = margin + inset + badge + Math.Max(9, em * .54f);
                int width = Math.Min(maxWidth, (int)Math.Ceiling(textX + textWidth + em * .98f + margin));
                var image = new Bitmap(width, (int)height + margin * 2, PixelFormat.Format32bppPArgb);
                try
                {
                    using (Graphics g = Graphics.FromImage(image))
                    using (var primary = new SolidBrush(matched ? Color.White : accent))
                    using (var secondary = new SolidBrush(Color.FromArgb(212, 220, 232, 249)))
                    {
                        g.SmoothingMode = SmoothingMode.AntiAlias;
                        g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                        g.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
                        DrawGlass(g, new RectangleF(margin, margin, width - margin * 2, height), accent);
                        DrawBadge(g, new RectangleF(margin + inset, margin + inset, badge, badge), accent, matched);
                        float y = margin + (height - lineHeight - detailHeight) / 2;
                        float available = Math.Max(1, width - margin - textX - em * .8f);
                        g.DrawString(label, title, primary, new RectangleF(textX, y, available, lineHeight), format);
                        if (detail) g.DrawString(sublabel, small, secondary,
                            new RectangleF(textX, y + lineHeight, available, detailHeight), format);
                    }
                    return image;
                }
                catch
                {
                    image.Dispose();
                    throw;
                }
            }
        }
    }
}
