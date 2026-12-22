using System;
using System.Collections.Generic;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using Microsoft.Win32;
using IStream = System.Runtime.InteropServices.ComTypes.IStream;
using StreamStat = System.Runtime.InteropServices.ComTypes.STATSTG;

namespace Lite2alls.App
{
    public sealed class OfficeResult
    {
        public bool Ok { get; private set; }
        public string ErrorCode { get; private set; }
        public string ErrorMessage { get; private set; }

        internal static OfficeResult Success()
        {
            return new OfficeResult { Ok = true, ErrorCode = "", ErrorMessage = "" };
        }

        internal static OfficeResult Failure(Exception error)
        {
            string code = "0x" + error.HResult.ToString("X8");
            string detail;
            switch (code)
            {
                case "0x80070520": detail = "当前登录会话无法启动 Office 预览处理程序，请重新登录 Windows 后重试。"; break;
                case "0x80040154": detail = "未注册 Office 预览处理程序，请检查 Office 安装。"; break;
                case "0x80004002": detail = "预览处理程序不支持此文件的初始化方式。"; break;
                case "0x80070005": detail = "当前用户无权读取文件或启动 Office 预览处理程序。"; break;
                default: detail = error.Message; break;
            }
            return new OfficeResult { ErrorCode = code, ErrorMessage = "Office 预览失败（" + code + "）" + detail };
        }
    }

    public sealed class OfficePreviewHost : IDisposable
    {
        private const uint STGM_READ = 0;
        private const string HandlerKey = @"\ShellEx\{8895b1c6-b41f-4c1c-a562-0d564250836f}";
        private static readonly HashSet<string> PendingDeletes = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        private Win32Interop.IPreviewHandler handler;
        private IStream stream;
        private string tempPath;

        public static Guid ResolveClsid(string ext)
        {
            if (String.IsNullOrWhiteSpace(ext)) return Guid.Empty;
            ext = ext.ToLowerInvariant();
            if (!ext.StartsWith(".", StringComparison.Ordinal)) ext = "." + ext;
            if (ext.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0) return Guid.Empty;
            try
            {
                using (RegistryKey key = Registry.ClassesRoot.OpenSubKey(ext + HandlerKey))
                {
                    Guid clsid;
                    if (key != null && Guid.TryParse(key.GetValue(null) as string, out clsid) && clsid != Guid.Empty)
                        return clsid;
                }
            }
            catch (UnauthorizedAccessException) { }
            catch (System.Security.SecurityException) { }
            catch (IOException) { }

            switch (ext)
            {
                case ".xls": case ".xlsx": case ".xlsm": case ".xlsb": case ".xlt": case ".xltx": case ".xltm":
                    return new Guid("00020827-0000-0000-C000-000000000046");
                case ".ppt": case ".pptx": case ".pptm": case ".pps": case ".ppsx": case ".ppsm":
                case ".pot": case ".potx": case ".potm":
                    return new Guid("65235197-874B-4A07-BDC5-E65EA825B718");
                case ".doc": case ".docx": case ".docm": case ".dot": case ".dotx": case ".dotm": case ".rtf":
                    return new Guid("84F66100-FF7C-4fb4-B0C0-02CD7FB668FE");
                default: return Guid.Empty;
            }
        }

        private static Win32Interop.IPreviewHandler Activate(Guid clsid)
        {
            Guid iid = typeof(Win32Interop.IPreviewHandler).GUID;
            int failure = unchecked((int)0x80040154);
            // 优先使用 32 位进程外处理程序，再试默认进程外、进程内。
            foreach (uint context in new uint[] { 0x40004, 0x4, 0x1 })
            {
                Win32Interop.IPreviewHandler instance;
                int hr = Win32Interop.CoCreateInstance(ref clsid, IntPtr.Zero, context, ref iid, out instance);
                if (hr >= 0 && instance != null) return instance;
                if (hr < 0 && failure == unchecked((int)0x80040154)) failure = hr;
            }
            throw new COMException("无法启动 Office 预览处理程序。", failure);
        }

        internal OfficeResult Preview(string path, IntPtr hwnd, Rectangle bounds)
        {
            Unload();
            try
            {
                string ext = Path.GetExtension(path);
                Guid clsid = ResolveClsid(ext);
                if (clsid == Guid.Empty) throw new NotSupportedException("没有适用于该文件类型的预览处理程序。");
                handler = Activate(clsid);
                Exception streamError = null;
                try
                {
                    var initializer = handler as Win32Interop.IInitializeWithStream;
                    if (initializer != null)
                    {
                        LoadStream(path);
                        initializer.Initialize(new ReadOnlyStream(stream), STGM_READ);
                        Display(hwnd, bounds);
                        return OfficeResult.Success();
                    }
                }
                catch (Exception ex)
                {
                    // 初始化或渲染失败后，处理程序可能已经部分加载，不能重复初始化同一实例。
                    streamError = ex;
                    Unload();
                    handler = Activate(clsid);
                }

                var file = handler as Win32Interop.IInitializeWithFile;
                if (file == null)
                {
                    Unload();
                    return OfficeResult.Failure(streamError ?? new InvalidCastException("处理程序不支持文件预览。"));
                }
                CopyToTemp(path, ext);
                file.Initialize(tempPath, STGM_READ);
                Display(hwnd, bounds);
                return OfficeResult.Success();
            }
            catch (Exception ex)
            {
                Unload();
                return OfficeResult.Failure(ex);
            }
        }

