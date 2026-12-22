using System;
using System.IO;
using System.Text;
using System.Web.Script.Serialization;

namespace Lite2alls.Core
{
    public sealed class AtomicConfigStore
    {
        private static readonly object Gate = new object();
        private readonly AppPaths paths;
        private readonly RollingLogger log;
        private readonly JavaScriptSerializer json = new JavaScriptSerializer { MaxJsonLength = 67108864 };
        private static readonly Encoding Utf8 = new UTF8Encoding(false, true);

        public AtomicConfigStore(AppPaths paths, RollingLogger logger = null)
        {
            this.paths = paths;
            log = logger ?? new RollingLogger(paths);
        }

        private string Backup(int n)
        {
            return Path.Combine(paths.BackupsDir, "config.bak." + n);
        }

        internal static void Publish(string path, byte[] data, Action beforeReplace)
        {
            string tmp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
            try
            {
                using (FileStream stream = new FileStream(tmp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                {
                    stream.Write(data, 0, data.Length);
                    stream.Flush(true);
                }
                if (!File.Exists(path)) File.Move(tmp, path);
                else
                {
                    if (beforeReplace != null) beforeReplace();
                    File.Replace(tmp, path, null);
                }
            }
            finally { if (File.Exists(tmp)) File.Delete(tmp); }
        }

        private void Rotate()
        {
            for (int n = 5; n >= 2; n--)
                if (File.Exists(Backup(n - 1))) File.Copy(Backup(n - 1), Backup(n), true);
            File.Copy(paths.ConfigPath, Backup(1), true);
        }

        public void Save(AppState state)
        {
            lock (Gate)
            {
                paths.EnsureDirectories();
                state.Normalize();
                string value = Pretty(json.Serialize(state));
                if (value.Length > json.MaxJsonLength) throw new InvalidDataException("配置过大");
                Publish(paths.ConfigPath, Utf8.GetBytes(value), Rotate);
            }
        }

        private void Warn(string message)
        {
            try { log.Write(message); }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }

        public AppState Load()
        {
            lock (Gate)
            {
                for (int i = 0; i <= 5; i++)
                {
                    string file = i == 0 ? paths.ConfigPath : Backup(i);
                    AppState state;
                    int loadedVersion;
                    try
                    {
                        string data = File.ReadAllText(file, Utf8).Trim();
                        if (!data.StartsWith("{") || !data.EndsWith("}")) throw new InvalidDataException();
                        state = json.Deserialize<AppState>(data);
                        if (state == null) throw new InvalidDataException();
                        loadedVersion = state.SchemaVersion;
                        state.Normalize();
                    }
                    catch (FileNotFoundException) { continue; }
                    catch (DirectoryNotFoundException) { continue; }
                    // 暂时无法读取时保留主文件，避免把共享冲突当作内容损坏。
                    catch (UnauthorizedAccessException) { throw; }
                    catch (IOException) { throw; }
                    catch (Exception ex)
                    {
                        if (ex is OutOfMemoryException) throw;
                        Warn("配置读取失败，序号 " + i + "，" + ex.GetType().Name);
                        continue;
                    }
                    if (i > 0)
                    {
                        Warn("使用配置备份 " + i);
                        // 恢复时保留完整备份链，避免把损坏的主文件写入第一份备份。
                        try { Publish(paths.ConfigPath, Utf8.GetBytes(Pretty(json.Serialize(state))), null); }
                        catch (IOException) { Warn("配置恢复写入失败"); }
                        catch (UnauthorizedAccessException) { Warn("配置恢复写入被拒绝"); }
                    }
                    else if (loadedVersion < AppState.CurrentSchemaVersion)
                    {
                        try { Publish(paths.ConfigPath, Utf8.GetBytes(Pretty(json.Serialize(state))), null); }
                        catch (IOException) { Warn("配置版本迁移写入失败"); }
                        catch (UnauthorizedAccessException) { Warn("配置版本迁移写入被拒绝"); }
                    }
                    return state;
                }
                return DefaultStateFactory.CreateDefault();
            }
        }

        private static string Pretty(string input)
        {
            StringBuilder output = new StringBuilder();
            bool quoted = false, escaped = false;
            int depth = 0;
            for (int i = 0; i < input.Length; i++)
            {
                char c = input[i];
                if (quoted)
                {
                    output.Append(c);
                    if (escaped) escaped = false;
                    else if (c == '\\') escaped = true;
                    else if (c == '"') quoted = false;
                    continue;
                }
                switch (c)
                {
                    case '"': quoted = true; output.Append(c); break;
                    case '{':
                    case '[':
                        output.Append(c);
                        if (input[i + 1] == '}' || input[i + 1] == ']') output.Append(input[++i]);
                        else output.AppendLine().Append(' ', 2 * ++depth);
                        break;
                    case '}':
                    case ']': output.AppendLine().Append(' ', 2 * --depth).Append(c); break;
                    case ',': output.Append(c).AppendLine().Append(' ', 2 * depth); break;
                    case ':': output.Append(": "); break;
                    default: output.Append(c); break;
                }
            }
            return output.ToString();
        }
    }
}
