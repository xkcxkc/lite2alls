using System;
using System.Globalization;
using System.IO;
using System.Security.Cryptography;
using Lite2alls.Core;

namespace Lite2alls.App
{
    public sealed class RangeResponse
    {
        public int Status;
        public string Headers;
        public MemoryStream Data;
        internal Stream FullBody;
        internal Stream Body { get { return FullBody ?? Data; } }
    }

    public sealed class RangeFileStreamer
    {
        public const int Limit = 4 * 1024 * 1024;
        private sealed class Ticket
        {
            internal string Token, Path;
        }
        private volatile Ticket current;

        // 无 Range 的大图等请求必须收到完整的 200。只在浏览器实际消费时按页读取，
        // 每页独立打开并关闭文件，旧预览被撤销后即使已有流也不能继续取页。
        private sealed class PagedStream : Stream
        {
            private readonly RangeFileStreamer owner;
            private readonly Ticket ticket;
            private readonly long length;
            private long position, start;
            private MemoryStream page;

            internal PagedStream(RangeFileStreamer owner, Ticket ticket, long length)
            {
                this.owner = owner;
                this.ticket = ticket;
                this.length = length;
            }
            public override bool CanRead { get { return true; } }
            public override bool CanSeek { get { return true; } }
            public override bool CanWrite { get { return false; } }
            public override long Length { get { return length; } }
            public override long Position
            {
                get { return position; }
                set { if (value < 0) throw new ArgumentOutOfRangeException(); position = value; }
            }
            public override long Seek(long offset, SeekOrigin origin)
            {
                return Position = checked(offset + (origin == SeekOrigin.Begin ? 0 : origin == SeekOrigin.End ? length : position));
            }
            public override int Read(byte[] buffer, int offset, int count)
            {
                int used = 0;
                while (used < count && position < length && owner.current == ticket)
                {
                    if (page == null || position < start || position - start >= page.Length)
                    {
                        RangeResponse part = owner.Read(ticket.Token, "bytes=" + position + "-" + (length - 1));
                        if (part == null || part.Status != 206) break;
                        start = position;
                        page = part.Data;
                    }
                    page.Position = position - start;
                    int n = page.Read(buffer, offset + used, count - used);
                    if (n == 0) break;
                    used += n;
                    position += n;
                }
                return used;
            }
            public override void Flush() { }
            public override void SetLength(long value) { throw new NotSupportedException(); }
            public override void Write(byte[] buffer, int offset, int count) { throw new NotSupportedException(); }
        }

        public void Revoke() { current = null; }

        public string Issue(string path)
        {
            path = Path.GetFullPath(path);
            if (!File.Exists(path)) throw new FileNotFoundException("预览文件不存在", path);
            byte[] secret = new byte[24];
            using (var random = RandomNumberGenerator.Create()) random.GetBytes(secret);
            var ticket = new Ticket { Path = path, Token = BitConverter.ToString(secret).Replace("-", "") };
            current = ticket;
            return ticket.Token;
        }

        public string Resolve(string token)
        {
            Ticket ticket = current;
            return ticket != null && token == ticket.Token && File.Exists(ticket.Path) ? ticket.Path : null;
        }

        public RangeResponse Read(string token, string range)
        {
            Ticket ticket = current;
            if (ticket == null || ticket.Token != token || !File.Exists(ticket.Path)) return null;
            using (FileStream input = new FileStream(ticket.Path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
            {
                string mime = FileTypeClassifier.GetMimeType(ticket.Path);
                if (string.IsNullOrEmpty(range) && input.Length > Limit)
                    return new RangeResponse { Status = 200, FullBody = new PagedStream(this, ticket, input.Length),
                        Headers = "Content-Type: " + mime + "\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nContent-Length: " + input.Length + "\r\n" };
                RangeResponse response = Slice(input, mime, range);
                return current == ticket ? response : null;
            }
        }

        private static bool Number(string s, out long value)
        {
            return long.TryParse(s, NumberStyles.None, CultureInfo.InvariantCulture, out value);
        }

        private static bool Parse(string range, long length, ref long first, ref long last)
        {
            string value = range.Trim();
            if (length == 0 || !value.StartsWith("bytes=", StringComparison.OrdinalIgnoreCase)) return false;
            string[] parts = value.Substring(6).Trim().Split('-');
            if (parts.Length != 2) return false;
            if (parts[0] == "")
            {
                long count;
                if (!Number(parts[1], out count) || count == 0) return false;
                first = Math.Max(0, length - count);
                return true;
            }
            if (!Number(parts[0], out first) || first >= length) return false;
            if (parts[1] != "")
            {
                long end;
                if (!Number(parts[1], out end) || end < first) return false;
                last = Math.Min(last, end);
            }
            return true;
        }

        public static RangeResponse Slice(Stream source, string mime, string range)
        {
            long length = source.Length, first = 0, last = length - 1;
            bool partial = !string.IsNullOrEmpty(range);
            string headers = "Content-Type: " + mime + "\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\n";
            if (partial && !Parse(range, length, ref first, ref last))
                return new RangeResponse { Status = 416, Data = new MemoryStream(),
                    Headers = headers + "Content-Range: bytes */" + length + "\r\nContent-Length: 0\r\n" };

            int size = (int)Math.Min(Limit, last - first + 1);
            byte[] data = new byte[size];
            source.Position = first;
            int used = 0;
            while (used < size)
            {
                int n = source.Read(data, used, size - used);
                if (n == 0) throw new EndOfStreamException("预览期间文件长度发生变化");
                used += n;
            }
            partial |= size < length;
            if (partial) headers += string.Format(CultureInfo.InvariantCulture,
                "Content-Range: bytes {0}-{1}/{2}\r\n", first, first + size - 1, length);
            return new RangeResponse { Status = partial ? 206 : 200, Data = new MemoryStream(data, false),
                Headers = headers + "Content-Length: " + size + "\r\n" };
        }
    }
}
