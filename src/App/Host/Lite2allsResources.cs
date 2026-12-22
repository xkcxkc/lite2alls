using System;
using System.IO;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading.Tasks;
using System.Web;
using Microsoft.Web.WebView2.Core;
using Lite2alls.Core;

namespace Lite2alls.App
{
    internal sealed class Lite2allsResources
    {
        internal const string Origin = "https://lite2alls.local/";
        internal readonly RangeFileStreamer Files = new RangeFileStreamer();
        internal readonly BackdropCapture Capture;
        internal readonly string Root;
        private readonly AppPaths paths;

        internal Lite2allsResources(AppPaths paths, BackdropCapture capture, string testWeb = null)
        {
            this.paths = paths;
            Capture = capture ?? new BackdropCapture();
            if (testWeb != null) { Root = testWeb; return; }
            Root = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "web");
            if (!File.Exists(Path.Combine(Root, "index.html")))
            {
                string source = Path.GetFullPath(Path.Combine(Root, @"..\..\..\src\web"));
                if (File.Exists(Path.Combine(source, "index.html"))) Root = source;
            }
        }

        internal static bool TrustedPage(string url, string pagePath)
        {
            Uri uri;
            return Uri.TryCreate(url, UriKind.Absolute, out uri) &&
                uri.GetLeftPart(UriPartial.Authority) == Origin.TrimEnd('/') &&
                (uri.AbsolutePath == pagePath || (pagePath == "/index.html" && uri.AbsolutePath == "/"));
        }

        private static string Mime(string path)
        {
            switch (Path.GetExtension(path).ToLowerInvariant())
            {
                case ".woff2": return "font/woff2";
                case ".woff": return "font/woff";
                case ".ttf": return "font/ttf";
                case ".otf": return "font/otf";
                case ".wasm": return "application/wasm";
                case ".map": return "application/json";
                case ".webm": return "video/webm";
                case ".vtt": return "text/vtt";
                case ".js": case ".mjs": return "text/javascript; charset=utf-8";
                case ".css": return "text/css; charset=utf-8";
                case ".json": return "application/json; charset=utf-8";
                case ".html": case ".htm": return "text/html; charset=utf-8";
                default: return FileTypeClassifier.GetMimeType(path);
            }
        }

        internal static string SafePath(string root, string relative)
        {
            string full = Path.GetFullPath(root);
            if (!Directory.Exists(full)) return null;
            if ((File.GetAttributes(full) & FileAttributes.ReparsePoint) != 0) return null;
            foreach (string part in relative.Split('/'))
            {
                if (part.Length == 0 || part.EndsWith(".") || part.EndsWith(" ") ||
                    part.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0) return null;
                full = Path.Combine(full, part);
                if (!File.Exists(full) && !Directory.Exists(full)) return null;
                if ((File.GetAttributes(full) & FileAttributes.ReparsePoint) != 0) return null;
            }
            return File.Exists(full) ? full : null;
        }

        private static RangeResponse Bytes(byte[] data, string type)
        {
            return new RangeResponse
            {
                Data = new MemoryStream(data, false),
                Status = 200,
                Headers = "Content-Type: " + type + "\r\nContent-Length: " + data.Length + "\r\nCache-Control: no-store\r\n"
            };
        }

        internal RangeResponse Load(string url, string range, CoreWebView2WebResourceContext context)
        {
            if (!url.StartsWith(Origin, StringComparison.Ordinal)) return null;
            Uri uri = new Uri(url);
            string path = Uri.UnescapeDataString(url.Substring(Origin.Length).Split('?', '#')[0]);
            if (path == "__file" || path == "__html")
            {
                if (context != CoreWebView2WebResourceContext.Image && context != CoreWebView2WebResourceContext.Media &&
                    context != CoreWebView2WebResourceContext.Fetch && context != CoreWebView2WebResourceContext.XmlHttpRequest &&
                    context != CoreWebView2WebResourceContext.Other && context != CoreWebView2WebResourceContext.Document)
                    return null;
                string token = HttpUtility.ParseQueryString(uri.Query)["token"];
                if (path == "__html")
                {
                    string resolved = Files.Resolve(token);
                    if (resolved == null) return null;
                    PreviewMetadata meta = FileTypeClassifier.Classify(resolved);
                    if (meta.Kind != PreviewKind.Html) return null;
                    TextPreviewResult decoded = TextEncodingReader.Read(resolved, 0, RangeFileStreamer.Limit);
                    if (decoded.IsBinary) return null;
                    byte[] utf8 = new UTF8Encoding(false).GetBytes(decoded.Text ?? "");
                    RangeResponse htmlResp = Bytes(utf8, "text/html; charset=utf-8");
                    htmlResp.Headers += "Content-Security-Policy: sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:\r\n";
                    return htmlResp;
                }
                RangeResponse slice = Files.Read(token, range);
                if (slice != null)
                    slice.Headers += "Content-Security-Policy: sandbox; default-src 'none'; style-src 'unsafe-inline'\r\n";
                return slice;
            }
            if (path == "__backdrop")
            {
                BackdropSnapshot snapshot = Capture.Latest;
                return snapshot == null ? null : Bytes(snapshot.BmpBytes, "image/bmp");
            }
            string file;
            if (path.StartsWith("icons/", StringComparison.OrdinalIgnoreCase))
            {
                if (!Regex.IsMatch(path, @"\Aicons/[a-fA-F0-9]{16}\.png\z")) return null;
                file = SafePath(paths.IconsDir, path.Substring(6));
            }
            else file = SafePath(Root, path.Length == 0 ? "index.html" : path);
            if (file == null) return null;
            using (var stream = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
            using (var buffer = new MemoryStream())
            {
                stream.CopyTo(buffer);
                string mime = Mime(file);
                RangeResponse response = Bytes(buffer.ToArray(), mime);
                if (mime.StartsWith("text/html", StringComparison.Ordinal))
                    response.Headers += "Content-Security-Policy: default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; " +
                        "style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; " +
                        "font-src 'self' data:; worker-src 'self' blob:; frame-src 'self' about: blob: data:; object-src 'none'; base-uri 'none'; form-action 'none'\r\n";
                return response;
            }
        }

        internal async void Requested(object sender, CoreWebView2WebResourceRequestedEventArgs args)
        {
            CoreWebView2Deferral deferral = args.GetDeferral();
            try
            {
                var core = (CoreWebView2)sender;
                var request = args.Request;
                string url = request.Uri, method = request.Method;
                var context = args.ResourceContext;
                string range = request.Headers.Contains("Range") ? request.Headers.GetHeader("Range") : null;
                RangeResponse result = null;
                try
                {
                    if (method == "GET" || method == "HEAD")
                        result = await Task.Run(delegate { return Load(url, range, context); });
                }
                catch (Exception) { result = null; }
                if (result == null)
                    result = new RangeResponse { Data = new MemoryStream(), Status = 404, Headers = "Cache-Control: no-store\r\n" };
                string reason = result.Status == 200 ? "OK" : result.Status == 206 ? "Partial Content" :
                    result.Status == 416 ? "Range Not Satisfiable" : "Not Found";
                args.Response = core.Environment.CreateWebResourceResponse(method == "HEAD" ? new MemoryStream() : result.Body,
                    result.Status, reason, result.Headers + "X-Content-Type-Options: nosniff\r\n");
            }
            catch (InvalidOperationException) { }
            catch (System.Runtime.InteropServices.COMException) { }
            finally
            {
                try { deferral.Complete(); }
                catch (Exception) { }
            }
        }
    }
}
