using System;
using System.Text;

namespace Lite2alls.Core
{
    public static class PinyinSearch
    {
        // GB2312 一级字区，从 16 区 01 位到 55 区 89 位。
        private static readonly int[] First = {
            1601, 1637, 1833, 2078, 2274, 2302, 2433, 2594, 2787, 3106,
            3212, 3472, 3635, 3722, 3730, 3858, 4027, 4086, 4390, 4558,
            4684, 4925, 5249
        };
        private const string Letters = "abcdefghjklmnopqrstwxyz";
        private static readonly Encoding Gb = Encoding.GetEncoding(936);

        public static string Initials(string name)
        {
            StringBuilder result = new StringBuilder();
            foreach (char ch in name ?? "")
            {
                if (ch < 128)
                {
                    if (char.IsLetterOrDigit(ch)) result.Append(char.ToLowerInvariant(ch));
                    continue;
                }
                byte[] bytes = Gb.GetBytes(ch.ToString());
                if (bytes.Length != 2 || bytes[1] < 161 || bytes[1] > 254) continue;
                int code = (bytes[0] - 160) * 100 + bytes[1] - 160;
                if (code < 1601 || code > 5589) continue;
                int index = Array.BinarySearch(First, code);
                result.Append(Letters[index < 0 ? ~index - 1 : index]);
            }
            return result.ToString();
        }

        private static bool Subsequence(string query, string text)
        {
            int i = 0;
            foreach (char ch in text)
                if (ch == query[i] && ++i == query.Length) return true;
            return false;
        }

        private static int Rank(string query, string value)
        {
            if (string.IsNullOrEmpty(value)) return 0;
            int pos = value.IndexOf(query, StringComparison.OrdinalIgnoreCase);
            if (pos >= 0) return value.Length == query.Length ? 1200 : pos == 0 ? 1100 : 1000;
            foreach (char ch in query) if (ch > 127 || !char.IsLetterOrDigit(ch)) return 0;
            string initials = Initials(value);
            if (initials.Contains(query)) return 800;
            // UU 的中文读法“优优”也可用 yy 查找。
            if (value.StartsWith("UU", StringComparison.OrdinalIgnoreCase) &&
                ("yy" + initials.Substring(2)).Contains(query)) return 750;
            return Subsequence(query, initials) ? 500 : 0;
        }

        public static int Score(string query, string name, string targetPath, string categoryName)
        {
            if (string.IsNullOrWhiteSpace(query)) return 0;
            string q = query.Trim().ToLowerInvariant();
            return Math.Max(Rank(q, name), Math.Max(Rank(q, targetPath) - 80, Rank(q, categoryName) - 120));
        }
    }
}
