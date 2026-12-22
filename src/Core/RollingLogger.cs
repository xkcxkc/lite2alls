using System;
using System.IO;
using System.Text;

namespace Lite2alls.Core
{
    public sealed class RollingLogger
    {
        private static readonly object Gate = new object();
        private readonly string path;

        public RollingLogger(AppPaths paths) { path = paths.LogPath; }

        public void Write(string message)
        {
            lock (Gate)
            {
                Directory.CreateDirectory(Path.GetDirectoryName(path));
                string line = DateTime.UtcNow.ToString("o") + " " + message + Environment.NewLine;
                if (File.Exists(path) && new FileInfo(path).Length + Encoding.UTF8.GetByteCount(line) > 5 * 1024 * 1024)
                {
                    File.Delete(path + ".2");
                    if (File.Exists(path + ".1")) File.Move(path + ".1", path + ".2");
                    File.Move(path, path + ".1");
                }
                File.AppendAllText(path, line, new UTF8Encoding(false));
            }
        }
    }
}