        private static FileStream OpenSource(string path)
        {
            return new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
        }

        private void LoadStream(string path)
        {
            Marshal.ThrowExceptionForHR(Win32Interop.CreateStreamOnHGlobal(IntPtr.Zero, true, out stream));
            using (FileStream source = OpenSource(path))
            {
                // 大文件直接回退到临时副本，避免在宿主中预分配巨大的 HGlobal。
                if (source.Length > 128L * 1024 * 1024) throw new IOException("Office 内存预览超过 128 MiB");
                stream.SetSize(source.Length);
                byte[] buffer = new byte[81920];
                int count;
                while ((count = source.Read(buffer, 0, buffer.Length)) > 0)
                    stream.Write(buffer, count, IntPtr.Zero);
                stream.SetSize(source.Position);
            }
            stream.Seek(0, 0, IntPtr.Zero);
        }

        private void CopyToTemp(string path, string ext)
        {
            string folder = Path.Combine(Path.GetTempPath(), "RightPeek-office");
            Directory.CreateDirectory(folder);
            string copy = Path.Combine(folder, Guid.NewGuid().ToString("N") + ext);
            using (FileStream source = OpenSource(path))
            using (var output = new FileStream(copy, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                tempPath = copy;
                source.CopyTo(output);
            }
        }

        private static Win32Interop.RECT ClientRect(Rectangle bounds)
        {
            return new Win32Interop.RECT { Right = bounds.Width, Bottom = bounds.Height };
        }

        private void Display(IntPtr hwnd, Rectangle bounds)
        {
            var rect = ClientRect(bounds);
            try
            {
                var visuals = handler as Win32Interop.IPreviewHandlerVisuals;
                if (visuals != null)
                {
                    visuals.SetBackgroundColor(0xFFFFFF);
                    visuals.SetTextColor(0);
                }
            }
            catch (COMException) { }
            catch (NotImplementedException) { }
            handler.SetWindow(hwnd, ref rect);
            handler.DoPreview();
            handler.SetRect(ref rect);
        }

        internal OfficeResult Resize(Rectangle bounds)
        {
            try
            {
                var rect = ClientRect(bounds);
                if (handler != null) handler.SetRect(ref rect);
                return OfficeResult.Success();
            }
            catch (Exception ex)
            {
                Unload();
                return OfficeResult.Failure(ex);
            }
        }

        private static void Release(object instance)
        {
            if (instance == null) return;
            try { Marshal.FinalReleaseComObject(instance); }
            catch (Exception) { }
        }

        internal void Unload()
        {
            // 跨进程 COM 调用可能泵送窗口消息，先断开当前引用，避免重入时释放两次。
            var previous = handler;
            var previousStream = stream;
            string copy = tempPath;
            handler = null;
            stream = null;
            tempPath = null;
            if (previous != null)
            {
                try { previous.Unload(); }
                catch (Exception) { }
                Release(previous);
            }
            Release(previousStream);
            if (copy != null)
            {
                lock (PendingDeletes) PendingDeletes.Add(copy);
                Cleanup();
            }
        }

        public static void Cleanup()
        {
            // 只重试本进程已卸载的副本，其他实例和仍在显示的文件均不触碰。
            lock (PendingDeletes)
            {
                foreach (string path in new List<string>(PendingDeletes))
                {
                    try
                    {
                        File.Delete(path);
                        PendingDeletes.Remove(path);
                    }
                    catch (IOException) { }
                    catch (UnauthorizedAccessException) { }
                    catch (System.Security.SecurityException) { }
                }
            }
        }

        public void Dispose() { Unload(); }

        // HGlobal 流本身可写。仅向处理程序公开只读视图，克隆也遵守同一限制。
        [ComVisible(true), ClassInterface(ClassInterfaceType.None)]
        public sealed class ReadOnlyStream : IStream
        {
            private readonly IStream inner;
            internal ReadOnlyStream(IStream source) { inner = source; }
            public void Read(byte[] buffer, int count, IntPtr read) { inner.Read(buffer, count, read); }
            public void Seek(long offset, int origin, IntPtr position) { inner.Seek(offset, origin, position); }
            public void CopyTo(IStream target, long count, IntPtr read, IntPtr written)
            {
                inner.CopyTo(target, count, read, written);
            }
            public void Stat(out StreamStat data, int flags)
            {
                inner.Stat(out data, flags);
                data.grfMode = (int)STGM_READ;
            }
            public void Clone(out IStream result)
            {
                IStream clone;
                inner.Clone(out clone);
                result = new ReadOnlyStream(clone);
            }
            private static void DenyWrite() { throw new COMException("只读预览流。", unchecked((int)0x80030005)); }
            public void Write(byte[] buffer, int count, IntPtr written) { DenyWrite(); }
            public void SetSize(long size) { DenyWrite(); }
            public void Commit(int flags) { DenyWrite(); }
            public void Revert() { DenyWrite(); }
            public void LockRegion(long offset, long count, int type) { DenyWrite(); }
            public void UnlockRegion(long offset, long count, int type) { DenyWrite(); }
        }
    }
}
