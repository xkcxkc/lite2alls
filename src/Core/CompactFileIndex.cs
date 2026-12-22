using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Threading;

namespace Lite2alls.Core
{
    public sealed class CompactFileIndex
    {
        private const int Magic = 0x4953324C, Version = 1; // 小端 L2SI
        private const byte DirectoryFlag = 1, DeletedFlag = 2, NonAsciiFlag = 4;
        private static readonly DateTime Epoch = new DateTime(2000, 1, 1, 0, 0, 0, DateTimeKind.Utc);
        private readonly ReaderWriterLockSlim gate = new ReaderWriterLockSlim();
        private Storage storage = new Storage();

        internal struct IndexEntry
        {
            public int ParentIndex, NameOffset, PinyinOffset;
            public ushort NameByteLen;
            public short ModifiedDays;
            public byte PinyinLen, Flags, Depth;
            public bool IsDirectory { get { return (Flags & DirectoryFlag) != 0; } }
            public bool Deleted { get { return (Flags & DeletedFlag) != 0; } }
        }

        internal struct Bytes
        {
            public readonly byte[] Data;
            public readonly int Start, Length;

            public Bytes(byte[] data, int start, int length)
            {
                Data = data;
                Start = start;
                Length = length;
            }

            public override string ToString()
            {
                return Encoding.UTF8.GetString(Data, Start, Length);
            }
        }

        // 每条记录的字节连续存放，块尾不足时直接从下一块开始。
        private sealed class BytePool
        {
            private const int Shift = 20, Size = 1 << Shift, Mask = Size - 1;
            private readonly List<byte[]> blocks = new List<byte[]>();
            private int used;
            public long Capacity { get { return (long)blocks.Count * Size; } }

            public int Append(string text, int length)
            {
                if ((used & Mask) + length > Size) used = checked((used | Mask) + 1);
                int offset = used;
                if ((offset >> Shift) == blocks.Count) blocks.Add(new byte[Size]);
                used = checked(used + length);
                Encoding.UTF8.GetBytes(text, 0, text.Length, blocks[offset >> Shift], offset & Mask);
                return offset;
            }

            public Bytes Slice(int offset, int length)
            {
                return new Bytes(blocks[offset >> Shift], offset & Mask, length);
            }

            public void DiscardLast(int offset) { used = offset; }

            public bool Contains(int offset, int length)
            {
                return offset >= 0 && offset <= used - length && (offset & Mask) + length <= Size;
            }

            public void Write(BinaryWriter writer)
            {
                writer.Write(used);
                int remaining = used;
                foreach (byte[] block in blocks)
                {
                    int size = Math.Min(remaining, Size);
                    writer.Write(block, 0, size);
                    remaining -= size;
                }
            }

            public void Read(BinaryReader reader)
            {
                used = reader.ReadInt32();
                if (used < 0 || used > reader.BaseStream.Length - reader.BaseStream.Position)
                    throw new InvalidDataException();
                int remaining = used;
                while (remaining > 0)
                {
                    byte[] block = new byte[Size];
                    int size = Math.Min(remaining, Size);
                    int pos = 0;
                    while (pos < size)
                    {
                        int n = reader.Read(block, pos, size - pos);
                        if (n == 0) throw new EndOfStreamException();
                        pos += n;
                    }
                    blocks.Add(block);
                    remaining -= size;
                }
            }
        }

        internal static short Days(DateTime date)
        {
            return (short)Math.Max(short.MinValue, Math.Min(short.MaxValue, (date.Date - Epoch).Days));
        }

        internal static string Normalize(string path)
        {
            string full = Path.GetFullPath(path);
            return full.Length == Path.GetPathRoot(full).Length ? full : full.TrimEnd('\\', '/');
        }

        internal sealed class Storage
        {
            internal readonly List<IndexEntry> Entries = new List<IndexEntry>();
            private readonly BytePool names = new BytePool(), initials = new BytePool();
            private readonly Dictionary<string, int> folders = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
            private long folderChars;
            private int files;
            internal int FileCount { get { return files; } }
            internal int FolderCount { get { return folders.Count; } }

