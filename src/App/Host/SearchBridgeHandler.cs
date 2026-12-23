using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows.Forms;
using Microsoft.Web.WebView2.Core;
using Lite2alls.Core;
using Map = System.Collections.Generic.Dictionary<string, object>;
using W = Lite2alls.App.Win32Interop;

namespace Lite2alls.App
{
    internal sealed class SearchBridgeHandler
    {
        private readonly SearchHostForm host;
        private Lite2allsController App { get { return host.Controller; } }
        internal readonly JavaScriptSerializer Json = new JavaScriptSerializer { MaxJsonLength = 8388608 };
        private static readonly ConcurrentDictionary<string, string> Icons =
            new ConcurrentDictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        private List<SearchHit> hits;
        private int revision;
        private CancellationTokenSource pending;
        private static readonly SearchIconLoader IconLoader = new SearchIconLoader();
        private CancellationTokenSource iconPending;

        internal SearchBridgeHandler(SearchHostForm form) { host = form; }

        internal void Cancel()
        {
            if (pending != null) { pending.Cancel(); pending = null; }
            if (iconPending != null)
            {
                var old = iconPending;
                iconPending = null;
                old.Cancel();
                old.Dispose();
            }
            IconLoader.CancelPending();
            hits = null;
            revision++;
        }

        // 只查询扩展名的系统图标，避免访问云端占位文件和运行外部缩略图处理程序。
        internal static string ExtensionIcon(string ext)
        {
            W.SHFILEINFO info;
            bool folder = ext == "<folder>";
            if (W.SHGetFileInfoW(folder ? "folder" : "file" + ext, folder ? 16u : 128u, out info,
                (uint)Marshal.SizeOf(typeof(W.SHFILEINFO)), 0x100 | 0x10) == IntPtr.Zero || info.hIcon == IntPtr.Zero)
                return "";
            try
            {
                using (var icon = Icon.FromHandle(info.hIcon))
                using (var bitmap = icon.ToBitmap())
                using (var stream = new MemoryStream())
                {
                    bitmap.Save(stream, ImageFormat.Png);
                    return "data:image/png;base64," + Convert.ToBase64String(stream.ToArray());
                }
            }
            finally { W.DestroyIcon(info.hIcon); }
        }

        private static string GetIcon(SearchHit hit)
        {
            if (hit.Kind == "app" && !string.IsNullOrEmpty(hit.IconHash) &&
                hit.IconHash.Length == 16 && hit.IconHash.All(Uri.IsHexDigit))
                return "/icons/" + hit.IconHash + ".png";
            string key = hit.Kind == "folder" ? "<folder>" : hit.Extension;
            if (key.Length > 18 || (Icons.Count >= 512 && !Icons.ContainsKey(key))) key = "";
            try { return Icons.GetOrAdd(key, ExtensionIcon); }
            catch (ExternalException) { return ""; }
            catch (ArgumentException) { return ""; }
        }

        private async Task<object> Query(string text, string filter)
        {
            Cancel();
            if (text.Length > 512 || !(filter == "all" || filter == "app" || filter == "folder" || filter == "file"))
                throw new ArgumentException("无效的搜索条件");
            var index = App.SearchSnapshot;
            var state = App.State;
            string contextDir = host.ContextDir;
            IList<LocalDirEntry> localEntries = host.IsExplorerMode ? host.LocalEntries : null;
            var launcher = host.DialogHandle == IntPtr.Zero ? state.Launcher : null;
            bool previewMode = App.Preview;
            int version = revision;
            using (var request = new CancellationTokenSource())
            {
                pending = request;
                CancellationToken token = request.Token;
                try
                {
                    var result = await Task.Run(() =>
                    {
                        var items = SearchQueryEngine.Search(index, launcher, state.Search, text, filter, contextDir, localEntries, token);
                        var icons = new Dictionary<string, string>();
                        var rows = new List<object>();
                        var pendingIcons = new List<SearchIconJob>();
                        for (int i = 0; i < items.Count; i++)
                        {
                            token.ThrowIfCancellationRequested();
                            SearchHit item = items[i];
                            string key = item.Kind == "app" ? "app:" + item.AppId :
                                item.Kind == "folder" ? "folder" : "ext:" + item.Extension;
                            if (item.Kind == "file" && ShellIconExtractor.HasPerFileIcon(item.Extension))
                            {
                                string cached;
                                if (!IconLoader.TryGetCached(item.FullPath, out cached))
                                {
                                    if (previewMode) cached = IconLoader.GetOrExtractSync(item.FullPath);
                                    else pendingIcons.Add(new SearchIconJob { Row = i, Path = item.FullPath });
                                }
                                if (!string.IsNullOrEmpty(cached))
                                {
                                    key = "file:" + i;
                                    icons[key] = cached;
                                }
                            }
                            if (!icons.ContainsKey(key)) icons.Add(key, GetIcon(item));
                            rows.Add(new { item.Kind, item.Name, item.ParentPath, item.Extension,
                                item.FullPath, item.MatchRanges, item.AppId, item.IconHash, item.Score,
                                item.InCurrentFolder, icon = key });
                        }
                        return new { version, rows, icons, items, pendingIcons };
                    }, token);
                    token.ThrowIfCancellationRequested();
                    hits = result.items;
                    if (result.pendingIcons.Count > 0)
                    {
                        var iconCts = new CancellationTokenSource();
                        iconPending = iconCts;
                        CancellationToken iconToken = iconCts.Token;
                        IconLoader.Enqueue(version, result.pendingIcons, iconToken,
                            delegate(int v, List<SearchIconUpdate> batch) { PublishIcons(v, batch, iconToken); });
                    }
                    return new { result.version, result.rows, result.icons };
                }
                finally { if (pending == request) pending = null; }
            }
        }

