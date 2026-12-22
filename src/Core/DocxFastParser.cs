using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Text;
using System.Xml;
using System.Xml.Linq;

namespace Lite2alls.Core
{
    public static class DocxFastParser
    {
        private const int MaxImages = 20;
        private const int MaxImageBytes = 8 * 1024 * 1024;
        private const int MaxDepth = 48;

        public static DocxRenderResult Parse(string path)
        {
            using (FileStream stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
            using (ZipArchive archive = new ZipArchive(stream, ZipArchiveMode.Read))
            {
                return new Renderer(archive).Render();
            }
        }

        private sealed class Renderer
        {
            private readonly ZipArchive archive;
            private readonly DocxRenderResult result = new DocxRenderResult();
            private readonly StringBuilder html = new StringBuilder();
            private readonly Dictionary<string, XElement> styles = new Dictionary<string, XElement>();
            private readonly Dictionary<string, XElement> abstracts = new Dictionary<string, XElement>();
            private readonly Dictionary<string, XElement> numbers = new Dictionary<string, XElement>();
            private readonly Dictionary<string, string> pictures = new Dictionary<string, string>();
            private readonly HashSet<string> invalidPictures = new HashSet<string>();
            private readonly Dictionary<string, string> links = new Dictionary<string, string>();
            private XNamespace w;
            private XNamespace r;
            private XNamespace a;
            private string defaultStyle;
            private int imageBytes;
            private bool inWord;

            public Renderer(ZipArchive archive)
            {
                this.archive = archive;
            }

            public DocxRenderResult Render()
            {
                XElement document = ReadPart("word/document.xml", 16 * 1024 * 1024);
                if (document == null)
                    throw new InvalidDataException("缺少 DOCX 主文档。");

                w = document.Name.Namespace;
                bool strict = w.NamespaceName == "http://purl.oclc.org/ooxml/wordprocessingml/main";
                r = strict ? "http://purl.oclc.org/ooxml/officeDocument/relationships"
                           : "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
                a = strict ? "http://purl.oclc.org/ooxml/drawingml/main"
                           : "http://schemas.openxmlformats.org/drawingml/2006/main";
                XElement body = document.Element(w + "body");
                if (body == null)
                    throw new InvalidDataException("缺少 DOCX 正文。");

                ReadStyles(ReadPart("word/styles.xml"));
                ReadNumbering(ReadPart("word/numbering.xml"));
                ReadRelationships(ReadPart("word/_rels/document.xml.rels"));
                RenderBlocks(body, 0);
                result.Html = html.ToString();
                return result;
            }

            private XElement ReadPart(string name, int limit = 4 * 1024 * 1024)
            {
                ZipArchiveEntry entry = archive.GetEntry(name);
                if (entry == null)
                    return null;
                if (entry.Length > limit)
                    throw new InvalidDataException("DOCX 中的 XML 文件过大，无法快速预览。");

                // 所有部件共用同一个安全读取入口，禁止 DTD 和外部实体。
                XmlReaderSettings settings = new XmlReaderSettings
                {
                    DtdProcessing = DtdProcessing.Prohibit,
                    XmlResolver = null,
                    MaxCharactersInDocument = limit
                };
                using (Stream stream = entry.Open())
                using (XmlReader reader = XmlReader.Create(stream, settings))
                {
                    return XDocument.Load(reader, LoadOptions.PreserveWhitespace).Root;
                }
            }

            private void ReadStyles(XElement root)
            {
                if (root == null)
                    return;
                foreach (XElement style in root.Elements(w + "style"))
                {
                    string id = (string)style.Attribute(w + "styleId");
                    if (String.IsNullOrEmpty(id))
                        continue;
                    styles[id] = style;
                    if ((string)style.Attribute(w + "type") == "paragraph" &&
                        IsEnabled((string)style.Attribute(w + "default") ?? "0"))
                        defaultStyle = id;
                }
            }

            private void ReadNumbering(XElement root)
            {
                if (root == null)
                    return;
                foreach (XElement item in root.Elements(w + "abstractNum"))
                {
                    string id = (string)item.Attribute(w + "abstractNumId");
                    if (id != null)
                        abstracts[id] = item;
                }
                foreach (XElement item in root.Elements(w + "num"))
                {
                    string id = (string)item.Attribute(w + "numId");
                    if (id != null)
                        numbers[id] = item;
                }
            }

            private void ReadRelationships(XElement root)
            {
                if (root == null)
                    return;
                foreach (XElement item in root.Elements(root.Name.Namespace + "Relationship"))
                {
                    string id = (string)item.Attribute("Id");
                    string type = (string)item.Attribute("Type");
                    string target = (string)item.Attribute("Target");
                    string mode = (string)item.Attribute("TargetMode") ?? "Internal";
                    if (String.IsNullOrEmpty(id) || String.IsNullOrEmpty(target) || target.Length > 4096)
                        continue;
                    if (type == r.NamespaceName + "/image" && mode == "Internal")
                    {
                        string name = PicturePath(target);
                        if (name != null)
                            pictures[id] = name;
                    }
                    else if (type == r.NamespaceName + "/hyperlink" && SafeLink(target))
                        links[id] = target;
                }
            }

            private static bool SafeLink(string value)
            {
                foreach (char ch in value)
                    if (Char.IsControl(ch) || Char.IsWhiteSpace(ch) || ch == '\\')
                        return false;
                Uri uri;
                if (!Uri.TryCreate(value, UriKind.Absolute, out uri))
                    return false;
                return uri.Scheme == Uri.UriSchemeHttp || uri.Scheme == Uri.UriSchemeHttps ||
                       uri.Scheme == Uri.UriSchemeMailto;
            }

            private static string PicturePath(string target)
            {
                // 相对路径以 word/document.xml 为基准。解码后再检查路径，只接受包内媒体。
                string path = Uri.UnescapeDataString(target);
                if (path.StartsWith("//", StringComparison.Ordinal) ||
                    path.IndexOfAny(new[] { '\\', ':', '?', '#', '\0' }) >= 0)
                    return null;
                List<string> parts = new List<string>();
                if (!path.StartsWith("/", StringComparison.Ordinal))
                    parts.Add("word");
                foreach (string part in path.Split('/'))
                {
                    if (part.Length == 0 || part == ".")
                        continue;
                    if (part == "..")
                    {
                        if (parts.Count == 0)
                            return null;
                        parts.RemoveAt(parts.Count - 1);
                    }
                    else
                        parts.Add(part);
                }
                if (parts.Count < 3 || parts[0] != "word" || parts[1] != "media")
                    return null;
                return String.Join("/", parts);
            }

            private string Val(XElement parent, string name)
            {
                XElement element = parent == null ? null : parent.Element(w + name);
                return element == null ? null : (string)element.Attribute(w + "val");
            }

            private static int Heading(string name)
            {
                if (String.IsNullOrEmpty(name))
                    return 0;
                if (name.StartsWith("heading", StringComparison.OrdinalIgnoreCase))
                    name = name.Substring(7);
                else if (name.StartsWith("标题", StringComparison.Ordinal))
                    name = name.Substring(2);
                else
                    return 0;
                name = name.Trim();
                if (name.Length == 0)
                    return 1;
                return name.Length == 1 && name[0] >= '1' && name[0] <= '9'
                    ? Math.Min(6, name[0] - '0') : 0;
            }

            private int ParagraphFormat(XElement properties, out string number, out int level)
            {
                string styleId = Val(properties, "pStyle") ?? defaultStyle;
                string indent = null;
                number = null;
                int heading = -1;
                // 段落直接格式优先，再按 basedOn 逐级回退。限制循环引用的深度。
                for (int step = 0; step < 32; step++)
                {
                    if (properties != null)
                    {
                        int outline;
                        if (heading < 0 && Int32.TryParse(Val(properties, "outlineLvl"), out outline))
                            heading = outline >= 0 && outline < 9 ? Math.Min(6, outline + 1) : 0;
                        XElement num = properties.Element(w + "numPr");
                        number = number ?? Val(num, "numId");
                        indent = indent ?? Val(num, "ilvl");
                    }
                    if (styleId == null)
                        break;
                    XElement style;
                    styles.TryGetValue(styleId, out style);
                    if (heading < 0)
                    {
                        int named = Heading(Val(style, "name"));
                        if (named == 0)
                            named = Heading(styleId);
                        if (named != 0)
                            heading = named;
                    }
                    if (style == null)
                        break;
                    properties = style.Element(w + "pPr");
                    styleId = Val(style, "basedOn");
                }
                if (!Int32.TryParse(indent, out level) || level < 0 || level > 8)
                    level = 0;
                return Math.Max(0, heading);
            }

            private string ListTag(string number, int level)
            {
                XElement num;
                if (!numbers.TryGetValue(number, out num))
                    return "ul";
                string index = level.ToString(CultureInfo.InvariantCulture);
                foreach (XElement item in num.Elements(w + "lvlOverride"))
                    if ((string)item.Attribute(w + "ilvl") == index)
                    {
                        string format = Val(item.Element(w + "lvl"), "numFmt");
                        if (format != null)
                            return format == "bullet" || format == "none" ? "ul" : "ol";
                    }
                XElement definition;
                if (abstracts.TryGetValue(Val(num, "abstractNumId") ?? "", out definition))
                    foreach (XElement item in definition.Elements(w + "lvl"))
                        if ((string)item.Attribute(w + "ilvl") == index)
                        {
                            string format = Val(item, "numFmt");
                            return format == null || format == "bullet" || format == "none" ? "ul" : "ol";
                        }
                return "ul";
            }

            private sealed class ListLevel
            {
                public int Level;
                public string Number;
                public string Tag;
            }

            private void CloseLists(Stack<ListLevel> lists, int level)
            {
                while (lists.Count > 0 && lists.Peek().Level >= level)
                    html.Append("</li></").Append(lists.Pop().Tag).Append('>');
            }

            private void RenderBlocks(XElement parent, int depth)
            {
                CheckDepth(depth);
                Stack<ListLevel> lists = new Stack<ListLevel>();
                foreach (XElement block in parent.Elements())
                {
                    if (block.Name == w + "p")
                    {
                        string number;
                        int level;
                        int heading = ParagraphFormat(block.Element(w + "pPr"), out number, out level);
                        bool listed = !String.IsNullOrEmpty(number) && number != "0";
                        if (listed)
                        {
                            CloseLists(lists, level + 1);
                            if (lists.Count > 0 && lists.Peek().Level == level && lists.Peek().Number != number)
                                CloseLists(lists, level);
                            if (lists.Count > 0 && lists.Peek().Level == level)
                                html.Append("</li><li>");
                            else
                            {
                                string tag = ListTag(number, level);
                                lists.Push(new ListLevel { Level = level, Number = number, Tag = tag });
                                html.Append('<').Append(tag).Append("><li>");
                            }
                        }
                        else
                            CloseLists(lists, 0);

                        result.ParagraphCount++;
                        inWord = false;
                        string wrapper = heading > 0 ? "h" + heading.ToString(CultureInfo.InvariantCulture)
                                                     : listed ? null : "p";
                        if (wrapper != null)
                            html.Append('<').Append(wrapper).Append('>');
                        RenderInline(block, depth + 1);
                        if (wrapper != null)
                            html.Append("</").Append(wrapper).Append('>');
                    }
                    else
                    {
                        CloseLists(lists, 0);
                        if (block.Name == w + "tbl")
                            RenderTable(block, depth + 1);
                        else if (block.Name == w + "sdt" || block.Name == w + "sdtContent" ||
                                 block.Name == w + "customXml" || block.Name == w + "ins")
                            RenderBlocks(block, depth + 1);
                    }
                }
                CloseLists(lists, 0);
            }

            private void RenderTable(XElement table, int depth)
            {
                CheckDepth(depth);
                result.TableCount++;
                html.Append("<table>");
                foreach (XElement row in table.Elements(w + "tr"))
                {
                    html.Append("<tr>");
                    foreach (XElement cell in row.Elements(w + "tc"))
                    {
                        int span;
                        html.Append("<td");
                        if (Int32.TryParse(Val(cell.Element(w + "tcPr"), "gridSpan"), out span) &&
                            span > 1 && span <= 1000)
                            html.Append(" colspan=\"").Append(span.ToString(CultureInfo.InvariantCulture)).Append('"');
                        html.Append('>');
                        RenderBlocks(cell, depth + 1);
                        html.Append("</td>");
                    }
                    html.Append("</tr>");
                }
                html.Append("</table>");
            }

            private static void CheckDepth(int depth)
            {
                if (depth > MaxDepth)
                    throw new InvalidDataException("DOCX 内容嵌套过深。");
            }

            private static bool IsEnabled(string value)
            {
                return value != "0" && value != "off" && value != "false" && value != "none";
            }

            private bool RunFlag(XElement properties, string name)
            {
                return properties != null && properties.Element(w + name) != null && IsEnabled(Val(properties, name));
            }

            private void RenderInline(XElement parent, int depth)
            {
                CheckDepth(depth);
                foreach (XElement item in parent.Elements())
                {
                    if (item.Name == w + "r")
                    {
                        XElement props = item.Element(w + "rPr");
                        bool bold = RunFlag(props, "b");
                        bool italic = RunFlag(props, "i");
                        bool underline = RunFlag(props, "u");
                        bool strike = RunFlag(props, "strike") || RunFlag(props, "dstrike");
                        if (bold) html.Append("<strong>");
                        if (italic) html.Append("<em>");
                        if (underline) html.Append("<u>");
                        if (strike) html.Append("<s>");
                        RenderInline(item, depth + 1);
                        if (strike) html.Append("</s>");
                        if (underline) html.Append("</u>");
                        if (italic) html.Append("</em>");
                        if (bold) html.Append("</strong>");
                    }
                    else if (item.Name == w + "t")
                    {
                        string text = item.Value;
                        CountWords(text);
                        html.Append(WebUtility.HtmlEncode(text));
                    }
                    else if (item.Name == w + "tab" || item.Name == w + "br" || item.Name == w + "cr")
                    {
                        inWord = false;
                        html.Append(item.Name == w + "tab" ? "&#8195;" : "<br>");
                    }
                    else if (item.Name == w + "hyperlink")
                    {
                        string href;
                        string anchor = (string)item.Attribute(w + "anchor");
                        if (!links.TryGetValue((string)item.Attribute(r + "id") ?? "", out href) &&
                            !String.IsNullOrEmpty(anchor))
                            href = "#docx-" + anchor;
                        if (href != null)
                            html.Append("<a href=\"").Append(WebUtility.HtmlEncode(href)).Append("\" rel=\"noreferrer noopener\">");
                        RenderInline(item, depth + 1);
                        if (href != null)
                            html.Append("</a>");
                    }
                    else if (item.Name == w + "bookmarkStart")
                    {
                        string name = (string)item.Attribute(w + "name");
                        if (!String.IsNullOrEmpty(name))
                            html.Append("<span id=\"docx-").Append(WebUtility.HtmlEncode(name)).Append("\"></span>");
                    }
                    else if (item.Name == w + "drawing")
                    {
                        foreach (XElement blip in item.Descendants(a + "blip"))
                            RenderPicture((string)blip.Attribute(r + "embed"));
                    }
                    else if (item.Name == w + "sdt" || item.Name == w + "sdtContent" ||
                             item.Name == w + "ins" || item.Name == w + "smartTag" ||
                             item.Name == w + "customXml" || item.Name == w + "fldSimple")
                        RenderInline(item, depth + 1);
                    if (html.Length > 32 * 1024 * 1024)
                        throw new InvalidDataException("DOCX 预览内容过大。");
                }
            }

            private void CountWords(string text)
            {
                // 逐字统计汉字，连续字母和数字即使跨格式片段仍计作一个词。
                foreach (char ch in text)
                {
                    bool chinese = (ch >= '\u3400' && ch <= '\u9fff') || (ch >= '\uf900' && ch <= '\ufaff');
                    bool word = !chinese && Char.IsLetterOrDigit(ch);
                    if (chinese || (word && !inWord))
                        result.WordCount++;
                    inWord = word;
                }
            }

            private void Warn(string message)
            {
                if (!result.Warnings.Contains(message))
                    result.Warnings.Add(message);
            }

            private void RenderPicture(string id)
            {
                if (result.ImageCount >= MaxImages || imageBytes >= MaxImageBytes)
                {
                    Warn("图片预览最多显示 20 张，累计大小不超过 8 MB。");
                    return;
                }
                string name;
                ZipArchiveEntry entry = id != null && pictures.TryGetValue(id, out name)
                    ? archive.GetEntry(name) : null;
                if (entry == null || entry.Length <= 0)
                {
                    Warn("部分图片缺失或指向外部资源，已跳过。");
                    return;
                }
                if (entry.Length > MaxImageBytes - imageBytes)
                {
                    Warn("部分图片超出 8 MB 预览总量，已跳过。");
                    return;
                }
                // 同一个损坏的部件只尝试一次，避免反复解压。
                if (invalidPictures.Contains(entry.FullName)) return;
                // 以解压后的长度计入预算，重复引用和不合法图片也消耗读取预算。
                int size = (int)entry.Length;
                imageBytes += size;
                byte[] data = new byte[size];
                using (Stream stream = entry.Open())
                {
                    int offset = 0;
                    while (offset < size)
                    {
                        int read = stream.Read(data, offset, size - offset);
                        if (read == 0)
                            break;
                        offset += read;
                    }
                    if (offset != size || stream.ReadByte() != -1)
                    {
                        invalidPictures.Add(entry.FullName);
                        Warn("图片长度异常，已跳过。");
                        return;
                    }
                }
                string mime = ImageType(entry.Name, data);
                if (mime == null)
                {
                    invalidPictures.Add(entry.FullName);
                    Warn("部分图片格式不受支持或文件头异常，已跳过。");
                    return;
                }
                html.Append("<img alt=\"\" src=\"data:").Append(mime).Append(";base64,")
                    .Append(Convert.ToBase64String(data)).Append("\">");
                result.ImageCount++;
            }

            private static string ImageType(string name, byte[] data)
            {
                int dot = name.LastIndexOf('.');
                string extension = dot < 0 ? "" : name.Substring(dot + 1).ToLowerInvariant();
                switch (extension)
                {
                    case "png":
                        if (data.Length >= 8 && data[0] == 137 && Encoding.ASCII.GetString(data, 1, 7) == "PNG\r\n\u001a\n")
                            return "image/png";
                        break;
                    case "jpg":
                    case "jpeg":
                        if (data.Length >= 3 && data[0] == 255 && data[1] == 216 && data[2] == 255)
                            return "image/jpeg";
                        break;
                    case "gif":
                        if (data.Length >= 6)
                        {
                            string signature = Encoding.ASCII.GetString(data, 0, 6);
                            if (signature == "GIF87a" || signature == "GIF89a")
                                return "image/gif";
                        }
                        break;
                    case "webp":
                        if (data.Length >= 12 && Encoding.ASCII.GetString(data, 0, 4) == "RIFF" &&
                            Encoding.ASCII.GetString(data, 8, 4) == "WEBP")
                            return "image/webp";
                        break;
                    case "bmp":
                        if (data.Length >= 2 && data[0] == 66 && data[1] == 77)
                            return "image/bmp";
                        break;
                }
                return null;
            }
        }
    }
}