            // 开放寻址表只保存文件序号加一。0 表示空位，-1 表示已删除。
            private int[] slots = new int[16];
            private int occupied;
            internal long Memory
            {
                get
                {
                    return 20L * Entries.Capacity + 4L * slots.Length + names.Capacity + initials.Capacity
                        + 2L * folderChars + 64L * folders.Count;
                }
            }

            internal Bytes Name(IndexEntry e) { return names.Slice(e.NameOffset, e.NameByteLen); }
            internal Bytes Pinyin(IndexEntry e) { return initials.Slice(e.PinyinOffset, e.PinyinLen); }

            internal string FullPath(int id)
            {
                IndexEntry e = Entries[id];
                string name = Name(e).ToString();
                return e.ParentIndex < 0 ? name : Path.Combine(FullPath(e.ParentIndex), name);
            }

            internal string ParentPath(int id)
            {
                int parent = Entries[id].ParentIndex;
                return parent < 0 ? "" : FullPath(parent);
            }

            private static int Hash(int parent, Bytes name)
            {
                int hash = parent;
                for (int i = name.Start; i < name.Start + name.Length; i++)
                {
                    int c = name.Data[i];
                    hash = unchecked((hash * 16777619) ^ (c >= 'A' && c <= 'Z' ? c + 32 : c));
                }
                return hash;
            }

            private int Slot(int parent, Bytes name)
            {
                int mask = slots.Length - 1, empty = -1;
                int pos = Hash(parent, name) & mask;
                while (slots[pos] != 0)
                {
                    if (slots[pos] < 0)
                    {
                        if (empty < 0) empty = pos;
                    }
                    else
                    {
                        IndexEntry e = Entries[slots[pos] - 1];
                        if (e.ParentIndex == parent && e.NameByteLen == name.Length)
                        {
                            Bytes other = Name(e);
                            int j = 0;
                            for (; j < name.Length; j++)
                            {
                                int a = name.Data[name.Start + j], b = other.Data[other.Start + j];
                                if (a != b && ((a ^ b) != 32 || (a | 32) < 'a' || (a | 32) > 'z')) break;
                            }
                            if (j == name.Length) return pos;
                        }
                    }
                    pos = (pos + 1) & mask;
                }
                return empty >= 0 ? empty : pos;
            }

            private int FileSlot(int parent, string name)
            {
                byte[] bytes = Encoding.UTF8.GetBytes(name);
                return Slot(parent, new Bytes(bytes, 0, bytes.Length));
            }

            private void RegisterFile(int id, int pos = -1)
            {
                if (occupied * 4L >= slots.Length * 3L)
                {
                    int capacity = files * 2L >= slots.Length ? checked(slots.Length * 2) : slots.Length;
                    slots = new int[capacity];
                    occupied = files = 0;
                    pos = -1;
                    for (int i = 0; i < id; i++)
                        if (!Entries[i].Deleted && !Entries[i].IsDirectory) RegisterFile(i);
                }
                IndexEntry e = Entries[id];
                if (pos < 0) pos = Slot(e.ParentIndex, Name(e));
                if (slots[pos] > 0) throw new InvalidDataException();
                if (slots[pos] == 0) occupied++;
                slots[pos] = id + 1;
                files++;
            }

            internal int Find(string path)
            {
                int parent;
                if (folders.TryGetValue(path, out parent)) return parent;
                string dir = Path.GetDirectoryName(path);
                return dir != null && folders.TryGetValue(dir, out parent)
                    ? slots[FileSlot(parent, Path.GetFileName(path))] - 1 : -1;
            }

            private int EnsureParent(string path)
            {
                string dir = Path.GetDirectoryName(path);
                if (dir == null) return -1;
                int parent;
                if (folders.TryGetValue(dir, out parent)) return parent;
                string ancestor = Path.GetDirectoryName(dir);
                while (ancestor != null && !folders.ContainsKey(ancestor))
                    ancestor = Path.GetDirectoryName(ancestor);
                return ancestor == null ? Add(-1, dir, true, Epoch) : AddPath(dir, true, Epoch);
            }

