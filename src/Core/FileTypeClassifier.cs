using System;
using System.IO;
using System.Collections.Generic;

namespace Lite2alls.Core
{
    public static class FileTypeClassifier
    {
        private static readonly Dictionary<string, string> Kinds = new Dictionary<string, string>();
        private static readonly Dictionary<string, string> Languages = new Dictionary<string, string>();
        private static readonly Dictionary<string, string> Special = new Dictionary<string, string>(
            StringComparer.OrdinalIgnoreCase)
        {
            { "Dockerfile", "dockerfile" }, { "Makefile", "makefile" }, { "LICENSE", "plaintext" },
            { "README", "plaintext" }, { "CMakeLists.txt", "cmake" }
        };

        private static void Register(string kind, string extensions, string language = "")
        {
            foreach (string ext in extensions.Split(' '))
            {
                Kinds.Add("." + ext, kind);
                Languages.Add("." + ext, language);
            }
        }

        static FileTypeClassifier()
        {
            Register(PreviewKind.Image, "png jpg jpeg webp gif bmp ico svg tif tiff jfif avif");
            Register(PreviewKind.Pdf, "pdf");
            Register(PreviewKind.Cad, "dwg");
            Register(PreviewKind.Cad, "dxf", "plaintext");
            Register(PreviewKind.Markdown, "md markdown mdown", "markdown");
            Register(PreviewKind.WordDocx, "docx");
            Register(PreviewKind.OfficeNative, "xlsx xls xlsm xlsb pptx ppt pptm doc");
            Register(PreviewKind.Video, "mp4 m4v webm mov mkv");
            Register(PreviewKind.Audio, "mp3 wav flac ogg m4a aac wma");
            Register(PreviewKind.InfoOnly, "zip rar 7z tar gz bz2 xz lnk url exe dll msi");
            Register(PreviewKind.TextCode, "txt log gitignore", "plaintext");
            Register(PreviewKind.TextCode, "ini cfg conf env editorconfig", "ini");
            Register(PreviewKind.TextCode, "json jsonc", "json");
            Register(PreviewKind.TextCode, "yaml yml", "yaml");
            Register(PreviewKind.TextCode, "cs", "csharp");
            Register(PreviewKind.TextCode, "py", "python");
            Register(PreviewKind.TextCode, "js mjs cjs jsx", "javascript");
            Register(PreviewKind.TextCode, "ts tsx", "typescript");
            Register(PreviewKind.TextCode, "rs", "rust");
            Register(PreviewKind.TextCode, "kt", "kotlin");
            Register(PreviewKind.TextCode, "c h", "c");
            Register(PreviewKind.TextCode, "cpp hpp cc", "cpp");
            Register(PreviewKind.Html, "html htm xhtml", "html");
            Register(PreviewKind.TextCode, "sh bash", "bash");
            Register(PreviewKind.TextCode, "ps1 psm1", "powershell");
            Register(PreviewKind.TextCode, "bat cmd", "batch");
            Register(PreviewKind.TextCode, "rb", "ruby");
            foreach (string ext in
                "xml toml csv tsv go java css scss less sql lua php swift dart vue svelte cmake gradle tex properties".Split(' '))
                Register(PreviewKind.TextCode, ext, ext);
        }

        public static PreviewMetadata Classify(string path)
        {
            string name = Path.GetFileName(path) ?? "";
            string ext = (Path.GetExtension(name) ?? "").ToLowerInvariant();
            string kind, language = "";
            if (Directory.Exists(path)) kind = PreviewKind.Folder;
            else if (Special.TryGetValue(name, out language)) kind = PreviewKind.TextCode;
            else if (Kinds.TryGetValue(ext, out kind)) language = Languages[ext];
            else kind = PreviewKind.InfoOnly;
            return new PreviewMetadata
            {
                Kind = kind, Language = language ?? "", Extension = ext, Name = name, FullPath = path,
                MimeType = kind == PreviewKind.Folder ? "application/octet-stream" : GetMimeType(path)
            };
        }

        public static string GetMimeType(string path)
        {
            string name = Path.GetFileName(path) ?? "";
            string ext = (Path.GetExtension(name) ?? "").ToLowerInvariant();
            switch (ext)
            {
                case ".png": return "image/png";
                case ".jpg": case ".jpeg": case ".jfif": return "image/jpeg";
                case ".webp": return "image/webp";
                case ".gif": return "image/gif";
                case ".bmp": return "image/bmp";
                case ".ico": return "image/x-icon";
                case ".svg": return "image/svg+xml";
                case ".tif": case ".tiff": return "image/tiff";
                case ".avif": return "image/avif";
                case ".pdf": return "application/pdf";
                case ".dwg": return "image/vnd.dwg";
                case ".dxf": return "application/dxf";
                case ".md": case ".markdown": case ".mdown": return "text/markdown";
                case ".csv": return "text/csv";
                case ".tsv": return "text/tab-separated-values";
                case ".json": return "application/json";
                case ".xml": return "application/xml";
                case ".htm": case ".html": case ".xhtml": return "text/html";
                case ".css": return "text/css";
                case ".mjs": case ".js": case ".cjs": return "text/javascript";
                case ".docx": return "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
                case ".xlsx": return "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
                case ".pptx": return "application/vnd.openxmlformats-officedocument.presentationml.presentation";
                case ".xlsm": return "application/vnd.ms-excel.sheet.macroEnabled.12";
                case ".xlsb": return "application/vnd.ms-excel.sheet.binary.macroEnabled.12";
                case ".pptm": return "application/vnd.ms-powerpoint.presentation.macroEnabled.12";
                case ".doc": return "application/msword";
                case ".xls": return "application/vnd.ms-excel";
                case ".ppt": return "application/vnd.ms-powerpoint";
                case ".mp4": case ".m4v": return "video/mp4";
                case ".webm": return "video/webm";
                case ".mov": return "video/quicktime";
                case ".mkv": return "video/x-matroska";
                case ".mp3": return "audio/mpeg";
                case ".wav": return "audio/wav";
                case ".flac": return "audio/flac";
                case ".ogg": return "audio/ogg";
                case ".m4a": return "audio/mp4";
                case ".aac": return "audio/aac";
                case ".wma": return "audio/x-ms-wma";
                default:
                    string kind;
                    return Special.ContainsKey(name) || (Kinds.TryGetValue(ext, out kind) && kind == PreviewKind.TextCode)
                        ? "text/plain" : "application/octet-stream";
            }
        }
    }
}