        private void PublishIcons(int version, List<SearchIconUpdate> batch, CancellationToken token)
        {
            if (token.IsCancellationRequested || host.IsDisposed || !host.IsHandleCreated) return;
            try
            {
                host.BeginInvoke(new Action(delegate
                {
                    if (token.IsCancellationRequested || version != revision || !host.Visible || host.Compact) return;
                    host.Post(new { type = "icons", data = new { version, items = batch } });
                }));
            }
            catch (ObjectDisposedException) { }
            catch (InvalidOperationException) { }
        }

        private static string Text(Map p, string key)
        {
            object value;
            return p.TryGetValue(key, out value) ? value as string ?? "" : "";
        }

        internal async void Receive(object sender, CoreWebView2WebMessageReceivedEventArgs e)
        {
            if (!host.Current(sender) || !Lite2allsResources.TrustedPage(e.Source, "/search.html")) return;
            object id = null;
            try
            {
                var msg = (Map)Json.DeserializeObject(e.WebMessageAsJson);
                id = msg["id"];
                if (!(id is int)) throw new ArgumentException("无效请求");
                string method = Text(msg, "method");
                var p = msg.ContainsKey("params") ? (Map)msg["params"] : new Map();
                await Task.Yield();
                if (!host.Current(sender) || !host.Visible) return;
                object data = method == "query" ? await Query(Text(p, "text"), Text(p, "filter")) : await Dispatch(method, p);
                if (host.Current(sender)) host.Post(new { id, ok = true, data, error = (string)null });
            }
            catch (OperationCanceledException) { return; }
            catch (Exception ex)
            {
                if (host.Current(sender)) host.Post(new { id, ok = false, data = (object)null, error = ex.Message });
            }
        }

        private async Task<object> Dispatch(string method, Map p)
        {
            switch (method)
            {
                case "init": return host.State();
                case "setHeight": host.SetHeight(Convert.ToInt32(p["height"])); return true;
                case "hide": host.Dismiss(); return true;
                case "expand": host.Expand(); return true;
                case "beginDrag": case "dragMove": case "endDrag": host.Drag(method); return true;
                case "highlight":
                    if (App.Preview || !host.IsExplorerMode) return true;
                    int hRow = Convert.ToInt32(p["row"]);
                    if (hits != null && Convert.ToInt32(p["version"]) == revision && hRow >= 0 && hRow < hits.Count &&
                        hits[hRow].InCurrentFolder)
                        host.HighlightInExplorer(hits[hRow].Name);
                    return true;
            }
            if (App.Preview) throw new InvalidOperationException("截图模式禁止外部操作");
            switch (method)
            {
                case "rebuildIndex": App.RebuildSearchIndex(); return true;
                case "jumpFolder": return await host.ChooseChip(Convert.ToInt32(p["index"]));
                case "openSettings": host.HideSearch(); App.ShowLauncherView("settings", "quicksearch"); return true;
                case "open": case "preview": case "copyPath": case "reveal": case "startDrag": break;
                default: throw new ArgumentException("未知搜索操作");
            }
            // 仅接受当前结果的版本和序号，网页不能自行指定启动路径或参数。
            int row = Convert.ToInt32(p["row"]);
            if (hits == null || Convert.ToInt32(p["version"]) != revision || row < 0 || row >= hits.Count)
                throw new InvalidOperationException("搜索结果已更新，请重新选择");
            SearchHit hit = hits[row];
            string path = hit.FullPath;
            AppEntry app = null;
            if (hit.Kind == "app")
            {
                app = App.State.Launcher.Categories.SelectMany(c => c.Items).FirstOrDefault(a => a.Id == hit.AppId);
                if (app == null) throw new InvalidOperationException("应用已被移除");
                path = Environment.ExpandEnvironmentVariables(path);
                if (!File.Exists(path) && !Directory.Exists(path) && File.Exists(app.LnkPath)) path = app.LnkPath;
                if (method == "startDrag" && !string.IsNullOrEmpty(app.LnkPath) && File.Exists(app.LnkPath))
                    path = app.LnkPath;
            }
            if (method == "copyPath") { Clipboard.SetText(path); return true; }
            if (method == "open" && host.DialogHandle != IntPtr.Zero)
            {
                if (app != null) throw new InvalidOperationException("请选择文件或文件夹");
                bool chosen = await host.ChoosePath(path, hit.Kind == "folder");
                if (chosen) App.RecordSearchOpened(path);
                return chosen;
            }
            if (method == "open" && hit.Kind == "folder" && await host.ChoosePath(path, true))
            {
                App.RecordSearchOpened(path);
                return true;
            }
            if ((method != "open" || app == null) && !File.Exists(path) && !Directory.Exists(path))
                throw new FileNotFoundException("目标已移动或无法访问");
            if (method == "startDrag")
            {
                string dragPath = path;
                host.BeginInvoke(new Action(delegate { host.BeginFileDrag(dragPath); }));
                return true;
            }
            if (method == "preview") { host.HideSearch(); App.Peek.OpenFile(path); return true; }
            if (method == "reveal")
            {
                if (path.Contains("\"")) throw new ArgumentException("无效的路径");
                System.Diagnostics.Process.Start("explorer.exe", "/select,\"" + path + "\"");
            }
            else
            {
                if (app != null)
                {
                    LaunchResult result = await App.LaunchAsync(app, null);
                    if (!result.Ok) throw new InvalidOperationException(result.ErrorMessage);
                }
                else System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(path) { UseShellExecute = true });
                App.RecordSearchOpened(hit.FullPath);
            }
            host.HideSearch();
            return true;
        }
    }
}
