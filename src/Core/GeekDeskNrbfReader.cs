using System;
using System.IO;
using System.Text;
using System.Globalization;
using System.Collections.Generic;

namespace Lite2alls.Core
{
    public sealed class GeekDeskCategoryPreview
    {
        public string MenuId, Name, Geometry, Color, MenuType, LinkPath;
        public int AppCount, EmbeddedPngCount;
    }

    public class GeekDeskImportPreview
    {
        public List<GeekDeskCategoryPreview> Categories = new List<GeekDeskCategoryPreview>();
        public List<string> Warnings = new List<string>();
        public int TotalApps, EmbeddedPngCount, SkippedEncryptedCount, DuplicateCount;
    }

    public sealed class GeekDeskImportResult : GeekDeskImportPreview
    {
        public int ImportedApps, UpdatedApps, ImportedCategories;
    }

    public static class GeekDeskNrbfReader
    {
        // 仅保留字段、标量和对象编号，不加载流中声明的程序集或类型。
        private sealed class Metadata
        {
            public string[] Names;
            public byte[] Types;
            public byte[] Primitive;
        }

        private sealed class Reference
        {
            public int Id;
        }

        private sealed class Node : Dictionary<string, object>
        {
            public Node() : base(StringComparer.OrdinalIgnoreCase) { }
        }

        private sealed class Parser
        {
            private readonly BinaryReader input;
            private readonly Dictionary<int, Metadata> schemas = new Dictionary<int, Metadata>();
            private readonly Dictionary<int, object> objects = new Dictionary<int, object>();
            private int slots = 8000000;
            private int depth;

            public Parser(BinaryReader input) { this.input = input; }

            private int I32() { return input.ReadInt32(); }
            private byte U8() { return input.ReadByte(); }
            private static InvalidDataException Bad() { return new InvalidDataException("NRBF 数据无效或超出读取限制"); }

            private void Reserve(int count)
            {
                if (count < 0 || count > slots) throw Bad();
                slots -= count;
            }

            private object Register(int id, object value)
            {
                if (id == 0 || objects.ContainsKey(id)) throw Bad();
                Reserve(1);
                objects.Add(id, value);
                return value;
            }

            public object Read()
            {
                if (U8() != 0) throw Bad();
                int root = I32();
                I32();
                if (I32() != 1 || I32() != 0) throw Bad();
                for (;;)
                {
                    byte type = Next();
                    if (type == 11) break;
                    Record(type);
                }
                return Resolve(new Reference { Id = root });
            }

            private byte Next()
            {
                byte type = U8();
                while (type == 12)
                {
                    I32();
                    input.ReadString();
                    type = U8();
                }
                return type;
            }

            private object Record(byte type)
            {
                if (++depth > 128) throw Bad();
                try
                {
                    switch (type)
                    {
                        case 1: case 4: case 5: return ReadClass(type);
                        case 6: return Register(I32(), input.ReadString());
                        case 7: case 15: case 16: case 17: return ReadArray(type);
                        case 8: return Primitive(U8());
                        case 9: return new Reference { Id = I32() };
                        case 10: return null;
                        default: throw Bad();
                    }
                }
                finally { depth--; }
            }

            private object Primitive(byte kind)
            {
                switch (kind)
                {
                    case 1: return input.ReadBoolean();
                    case 2: return U8();
                    case 3: return input.ReadChar();
                    case 5: return decimal.Parse(input.ReadString(), CultureInfo.InvariantCulture);
                    case 6: return input.ReadDouble();
                    case 7: return input.ReadInt16();
                    case 8: return I32();
                    case 9: return input.ReadInt64();
                    case 10: return input.ReadSByte();
                    case 11: return input.ReadSingle();
                    case 12: return TimeSpan.FromTicks(input.ReadInt64());
                    case 13:
                        ulong raw = input.ReadUInt64();
                        return new DateTime((long)(raw & 0x3FFFFFFFFFFFFFFFUL),
                            (DateTimeKind)Math.Min(2, (int)(raw >> 62)));
                    case 14: return input.ReadUInt16();
                    case 15: return input.ReadUInt32();
                    case 16: return input.ReadUInt64();
                    case 17: return null;
                    case 18: return input.ReadString();
                    default: throw Bad();
                }
            }

            private byte Additional(byte type)
            {
                switch (type)
                {
                    case 0: case 7: return U8();
                    case 1: case 2: case 5: case 6: return 0;
                    case 3: input.ReadString(); return 0;
                    case 4: input.ReadString(); I32(); return 0;
                    default: throw Bad();
                }
            }

