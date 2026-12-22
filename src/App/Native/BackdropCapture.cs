using System;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;

namespace Lite2alls.App
{
    public sealed class BackdropSnapshot
    {
        public readonly long Seq;
        public readonly byte[] BmpBytes;
        public readonly double Luminance;
        public readonly int Width, Height;

        internal BackdropSnapshot(long seq, byte[] bmp, double light, Size size)
        {
            Seq = seq; BmpBytes = bmp; Luminance = light; Width = size.Width; Height = size.Height;
        }
    }

    public sealed class BackdropCapture : IDisposable
    {
        private readonly object gate = new object();
        private IntPtr dc, dib, previous, pixels;
        private Size size;
        private long sequence;
        private byte[] screenBgra;
        private Rectangle screenBounds;
        private volatile BackdropSnapshot latest;
        public BackdropSnapshot Latest { get { return latest; } }
        public bool HasScreenSnapshot { get { lock (gate) { return screenBgra != null; } } }

        // 不再调用 WDA_EXCLUDEFROMCAPTURE，保证所有截图工具均可正常捕获窗口。
        public static bool ExcludeFromCapture(IntPtr hwnd)
        {
            return false;
        }

        public static bool ApplyWin10Acrylic(IntPtr hwnd, bool enable)
        {
            var accent = new Win32Interop.Accent {
                State = enable ? Win32Interop.ACCENT_ENABLE_ACRYLICBLURBEHIND : 0,
                Color = unchecked((int)0x99312821)
            };
            int bytes = Marshal.SizeOf(accent);
            IntPtr p = Marshal.AllocHGlobal(bytes);
            try
            {
                Marshal.StructureToPtr(accent, p, false);
                var data = new Win32Interop.Attribute { Key = 19, Size = bytes, Value = p };
                return Win32Interop.SetWindowCompositionAttribute(hwnd, ref data);
            }
            catch (EntryPointNotFoundException) { return false; }
            finally { Marshal.FreeHGlobal(p); }
        }

        public static double ComputeLuminanceFromBgra(byte[] data, int width, int height, int offset = 0)
        {
            if (data == null || width <= 0 || height <= 0 || offset < 0 ||
                (long)width * height > (data.Length - offset) / 4) throw new ArgumentException("像素长度错误");
            int dx = Math.Max(1, width / 64), dy = Math.Max(1, height / 64), count = 0;
            double total = 0;
            for (int y = dy / 2; y < height; y += dy)
                for (int x = dx / 2; x < width; x += dx)
                {
                    int i = offset + (y * width + x) * 4;
                    total += data[i + 2] * .2126 + data[i + 1] * .7152 + data[i] * .0722;
                    count++;
                }
            return Math.Min(1, total / (count * 255.0));
        }

        private void Prepare(IntPtr screen, Size requested)
        {
            if (requested == size && dib != IntPtr.Zero) return;
            Release();
            var header = new Win32Interop.BitmapHeader {
                Size = 40, Width = requested.Width, Height = -requested.Height, Planes = 1, Bits = 32
            };
            dc = Win32Interop.CreateCompatibleDC(screen);
            dib = Win32Interop.CreateDIBSection(screen, ref header, 0, out pixels, IntPtr.Zero, 0);
            if (dc != IntPtr.Zero && dib != IntPtr.Zero) previous = Win32Interop.SelectObject(dc, dib);
            if (previous == IntPtr.Zero || previous == new IntPtr(-1))
            {
                Release();
                throw new IOException("无法创建背景位图");
            }
            size = requested;
        }

        private static void WriteBmpHeader(byte[] bmp, int w, int h)
        {
            using (var writer = new BinaryWriter(new MemoryStream(bmp)))
            {
                writer.Write((ushort)0x4D42); writer.Write(bmp.Length); writer.Write(0);
                writer.Write(54); writer.Write(40); writer.Write(w); writer.Write(-h);
                writer.Write((short)1); writer.Write((short)32);
            }
        }

        public bool CaptureScreenSnapshot(Rectangle bounds)
        {
            int w = bounds.Width, h = bounds.Height;
            if (w <= 0 || h <= 0 || (long)w * h > 16777216)
            {
                ClearScreenSnapshot();
                return false;
            }
            IntPtr screen = Win32Interop.GetDC(IntPtr.Zero);
            if (screen == IntPtr.Zero)
            {
                ClearScreenSnapshot();
                return false;
            }
            try
            {
                lock (gate)
                {
                    Prepare(screen, bounds.Size);
                    bool ok = Win32Interop.BitBlt(dc, 0, 0, w, h, screen, bounds.X, bounds.Y, 0x00CC0020) ||
                        Win32Interop.BitBlt(dc, 0, 0, w, h, screen, bounds.X, bounds.Y, 0x40CC0020);
                    if (!ok)
                    {
                        screenBgra = null;
                        screenBounds = Rectangle.Empty;
                        return false;
                    }
                    Win32Interop.GdiFlush();
                    byte[] buffer = new byte[w * h * 4];
                    Marshal.Copy(pixels, buffer, 0, buffer.Length);
                    screenBgra = buffer;
                    screenBounds = bounds;
                    return true;
                }
            }
            catch (Exception)
            {
                ClearScreenSnapshot();
                return false;
            }
            finally { Win32Interop.ReleaseDC(IntPtr.Zero, screen); }
        }