            internal int AddPath(string path, bool directory, DateTime modified)
            {
                int id;
                if (directory && folders.TryGetValue(path, out id)) return Update(id, modified);
                int parent = EnsureParent(path);
                return Add(parent, parent < 0 ? path : Path.GetFileName(path), directory, modified);
            }

            private int Update(int id, DateTime modified)
            {
                IndexEntry e = Entries[id];
                e.ModifiedDays = Days(modified);
                Entries[id] = e;
                return id;
            }

            internal int Add(int parent, string name, bool directory, DateTime modified)
            {
                if (parent == -1 && directory) name = Normalize(name);
                else if (parent < 0 || parent >= Entries.Count || Entries[parent].Deleted || !Entries[parent].IsDirectory)
                    throw new ArgumentOutOfRangeException("parent");
                else if (string.IsNullOrEmpty(name) || name == "." || name == ".." ||
                    name.IndexOf('\\') >= 0 || name.IndexOf('/') >= 0 || name.IndexOf(':') >= 0)
                    throw new ArgumentException("无效的文件名", "name");

                string path = null;
                if (directory)
                {
                    path = parent < 0 ? name : Path.Combine(FullPath(parent), name);
                    int existing;
                    if (folders.TryGetValue(path, out existing)) return Update(existing, modified);
                }

                int len = Encoding.UTF8.GetByteCount(name);
                if (len > ushort.MaxValue) throw new PathTooLongException();
                // 在写锁内直接编码至池尾，重复事件只更新日期并回退写入位置。
                int offset = names.Append(name, len);
                int slot = directory ? -1 : Slot(parent, names.Slice(offset, len));
                if (slot >= 0 && slots[slot] > 0)
                {
                    names.DiscardLast(offset);
                    return Update(slots[slot] - 1, modified);
                }
                IndexEntry e = new IndexEntry {
                    ParentIndex = parent, NameOffset = offset, NameByteLen = (ushort)len,
                    Flags = directory ? DirectoryFlag : (byte)0, ModifiedDays = Days(modified),
                    Depth = parent < 0 ? (byte)0 : (byte)Math.Min(255, Entries[parent].Depth + 1)
                };
                if (len > name.Length)
                {
                    e.Flags |= NonAsciiFlag;
                    string py = PinyinSearch.Initials(name);
                    if (py.Length > byte.MaxValue) py = py.Substring(0, byte.MaxValue);
                    e.PinyinLen = (byte)py.Length;
                    if (py.Length != 0) e.PinyinOffset = initials.Append(py, py.Length);
                }
                int id = Entries.Count;
                Entries.Add(e);
                if (directory)
                {
                    folders.Add(path, id);
                    folderChars += path.Length;
                }
                else RegisterFile(id, slot);
                return id;
            }