            private object ReadClass(byte type)
            {
                int id = I32();
                Metadata m;
                if (type == 1)
                {
                    if (!schemas.TryGetValue(I32(), out m)) throw Bad();
                }
                else
                {
                    input.ReadString();
                    int count = I32();
                    if (count < 0 || count > 65536) throw Bad();
                    Reserve(count);
                    m = new Metadata { Names = new string[count], Types = new byte[count], Primitive = new byte[count] };
                    for (int i = 0; i < count; i++) m.Names[i] = input.ReadString();
                    for (int i = 0; i < count; i++) m.Types[i] = U8();
                    for (int i = 0; i < count; i++) m.Primitive[i] = Additional(m.Types[i]);
                    if (type == 5) I32();
                    schemas.Add(id, m);
                }
                Node node = new Node();
                Register(id, node);
                Reserve(m.Names.Length);
                for (int i = 0; i < m.Names.Length; i++)
                    node[m.Names[i]] = m.Types[i] == 0 ? Primitive(m.Primitive[i]) : Record(Next());
                return node;
            }

            private object ReadArray(byte type)
            {
                int id = I32(), count;
                byte kind, primitive;
                if (type == 7)
                {
                    byte shape = U8();
                    int rank = I32();
                    if (shape > 5 || rank < 1 || rank > 32) throw Bad();
                    count = 1;
                    for (int i = 0; i < rank; i++)
                    {
                        int size = I32();
                        if (size < 0) throw Bad();
                        count = checked(count * size);
                    }
                    if (shape >= 3) for (int i = 0; i < rank; i++) I32();
                    kind = U8();
                    primitive = Additional(kind);
                }
                else
                {
                    count = I32();
                    kind = (byte)(type == 15 ? 0 : type == 16 ? 2 : 1);
                    primitive = Additional(kind);
                }
                if (count < 0) throw Bad();
                if (kind == 0 && primitive == 2)
                {
                    if (count > input.BaseStream.Length - input.BaseStream.Position) throw Bad();
                    byte[] data = input.ReadBytes(count);
                    if (data.Length != count) throw Bad();
                    return Register(id, data);
                }
                Reserve(count);
                object[] values = new object[count];
                Register(id, values);
                for (int index = 0; index < count;)
                {
                    if (kind == 0) values[index++] = Primitive(primitive);
                    else
                    {
                        byte record = Next();
                        if (record == 13 || record == 14)
                        {
                            int run = record == 13 ? U8() : I32();
                            if (run < 1 || run > count - index) throw Bad();
                            index += run;
                        }
                        else values[index++] = Record(record);
                    }
                }
                return values;
            }

            // 全流读取完毕后按需解引用，允许前向引用及对象环。
            private object Resolve(object value)
            {
                Reference reference = value as Reference;
                if (reference != null && !objects.TryGetValue(reference.Id, out value)) throw Bad();
                return value;
            }

            public object Field(object item, string field)
            {
                Node node = Resolve(item) as Node;
                object value;
                if (node == null) return null;
                if (node.TryGetValue(field, out value) || node.TryGetValue("<" + field + ">k__BackingField", out value))
                    return Resolve(value);
                return null;
            }

            public string Text(object item, string field)
            {
                object value = Field(item, field);
                if (value is Node) value = Field(value, "value__");
                return Convert.ToString(value, CultureInfo.InvariantCulture) ?? "";
            }

            public IEnumerable<object> Items(object collection)
            {
                if (collection == null) yield break;
                object list = Field(collection, "Collection`1+items") ?? Field(collection, "items") ?? collection;
                object[] items = Field(list, "_items") as object[];
                object size = Field(list, "_size");
                if (items == null || !(size is int) || (int)size < 0 || (int)size > items.Length) throw Bad();
                for (int i = 0; i < (int)size; i++)
                {
                    object value = Resolve(items[i]);
                    if (value != null) yield return value;
                }
            }
        }

        private static string Key(params string[] parts)
        {
            StringBuilder sb = new StringBuilder();
            foreach (string part in parts) sb.Append(part.Length).Append(':').Append(part);
            return "GeekDesk:" + IconCacheStore.Hash(Encoding.UTF8.GetBytes(sb.ToString()));
        }

        public static GeekDeskImportPreview Preview(string filePath)
        {
            return Read(filePath, null, null, false);
        }

        public static GeekDeskImportResult ImportIntoState(string filePath, AppState state,
            IconCacheStore iconCache, bool overwriteExisting)
        {
            if (state == null || iconCache == null) throw new ArgumentNullException();
            return Read(filePath, state, iconCache, overwriteExisting);
        }