        internal void SetSyntheticScreen(byte[] bgra, Rectangle bounds)
        {
            if (bgra == null || bounds.Width <= 0 || bounds.Height <= 0 ||
                (long)bounds.Width * bounds.Height * 4 != bgra.Length)
                throw new ArgumentException("合成背景尺寸与缓冲区不匹配");
            lock (gate)
            {
                screenBgra = bgra;
                screenBounds = bounds;
            }
        }

        public BackdropSnapshot SliceRegion(Rectangle windowBounds)
        {
            int w = windowBounds.Width, h = windowBounds.Height;
            if (w <= 0 || h <= 0 || (long)w * h > 33554432) return null;
            lock (gate)
            {
                if (screenBgra == null || screenBounds.Width <= 0 || screenBounds.Height <= 0)
                    return null;
                int sw = screenBounds.Width, sh = screenBounds.Height;
                int ox = windowBounds.X - screenBounds.X;
                int oy = windowBounds.Y - screenBounds.Y;
                byte[] bmp = new byte[54 + w * h * 4];
                WriteBmpHeader(bmp, w, h);
                int dstStride = w * 4;
                int srcStride = sw * 4;
                bool inside = ox >= 0 && oy >= 0 && ox + w <= sw && oy + h <= sh;
                if (inside)
                {
                    for (int y = 0; y < h; y++)
                    {
                        Buffer.BlockCopy(screenBgra, (oy + y) * srcStride + ox * 4,
                            bmp, 54 + y * dstStride, dstStride);
                    }
                }
                else
                {
                    for (int y = 0; y < h; y++)
                    {
                        int sy = Math.Max(0, Math.Min(sh - 1, oy + y));
                        int srcRow = sy * srcStride;
                        int dstRow = 54 + y * dstStride;
                        int copyLeft = Math.Max(0, ox);
                        int copyRight = Math.Min(sw, ox + w);
                        int leftClampCount = Math.Max(0, -ox);
                        if (leftClampCount > w) leftClampCount = w;
                        if (leftClampCount > 0)
                        {
                            int p = srcRow;
                            for (int x = 0; x < leftClampCount; x++)
                            {
                                int di = dstRow + x * 4;
                                bmp[di] = screenBgra[p];
                                bmp[di + 1] = screenBgra[p + 1];
                                bmp[di + 2] = screenBgra[p + 2];
                                bmp[di + 3] = screenBgra[p + 3];
                            }
                        }
                        if (copyRight > copyLeft)
                        {
                            int dstStart = dstRow + (copyLeft - ox) * 4;
                            Buffer.BlockCopy(screenBgra, srcRow + copyLeft * 4,
                                bmp, dstStart, (copyRight - copyLeft) * 4);
                        }
                        int rightStart = Math.Max(0, copyRight - ox);
                        if (rightStart < w)
                        {
                            int p = srcRow + (sw - 1) * 4;
                            for (int x = rightStart; x < w; x++)
                            {
                                int di = dstRow + x * 4;
                                bmp[di] = screenBgra[p];
                                bmp[di + 1] = screenBgra[p + 1];
                                bmp[di + 2] = screenBgra[p + 2];
                                bmp[di + 3] = screenBgra[p + 3];
                            }
                        }
                    }
                }
                latest = new BackdropSnapshot(++sequence, bmp, ComputeLuminanceFromBgra(bmp, w, h, 54), new Size(w, h));
                return latest;
            }
        }

        public void ClearScreenSnapshot()
        {
            lock (gate)
            {
                screenBgra = null;
                screenBounds = Rectangle.Empty;
                Release();
            }
        }

        public BackdropSnapshot CaptureRegion(Rectangle screenRect)
        {
            IntPtr screen = Win32Interop.GetDC(IntPtr.Zero);
            if (screen == IntPtr.Zero) throw new System.ComponentModel.Win32Exception(6);
            try { return CaptureFromDC(screen, screenRect); }
            finally { Win32Interop.ReleaseDC(IntPtr.Zero, screen); }
        }

        internal BackdropSnapshot CaptureFromDC(IntPtr screen, Rectangle screenRect)
        {
            int w = screenRect.Width, h = screenRect.Height;
            if (w <= 0 || h <= 0 || (long)w * h > 33554432) throw new ArgumentOutOfRangeException("screenRect");
            lock (gate)
            {
                Prepare(screen, screenRect.Size);
                if (!Win32Interop.BitBlt(dc, 0, 0, w, h, screen, screenRect.X, screenRect.Y, 0x00CC0020) &&
                    !Win32Interop.BitBlt(dc, 0, 0, w, h, screen, screenRect.X, screenRect.Y, 0x40CC0020))
                    throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
                Win32Interop.GdiFlush();
                // 每帧独享 BMP，旧帧可继续由 WebView2 异步读取。负高度表示自顶向下。
                byte[] bmp = new byte[54 + w * h * 4];
                WriteBmpHeader(bmp, w, h);
                Marshal.Copy(pixels, bmp, 54, bmp.Length - 54);
                latest = new BackdropSnapshot(++sequence, bmp, ComputeLuminanceFromBgra(bmp, w, h, 54), size);
                return latest;
            }
        }

        private void Release()
        {
            if (dc != IntPtr.Zero && previous != IntPtr.Zero) Win32Interop.SelectObject(dc, previous);
            if (dib != IntPtr.Zero) Win32Interop.DeleteObject(dib);
            if (dc != IntPtr.Zero) Win32Interop.DeleteDC(dc);
            dc = dib = previous = pixels = IntPtr.Zero;
            size = Size.Empty;
        }

        public void Dispose() { lock (gate) { screenBgra = null; screenBounds = Rectangle.Empty; Release(); } }
    }
}
