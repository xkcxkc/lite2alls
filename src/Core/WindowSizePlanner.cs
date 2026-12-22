using System;
using System.Drawing;
using System.IO;

namespace Lite2alls.Core
{
    public static class WindowSizePlanner
    {
        public const int MinLogicalWidth = 480;
        public const int MinLogicalHeight = 360;
        private const int HeaderHeight = 52;
        private const int ImagePadding = 24;

        public static bool TryReadImageDimensions(string path, out int width, out int height)
        {
            width = 0;
            height = 0;
            if (string.IsNullOrWhiteSpace(path) || !File.Exists(path)) return false;
            try
            {
                using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                using (var img = Image.FromStream(fs, false, false))
                {
                    if (img.Width > 0 && img.Height > 0)
                    {
                        width = img.Width;
                        height = img.Height;
                        return true;
                    }
                }
            }
            catch (Exception) { }
            return false;
        }

        public static Size ComputeSize(
            string kind,
            int mediaW,
            int mediaH,
            Rectangle workingArea,
            double dpiScale,
            GlassSettings glass,
            bool autoSize)
        {
            double scale = (dpiScale > 0.25 && dpiScale < 8.0) ? dpiScale : 1.0;
            int areaW = workingArea.Width > 0 ? (int)Math.Floor(workingArea.Width / scale) : 1920;
            int areaH = workingArea.Height > 0 ? (int)Math.Floor(workingArea.Height / scale) : 1040;
            int maxW = Math.Max(MinLogicalWidth, (int)Math.Floor(areaW * 0.94));
            int maxH = Math.Max(MinLogicalHeight, (int)Math.Floor(areaH * 0.94));

            int fallbackW = glass != null ? glass.PeekWidth : 960;
            int fallbackH = glass != null ? glass.PeekHeight : 680;
            if (!autoSize)
                return Clamp(fallbackW, fallbackH, maxW, maxH);

            int targetW, targetH;
            switch (kind)
            {
                case PreviewKind.Image:
                    if (mediaW > 0 && mediaH > 0)
                    {
                        double capW = Math.Max(520, areaW * 0.72) - ImagePadding;
                        double capH = Math.Max(420, areaH * 0.76) - HeaderHeight - ImagePadding;
                        double fit = Math.Min(1.0, Math.Min(capW / mediaW, capH / mediaH));
                        // Upscale tiny images moderately? Keep crisp natural fit with comfortable minimum.
                        double drawW = mediaW * fit;
                        double drawH = mediaH * fit;
                        targetW = Math.Max(520, (int)Math.Round(drawW) + ImagePadding);
                        targetH = Math.Max(420, (int)Math.Round(drawH) + HeaderHeight + ImagePadding);
                    }
                    else
                    {
                        targetW = Math.Min(920, (int)Math.Round(areaW * 0.56));
                        targetH = Math.Min(680, (int)Math.Round(areaH * 0.65));
                    }
                    break;

                case PreviewKind.Pdf:
                    targetH = Math.Min(1160, (int)Math.Round(areaH * 0.88));
                    targetW = Math.Max(900, Math.Min(1160, (int)Math.Round(targetH * 0.82)));
                    break;

                case PreviewKind.WordDocx:
                    targetH = Math.Min(1080, (int)Math.Round(areaH * 0.84));
                    targetW = Math.Max(900, Math.Min(1140, (int)Math.Round(targetH * 0.88)));
                    break;

                case PreviewKind.Cad:
                    targetW = Math.Min(1160, (int)Math.Round(areaW * 0.68));
                    targetH = Math.Min(820, (int)Math.Round(areaH * 0.76));
                    break;

                case PreviewKind.OfficeNative:
                    targetW = Math.Min(1360, (int)Math.Round(areaW * 0.72));
                    targetH = Math.Min(960, (int)Math.Round(areaH * 0.80));
                    break;

                case PreviewKind.Html:
                case PreviewKind.Markdown:
                case PreviewKind.TextCode:
                case PreviewKind.Folder:
                    targetW = Math.Min(1040, (int)Math.Round(areaW * 0.62));
                    targetH = Math.Min(760, (int)Math.Round(areaH * 0.72));
                    break;

                case PreviewKind.Video:
                    targetW = Math.Min(1000, (int)Math.Round(areaW * 0.60));
                    targetH = Math.Min(620, (int)Math.Round(areaH * 0.58));
                    break;

                case PreviewKind.Audio:
                    targetW = 540;
                    targetH = 470;
                    break;

                case PreviewKind.InfoOnly:
                    targetW = 660;
                    targetH = 560;
                    break;

                default:
                    targetW = fallbackW;
                    targetH = fallbackH;
                    break;
            }
            return Clamp(targetW, targetH, maxW, maxH);
        }

        private static Size Clamp(int w, int h, int maxW, int maxH)
        {
            return new Size(
                Math.Max(MinLogicalWidth, Math.Min(maxW, w)),
                Math.Max(MinLogicalHeight, Math.Min(maxH, h)));
        }
    }
}