            // 父节点总是先于子节点插入，单次正向遍历即可传播目录变更。
            internal bool Change(string path, string destination)
            {
                int id = Find(path);
                if (id < 0) return false;
                IndexEntry original = Entries[id];
                int replacement = -1;
                if (destination != null)
                {
                    if (path == destination) return true;
                    int conflict = Find(destination);
                    if (conflict >= 0 && conflict != id) return false;
                    string parent = Path.GetDirectoryName(destination);
                    if (parent == null && !original.IsDirectory) return false;
                    while (parent != null && !folders.ContainsKey(parent))
                    {
                        if (Find(parent) >= 0) return false;
                        parent = Path.GetDirectoryName(parent);
                    }
                    if (original.IsDirectory && destination.StartsWith(path.TrimEnd('\\') + "\\", StringComparison.OrdinalIgnoreCase))
                        return false;
                }
                Delete(id);
                if (destination != null)
                {
                    DateTime modified = Epoch.AddDays(original.ModifiedDays);
                    replacement = original.ParentIndex < 0 ? Add(-1, destination, true, modified)
                        : AddPath(destination, original.IsDirectory, modified);
                }
                if (!original.IsDirectory) return true;

                var moved = new Dictionary<int, int> { { id, replacement } };
                int count = Entries.Count;
                for (int i = id + 1; i < count; i++)
                {
                    IndexEntry e = Entries[i];
                    int parent;
                    if (e.Deleted || !moved.TryGetValue(e.ParentIndex, out parent)) continue;
                    Delete(i);
                    int next = -1;
                    if (parent >= 0)
                    {
                        e.ParentIndex = parent;
                        e.Depth = (byte)Math.Min(255, Entries[parent].Depth + 1);
                        next = Entries.Count;
                        Entries.Add(e);
                        if (e.IsDirectory)
                        {
                            string newPath = FullPath(next);
                            folders.Add(newPath, next);
                            folderChars += newPath.Length;
                        }
                        else RegisterFile(next);
                    }
                    if (e.IsDirectory) moved.Add(i, next);
                }
                return true;
            }

            private void Delete(int id)
            {
                IndexEntry e = Entries[id];
                if (e.IsDirectory)
                {
                    string path = FullPath(id);
                    folders.Remove(path);
                    folderChars -= path.Length;
                }
                else
                {
                    slots[Slot(e.ParentIndex, Name(e))] = -1;
                    files--;
                }
                e.Flags |= DeletedFlag;
                Entries[id] = e;
            }

            internal void Write(BinaryWriter writer)
            {
                names.Write(writer);
                initials.Write(writer);
                writer.Write(Entries.Count);
                foreach (IndexEntry e in Entries)
                {
                    writer.Write(e.ParentIndex);
                    writer.Write(e.NameOffset);
                    writer.Write(e.NameByteLen);
                    writer.Write(e.PinyinOffset);
                    writer.Write(e.PinyinLen);
                    writer.Write(e.Flags);
                    writer.Write(e.Depth);
                    writer.Write(e.ModifiedDays);
                }
            }

            private static bool ValidChildName(Bytes name)
            {
                int start = name.Start;
                if (name.Data[start] == '.' && (name.Length == 1 ||
                    (name.Length == 2 && name.Data[start + 1] == '.'))) return false;
                for (int i = start; i < start + name.Length; i++)
                {
                    byte b = name.Data[i];
                    if (b < 32 || b == '\\' || b == '/' || b == ':' || b == '"' || b == '<' ||
                        b == '>' || b == '|' || b == '?' || b == '*') return false;
                }
                return true;
            }

            internal void Read(BinaryReader reader)
            {
                names.Read(reader);
                initials.Read(reader);
                int count = reader.ReadInt32();
                if (count < 0 || count * 19L != reader.BaseStream.Length - reader.BaseStream.Position)
                    throw new InvalidDataException();
                Entries.Capacity = count;
                for (int i = 0; i < count; i++)
                {
                    IndexEntry e = new IndexEntry {
                        ParentIndex = reader.ReadInt32(), NameOffset = reader.ReadInt32(),
                        NameByteLen = reader.ReadUInt16(), PinyinOffset = reader.ReadInt32(),
                        PinyinLen = reader.ReadByte(), Flags = reader.ReadByte(),
                        Depth = reader.ReadByte(), ModifiedDays = reader.ReadInt16()
                    };
                    int p = e.ParentIndex;
                    if (p < -1 || p >= i || e.Flags > 7 || e.NameByteLen == 0 ||
                        !names.Contains(e.NameOffset, e.NameByteLen) || !initials.Contains(e.PinyinOffset, e.PinyinLen) ||
                        (p >= 0 && !ValidChildName(Name(e))) ||
                        (e.PinyinLen != 0 && (e.Flags & NonAsciiFlag) == 0) ||
                        (p < 0 ? !e.IsDirectory || e.Depth != 0 : !Entries[p].IsDirectory ||
                         (!e.Deleted && Entries[p].Deleted) || e.Depth != Math.Min(255, Entries[p].Depth + 1)))
                        throw new InvalidDataException();
                    Entries.Add(e);
                    if (e.Deleted) continue;
                    if (e.IsDirectory)
                    {
                        string path = FullPath(i);
                        if (Normalize(path) != path) throw new InvalidDataException();
                        folders.Add(path, i);
                        folderChars += path.Length;
                    }
                    else RegisterFile(i);
                }
            }
        }

