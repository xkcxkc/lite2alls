using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Lite2alls.Core;

namespace Lite2alls.App
{
    public sealed class ShortcutInfo
    {
        public string TargetPath { get; internal set; }
        public string Arguments { get; internal set; }
        public string WorkingDirectory { get; internal set; }
        public string IconPath { get; internal set; }
        public int IconIndex { get; internal set; }
    }

    public sealed class ShellIconExtractor
    {
        private readonly IconCacheStore cache;
        public string LastIconId { get; private set; }

        public ShellIconExtractor(IconCacheStore cache)
        {
            if (cache == null) throw new ArgumentNullException("cache");
            this.cache = cache;
        }

        public ShortcutInfo ResolveShortcut(string lnkPath)
        {
            return ReadShortcut(lnkPath);
        }

        internal static ShortcutInfo ReadShortcut(string lnkPath)
        {
            if (!string.Equals(Path.GetExtension(lnkPath), ".lnk", StringComparison.OrdinalIgnoreCase))
                throw new ArgumentException("需要 .lnk 快捷方式。", "lnkPath");

            object instance = new Win32Interop.ShellLink();
            try
            {
                // 只读加载，不调用 Resolve，避免触发查找、修复或写回快捷方式。
                ((System.Runtime.InteropServices.ComTypes.IPersistFile)instance).Load(Path.GetFullPath(lnkPath), 0);
                Win32Interop.IShellLinkW link = (Win32Interop.IShellLinkW)instance;
                StringBuilder buffer = new StringBuilder(32768);
                ShortcutInfo result = new ShortcutInfo();
                link.GetPath(buffer, buffer.Capacity, IntPtr.Zero, 0);
                result.TargetPath = buffer.ToString();
                link.GetArguments(buffer.Clear(), buffer.Capacity);
                result.Arguments = buffer.ToString();
                link.GetWorkingDirectory(buffer.Clear(), buffer.Capacity);
                result.WorkingDirectory = buffer.ToString();
                int index;
                link.GetIconLocation(buffer.Clear(), buffer.Capacity, out index);
                result.IconPath = buffer.ToString();
                result.IconIndex = index;
                return result;
            }
            finally
            {
                Marshal.ReleaseComObject(instance);
            }
        }

        public byte[] ExtractBestIconPng(string path)
        {
            if (string.IsNullOrWhiteSpace(path)) return null;
            Win32Interop.SHFILEINFO info;
            byte[] data = null;
            if (Win32Interop.SHGetFileInfoW(path, 0, out info,
                (uint)Marshal.SizeOf(typeof(Win32Interop.SHFILEINFO)), 0x4000) != IntPtr.Zero)
            {
                data = FromImageList(info.iIcon, Win32Interop.SHIL_JUMBO) ??
                       FromImageList(info.iIcon, Win32Interop.SHIL_EXTRALARGE);
            }
            if (data == null && File.Exists(path))
            {
                try
                {
                    using (Icon associated = Icon.ExtractAssociatedIcon(path))
                        if (associated != null) data = Encode(associated, false);
                }
                catch (ArgumentException) { }
                catch (ExternalException) { }
                catch (IOException) { }
            }
            LastIconId = data != null ? cache.SavePng(data) : null;
            return data;
        }

        private static byte[] FromImageList(int index, int size)
        {
            Win32Interop.IImageList list = null;
            IntPtr handle = IntPtr.Zero;
            try
            {
                Guid iid = typeof(Win32Interop.IImageList).GUID;
                if (Win32Interop.SHGetImageList(size, ref iid, out list) < 0 || list == null ||
                    list.GetIcon(index, 1, out handle) < 0 || handle == IntPtr.Zero) return null;
                using (Icon icon = Icon.FromHandle(handle))
                    return Encode(icon, size == Win32Interop.SHIL_JUMBO);
            }
            catch (EntryPointNotFoundException) { return null; }
            catch (ArgumentException) { return null; }
            catch (ExternalException) { return null; }
            finally
            {
                if (handle != IntPtr.Zero) Win32Interop.DestroyIcon(handle);
                if (list != null) Marshal.ReleaseComObject(list);
            }
        }

        private static byte[] Encode(Icon icon, bool jumbo)
        {
            using (Bitmap bitmap = icon.ToBitmap())
            {
                // Shell 有时会把 32 像素图标放到 256 像素透明画布的角落。
                Rectangle visible = AlphaBounds(bitmap);
                if (visible.IsEmpty || (jumbo && visible.Width * visible.Height < bitmap.Width * bitmap.Height / 12)) return null;
                using (MemoryStream output = new MemoryStream())
                {
                    bitmap.Save(output, ImageFormat.Png);
                    return output.ToArray();
                }
            }
        }

        private static Rectangle AlphaBounds(Bitmap image)
        {
            int width = image.Width, height = image.Height;
            int left = width, top = height, right = -1, bottom = -1;
            BitmapData pixels = image.LockBits(new Rectangle(0, 0, width, height),
                ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
            try
            {
                byte[] row = new byte[width * 4];
                for (int y = 0; y < height; y++)
                {
                    Marshal.Copy(IntPtr.Add(pixels.Scan0, y * pixels.Stride), row, 0, row.Length);
                    for (int x = 0; x < width; x++)
                    {
                        if (row[x * 4 + 3] < 16) continue;
                        left = Math.Min(left, x);
                        right = Math.Max(right, x);
                        top = Math.Min(top, y);
                        bottom = Math.Max(bottom, y);
                    }
                }
            }
            finally
            {
                image.UnlockBits(pixels);
            }
            return right < 0 ? Rectangle.Empty : Rectangle.FromLTRB(left, top, right + 1, bottom + 1);
        }
    }

}
