using System;
using System.IO;
using System.Security.Cryptography;

namespace Lite2alls.Core
{
    public sealed class IconCacheStore
    {
        private readonly string directory;
        private static readonly object Gate = new object();
        private static readonly byte[] Signature = { 137, 80, 78, 71, 13, 10, 26, 10 };

        public IconCacheStore(AppPaths paths) { directory = paths.IconsDir; }

        public static bool IsPng(byte[] data)
        {
            if (data == null || data.Length < Signature.Length) return false;
            for (int i = 0; i < Signature.Length; i++)
                if (data[i] != Signature[i]) return false;
            return true;
        }

        internal static string Hash(byte[] data)
        {
            using (SHA256 sha = SHA256.Create())
                return BitConverter.ToString(sha.ComputeHash(data)).Replace("-", "").ToLowerInvariant();
        }

        public string SavePng(byte[] data)
        {
            if (!IsPng(data)) throw new ArgumentException("无效的 PNG 数据");
            string hash = Hash(data).Substring(0, 16);
            string file = Path.Combine(directory, hash + ".png");
            lock (Gate)
            {
                Directory.CreateDirectory(directory);
                if (File.Exists(file) && new FileInfo(file).Length == data.Length &&
                    Hash(File.ReadAllBytes(file)) == Hash(data)) return hash;
                AtomicConfigStore.Publish(file, data, null);
            }
            return hash;
        }
    }
}
