using System;
using System.IO;
using System.Collections.Generic;
using System.Text;

namespace Lite2alls.Core
{
    public static class TextEncodingReader
    {
        private static readonly Encoding Utf8 = new UTF8Encoding(false, true);
        private static readonly Encoding Gb = Encoding.GetEncoding(54936);
        private static readonly HashSet<string> LateGb = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        // 开头可能全为 ASCII。检测到后续 GB18030 后，不能因下一片恰巧也是合法 UTF-8 而切回。
        // 仅记录探测区外发现的回退，不保留文件句柄或正文。
        private static bool UseGb(FileStream stream, byte[] data, int count, bool eof)
        {
            string key = stream.Name + "|" + stream.Length + "|" + File.GetLastWriteTimeUtc(stream.Name).Ticks;
            lock (LateGb)
                if (LateGb.Contains(key)) return true;
            if (IsUtf8(data, count, eof)) return false;
            lock (LateGb)
            {
                if (LateGb.Count >= 64) LateGb.Clear();
                LateGb.Add(key);
            }
            return true;
        }

        private static int Fill(FileStream file, byte[] buffer)
        {
            int used = 0;
            while (used < buffer.Length)
            {
                int read = file.Read(buffer, used, buffer.Length - used);
                if (read == 0) break;
                used += read;
            }
            return used;
        }

        private static bool IsUtf8(byte[] buffer, int size, bool eof)
        {
            // 探测区可能在字符中间结束，只有真实文件末尾才刷新解码器。
            try
            {
                Utf8.GetDecoder().GetCharCount(buffer, 0, size, eof);
                return true;
            }
            catch (DecoderFallbackException) { return false; }
        }

        private static int Width(byte[] data, int pos, int count, Encoding encoding)
        {
            int lead = data[pos];
            if (encoding == Encoding.Unicode || encoding == Encoding.BigEndianUnicode)
            {
                int high = encoding == Encoding.Unicode ? pos + 1 : pos;
                return high < count && (data[high] & 0xfc) == 0xd8 ? 4 : 2;
            }
            if (lead < 128) return 1;
            if (encoding == Gb)
            {
                if (lead < 0x81 || lead > 0xfe) return 1;
                // GB18030 的四字节序列第二字节为 ASCII 数字。
                return pos + 1 < count && data[pos + 1] >= 0x30 && data[pos + 1] <= 0x39 ? 4 : 2;
            }
            return lead < 0xe0 ? 2 : lead < 0xf0 ? 3 : 4;
        }

        private static int Lines(string text)
        {
            if (text.Length == 0) return 0;
            int count = 1;
            for (int i = 0; i < text.Length; i++)
                if (text[i] == '\n' || (text[i] == '\r' && (i + 1 == text.Length || text[i + 1] != '\n')))
                    count++;
            return count;
        }

        // 续读时传入上一片的 NextOffset。ReadBytes 包含本片跳过的 BOM。
        public static TextPreviewResult Read(string path, long offsetBytes = 0, int maxBytes = 524288)
        {
            if (offsetBytes < 0) throw new ArgumentOutOfRangeException("offsetBytes");
            if (maxBytes <= 0) throw new ArgumentOutOfRangeException("maxBytes");
            using (FileStream stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
            {
                TextPreviewResult result = new TextPreviewResult { TotalBytes = stream.Length };
                string ext = Path.GetExtension(path).ToLowerInvariant();
                result.IsCsv = ext == ".csv" || ext == ".tsv";
                byte[] sample = new byte[Math.Min(8192L, result.TotalBytes)];
                int size = Fill(stream, sample);
                Encoding encoding;
                int bom = 0;
                if (size >= 2 && sample[0] == 0xff && sample[1] == 0xfe)
                {
                    encoding = Encoding.Unicode;
                    bom = 2;
                }
                else if (size >= 2 && sample[0] == 0xfe && sample[1] == 0xff)
                {
                    encoding = Encoding.BigEndianUnicode;
                    bom = 2;
                }
                else
                {
                    if (Array.IndexOf(sample, (byte)0, 0, size) >= 0)
                    {
                        result.IsBinary = true;
                        return result;
                    }
                    if (size >= 3 && sample[0] == 0xef && sample[1] == 0xbb && sample[2] == 0xbf) bom = 3;
                    encoding = bom != 0 || IsUtf8(sample, size, size == result.TotalBytes) ? Utf8 : Gb;
                }

                offsetBytes = Math.Min(offsetBytes, result.TotalBytes);
                long start = Math.Max(offsetBytes, bom);
                int skipped = (int)(start - offsetBytes);
                int budget = Math.Max(0, maxBytes - skipped);
                // 预读至多四个字节，用于识别边界和极小分片的首字符。
                int length = (int)Math.Min(Math.Min((long)budget + 4, int.MaxValue), result.TotalBytes - start);
                byte[] data = new byte[length];
                stream.Position = start;
                int available = Fill(stream, data);
                if (available < length) result.TotalBytes = start + available;
                if (encoding == Utf8 && bom == 0 && start + available > size &&
                    UseGb(stream, data, available, start + available == result.TotalBytes)) encoding = Gb;

                int take = 0;
                while (take < available && (take == 0 || take < budget))
                {
                    int width = Width(data, take, available, encoding);
                    if (take != 0 && width > budget - take) break;
                    take += Math.Min(available - take, width);
                }
                result.Text = encoding.GetString(data, 0, take);
                result.EncodingName = encoding == Utf8 ? "UTF-8" : encoding == Gb ? "GB18030" :
                    encoding == Encoding.Unicode ? "UTF-16 LE" : "UTF-16 BE";
                result.LineCount = Lines(result.Text);
                result.ReadBytes = skipped + take;
                result.NextOffset = start + take;
                result.HasMore = result.NextOffset < result.TotalBytes;
                return result;
            }
        }
    }
}