        internal T Read<T>(Func<Storage, T> action)
        {
            gate.EnterReadLock();
            try { return action(storage); }
            finally { gate.ExitReadLock(); }
        }

        public int FileCount { get { return Read(s => s.FileCount); } }
        public int FolderCount { get { return Read(s => s.FolderCount); } }
        public bool Empty { get { return Read(s => s.FileCount + s.FolderCount == 0); } }
        internal bool NeedsCompaction
        {
            get { return Read(s => s.Entries.Count - s.FileCount - s.FolderCount > Math.Max(4096, s.Entries.Count / 4)); }
        }
        public long EstimatedMemoryBytes { get { return Read(s => s.Memory); } }

        public string GetFullPath(int index) { return Read(s => s.FullPath(index)); }
        public string GetParentPath(int index) { return Read(s => s.ParentPath(index)); }

        public int AddEntry(int parentIndex, string name, bool isDirectory, DateTime modifiedUtc)
        {
            gate.EnterWriteLock();
            try { return storage.Add(parentIndex, name, isDirectory, modifiedUtc); }
            finally { gate.ExitWriteLock(); }
        }

        public int AddEntry(string fullPath, bool isDirectory, DateTime modifiedUtc)
        {
            gate.EnterWriteLock();
            try { return storage.AddPath(Normalize(fullPath), isDirectory, modifiedUtc); }
            finally { gate.ExitWriteLock(); }
        }

        public bool MarkDeleted(string fullPath)
        {
            gate.EnterWriteLock();
            try { return storage.Change(Normalize(fullPath), null); }
            finally { gate.ExitWriteLock(); }
        }

        public bool RenameEntry(string oldPath, string newPath)
        {
            gate.EnterWriteLock();
            try { return storage.Change(Normalize(oldPath), Normalize(newPath)); }
            finally { gate.ExitWriteLock(); }
        }

        public void SaveBinary(string path, string rootsFingerprint)
        {
            path = Path.GetFullPath(path);
            Directory.CreateDirectory(Path.GetDirectoryName(path));
            string temp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
            try
            {
                using (FileStream stream = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None, 65536))
                using (BinaryWriter writer = new BinaryWriter(stream))
                {
                    writer.Write(Magic);
                    writer.Write(Version);
                    writer.Write(rootsFingerprint ?? "");
                    gate.EnterReadLock();
                    try { storage.Write(writer); }
                    finally { gate.ExitReadLock(); }
                    writer.Flush();
                    stream.Flush(true);
                }
                if (File.Exists(path)) File.Replace(temp, path, null);
                else File.Move(temp, path);
            }
            finally { if (File.Exists(temp)) File.Delete(temp); }
        }

        public bool TryLoadBinary(string path, string expectedFingerprint)
        {
            try
            {
                Storage loaded = new Storage();
                using (FileStream stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read | FileShare.Delete, 65536))
                using (BinaryReader reader = new BinaryReader(stream))
                {
                    if (reader.ReadInt32() != Magic || reader.ReadInt32() != Version ||
                        reader.ReadString() != (expectedFingerprint ?? "")) return false;
                    loaded.Read(reader);
                }
                gate.EnterWriteLock();
                try { storage = loaded; }
                finally { gate.ExitWriteLock(); }
                return true;
            }
            catch (IOException) { return false; }
            catch (InvalidDataException) { return false; }
            catch (UnauthorizedAccessException) { return false; }
            catch (ArgumentException) { return false; }
            catch (NotSupportedException) { return false; }
            catch (FormatException) { return false; }
        }
    }
}