        private static GeekDeskImportResult Read(string path, AppState state, IconCacheStore cache, bool overwrite)
        {
            GeekDeskImportResult result = new GeekDeskImportResult();
            Parser parser;
            object root;
            using (FileStream file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
            using (BinaryReader input = new BinaryReader(file, new UTF8Encoding(false, true)))
            {
                parser = new Parser(input);
                root = parser.Read();
            }
            object menus = parser.Field(root, "menuList");
            if (menus == null) throw new InvalidDataException("缺少菜单集合");
            HashSet<string> seen = new HashSet<string>(StringComparer.Ordinal);
            Dictionary<string, AppEntry> byKey = new Dictionary<string, AppEntry>();
            Dictionary<string, CategoryItem> categories = new Dictionary<string, CategoryItem>();
            List<Action> pending = new List<Action>();
            if (state != null)
            {
                state.Normalize();
                foreach (CategoryItem category in state.Launcher.Categories)
                {
                    categories[category.Id] = category;
                    foreach (AppEntry entry in category.Items)
                        if (!string.IsNullOrEmpty(entry.SourceKey)) byKey[entry.SourceKey] = entry;
                }
            }
            foreach (object menu in parser.Items(menus))
            {
                if (Convert.ToBoolean(parser.Field(menu, "isEncrypt"), CultureInfo.InvariantCulture))
                {
                    result.SkippedEncryptedCount++;
                    result.Warnings.Add("已跳过加密分类");
                    continue;
                }
                GeekDeskCategoryPreview info = new GeekDeskCategoryPreview {
                    MenuId = parser.Text(menu, "menuId"), Name = parser.Text(menu, "menuName"),
                    Geometry = parser.Text(menu, "menuGeometry"), Color = parser.Text(menu, "geometryColor"),
                    MenuType = parser.Text(menu, "menuType"), LinkPath = parser.Text(menu, "linkPath")
                };
                result.Categories.Add(info);
                string id = Key("menu", string.IsNullOrEmpty(info.MenuId) ? info.Name : info.MenuId);
                CategoryItem target;
                if (!categories.TryGetValue(id, out target))
                {
                    target = new CategoryItem { Id = id, Name = info.Name, IconKey = info.Geometry, Color = info.Color };
                    categories[id] = target;
                    if (state != null)
                    {
                        pending.Add(() => state.Launcher.Categories.Add(target));
                        result.ImportedCategories++;
                    }
                }
                else if (overwrite)
                {
                    pending.Add(delegate {
                        target.Name = info.Name;
                        target.IconKey = info.Geometry;
                        target.Color = info.Color;
                    });
                }
                foreach (object icon in parser.Items(parser.Field(menu, "iconList")))
                {
                    info.AppCount++;
                    result.TotalApps++;
                    byte[] png = parser.Field(icon, "imageByteArr") as byte[];
                    if (!IconCacheStore.IsPng(png)) png = parser.Field(icon, "defaultImage") as byte[];
                    if (IconCacheStore.IsPng(png))
                    {
                        result.EmbeddedPngCount++;
                        info.EmbeddedPngCount++;
                    }
                    else png = null;
                    string name = parser.Text(icon, "name"), file = parser.Text(icon, "path");
                    string link = parser.Text(icon, "lnkPath"), args = parser.Text(icon, "startArg");
                    string relative = parser.Text(icon, "relativePath");
                    if (file.Length == 0) file = relative;
                    string key = Key(id, file.ToUpperInvariant(), link.ToUpperInvariant(), args,
                        file.Length + link.Length == 0 ? name : "");
                    if (!seen.Add(key)) { result.DuplicateCount++; continue; }
                    if (state == null) continue;
                    AppEntry item;
                    if (byKey.TryGetValue(key, out item))
                    {
                        result.DuplicateCount++;
                        if (!overwrite) continue;
                        result.UpdatedApps++;
                    }
                    else
                    {
                        item = new AppEntry { SourceKey = key };
                        pending.Add(() => target.Items.Add(item));
                        result.ImportedApps++;
                    }
                    int count;
                    int.TryParse(parser.Text(icon, "count"), out count);
                    bool admin = Convert.ToBoolean(parser.Field(icon, "adminStartUp"), CultureInfo.InvariantCulture);
                    string hash = png == null ? null : cache.SavePng(png);
                    pending.Add(delegate {
                        item.Name = name;
                        item.TargetPath = file;
                        item.LnkPath = link;
                        item.Arguments = args;
                        item.RunAsAdmin = admin;
                        item.LaunchCount = Math.Max(0, count);
                        item.IconHash = hash;
                    });
                }
            }
            if (state != null)
            {
                foreach (Action apply in pending) apply();
                if (!state.ImportedSources.Contains("GeekDesk")) state.ImportedSources.Add("GeekDesk");
            }
            return result;
        }
    }
}
