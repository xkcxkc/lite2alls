using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Threading;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows.Forms;
using Microsoft.Web.WebView2.Core;
using Lite2alls.Core;
using Map = System.Collections.Generic.Dictionary<string, object>;

namespace Lite2alls.App
{
    internal sealed class PreviewPayload
    {
        public PreviewMetadata metadata;
        public string token, url, icon, wordMode, parentPath;
        public TextPreviewResult text;
        public FolderListing folder;
        public DocxRenderResult docx;
        public CadPreviewResult cad;
        public SiblingNavInfo nav;
        public bool useOffice;
    }

    internal sealed class PeekBridgeHandler
    {
        internal readonly JavaScriptSerializer Json = new JavaScriptSerializer { MaxJsonLength = 128 * 1024 * 1024 };
        private static readonly ConcurrentDictionary<string, string> ExtensionIconCache =
            new ConcurrentDictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        private readonly PeekHostForm host;
        private readonly AppPaths paths;
        private readonly RangeFileStreamer files;
        private readonly SiblingNavigator navigator = new SiblingNavigator(Win32Interop.StrCmpLogicalW);
        private CancellationTokenSource pending;
        private int generation;
        internal PreviewPayload Current { get; private set; }
        internal string LastPath { get; private set; }

        internal PeekBridgeHandler(PeekHostForm host, AppPaths paths)
        {
            this.host = host;
            this.paths = paths;
            files = host.Resources.Files;
        }

        internal void Log(string text) { host.Controller.Report(text); }

        internal object SettingsPayload()
        {
            PeekSettings p = host.Settings;
            return new
            {
                Enabled = p.Enabled,
                TriggerHotkey = p.TriggerHotkey,
                WordPreviewMode = p.WordPreviewMode,
                CloseOnBlur = p.CloseOnBlur,
                PinByDefault = p.PinByDefault,
                EnableArrowNavigation = p.EnableArrowNavigation,
                AutoSizeByContent = p.AutoSizeByContent,
                HtmlDefaultRendered = p.HtmlDefaultRendered,
                MaxTextPreviewBytes = p.MaxTextPreviewBytes,
                Glass = host.Glass
            };
        }

        internal object State()
        {
            StartupStatus st = host.Screenshot ? new StartupStatus() : LoginStartupManager.GetStatus();
            return new
            {
                settings = SettingsPayload(),
                current = Current,
                backdrop = host.Backdrop(),
                startup = new { registered = st.Registered, disabled = st.DisabledByWindows, enabled = st.Enabled, command = "" },
                preview = host.Screenshot,
                settingsOpen = host.Suppressed,
                captureExcluded = false,
                hookActive = host.HookActive,
                pinned = host.TopMost,
                scale = host.ScaleFactor
            };
        }

        internal string StepSiblingPath(int delta) { return navigator.Step(delta); }

        private void CancelStats()
        {
            if (pending != null) pending.Cancel();
            pending = null;
        }

        internal void Clear()
        {
            ++generation;
            CancelStats();
            files.Revoke();
            navigator.Clear();
            Current = null;
            host.ResetOffice();
        }

        private static string Mode(string mode)
        {
            if (mode != "fast" && mode != "office") throw new ArgumentException("Word 模式无效");
            return mode;
        }

        private PreviewPayload Load(string path, string mode, int limit)
        {
            PreviewMetadata meta = FileTypeClassifier.Classify(path);
            FileSystemInfo info = meta.Kind == PreviewKind.Folder ? (FileSystemInfo)new DirectoryInfo(path) : new FileInfo(path);
            if (!info.Exists) throw new FileNotFoundException("文件或目录不存在", path);
            meta.ModifiedUtc = info.LastWriteTimeUtc;
            if (info is FileInfo) meta.Size = ((FileInfo)info).Length;
            DirectoryInfo parent = info is DirectoryInfo ? ((DirectoryInfo)info).Parent : ((FileInfo)info).Directory;
            var data = new PreviewPayload
            {
                metadata = meta,
                parentPath = parent == null ? null : parent.FullName,
                wordMode = mode,
                useOffice = meta.Kind == PreviewKind.OfficeNative || (meta.Kind == PreviewKind.WordDocx && mode == "office")
            };
            switch (meta.Kind)
            {
                case PreviewKind.TextCode:
                case PreviewKind.Markdown:
                    data.text = TextEncodingReader.Read(path, 0, limit);
                    break;
                case PreviewKind.Html:
                    data.text = TextEncodingReader.Read(path, 0, Math.Max(limit, 2097152));
                    break;
                case PreviewKind.WordDocx:
                    if (!data.useOffice) data.docx = DocxFastParser.Parse(path);
                    break;
                case PreviewKind.Folder:
                    data.folder = FolderInspector.InspectDirect(path, "name", false);
                    break;
                case PreviewKind.Cad:
                    data.cad = CadPreviewParser.Parse(path);
                    if (string.Equals(meta.Extension, ".dxf", StringComparison.OrdinalIgnoreCase))
                    {
                        try { data.text = TextEncodingReader.Read(path, 0, Math.Min(limit, 524288)); }
                        catch (Exception) { }
                    }
                    break;
            }
            try
            {
                bool cacheByExt = meta.Kind != PreviewKind.Folder &&
                    !string.IsNullOrEmpty(meta.Extension) &&
                    !ShellIconExtractor.HasPerFileIcon(meta.Extension);
                string cachedId;
                if (cacheByExt && ExtensionIconCache.TryGetValue(meta.Extension, out cachedId) &&
                    File.Exists(Path.Combine(paths.IconsDir, cachedId + ".png")))
                {
                    data.icon = "/icons/" + cachedId + ".png";
                }
                else
                {
                    var extractor = new ShellIconExtractor(new IconCacheStore(paths));
                    if (extractor.ExtractBestIconPng(path) != null && extractor.LastIconId != null)
                    {
                        data.icon = "/icons/" + extractor.LastIconId + ".png";
                        if (cacheByExt) ExtensionIconCache[meta.Extension] = extractor.LastIconId;
                    }
                }
            }
            catch (Exception ex) { Log(ex.Message); }
            return data;
        }

        internal async Task<PreviewPayload> Preview(string path, string wordMode = null, IList<string> orderedSiblings = null, bool keepOrder = false)
        {
            string mode = Mode(wordMode ?? host.Settings.WordPreviewMode);
            string full = Path.GetFullPath(path);
            int limit = Math.Min(host.Settings.MaxTextPreviewBytes, RangeFileStreamer.Limit);
            int version = ++generation;
            CancelStats();
            PreviewPayload data = await Task.Run(delegate { return Load(full, mode, limit); });
            if (generation != version) throw new OperationCanceledException();
            bool isFolder = data.metadata.Kind == PreviewKind.Folder;
            if (!isFolder)
            {
                data.token = files.Issue(full);
                data.url = (data.metadata.Kind == PreviewKind.Html ? "/__html?token=" : "/__file?token=") + data.token;
            }
            else files.Revoke();
            SiblingNavInfo nav = null;
            if (orderedSiblings != null && orderedSiblings.Count > 0)
                nav = navigator.SyncWithOrderedPaths(full, isFolder, orderedSiblings);
            else if (!keepOrder || !navigator.TrySelectExisting(full, isFolder, out nav))
                nav = isFolder ? navigator.SyncToDirectory(full) : navigator.SyncToFile(full);
            data.nav = nav;
            host.ResetOffice();
            if (generation != version) throw new OperationCanceledException();
            Current = data;
            LastPath = full;
            host.Notify("previewChanged", data);
            return data;
        }

        private async void Stats(string path, string requestId)
        {
            CancelStats();
            using (var job = new CancellationTokenSource())
            {
                pending = job;
                try
                {
                    var stats = await Task.Run(delegate { return FolderInspector.ComputeStats(path, job.Token); });
                    if (pending == job) host.Notify("folderStats", new { requestId, path, stats });
                }
                catch (OperationCanceledException) { }
                catch (Exception ex)
                {
                    if (pending == job) host.Notify("folderStats", new { requestId, path, error = ex.Message });
                }
                finally { if (pending == job) pending = null; }
            }
        }

        private static object Field(Map p, string name)
        {
            object result;
            if (!p.TryGetValue(name, out result) || result == null) throw new ArgumentException("缺少字段 " + name);
            return result;
        }

        private static string Str(Map p, string name) { return (string)Field(p, name); }
        private static bool Flag(Map p, string name) { return (bool)Field(p, name); }
        private static double Number(Map p, string name)
        {
            double n = Convert.ToDouble(Field(p, name), CultureInfo.InvariantCulture);
            if (double.IsNaN(n) || Math.Abs(n) > 100000) throw new ArgumentException("坐标无效");
            return n;
        }

        private static void Merge(object target, Map changes)
        {
            foreach (var entry in changes)
            {
                FieldInfo f = target.GetType().GetField(entry.Key, BindingFlags.Instance | BindingFlags.Public);
                if (f == null || entry.Value == null) throw new ArgumentException(entry.Key);
                if (f.FieldType == typeof(double) && (entry.Value is int || entry.Value is decimal || entry.Value is double))
                    f.SetValue(target, Convert.ToDouble(entry.Value, CultureInfo.InvariantCulture));
                else if (f.FieldType.IsInstanceOfType(entry.Value)) f.SetValue(target, entry.Value);
                else throw new ArgumentException(entry.Key);
            }
        }

        internal object Save(Map patch)
        {
            AppState copy = Json.Deserialize<AppState>(Json.Serialize(host.Controller.State));
            Map peekChanges = new Map();
            foreach (var kv in patch)
            {
                if (kv.Key == "Glass") Merge(copy.Glass, (Map)kv.Value);
                else peekChanges[kv.Key] = kv.Value;
            }
            if (peekChanges.Count > 0) Merge(copy.Peek, peekChanges);
            HotkeySpec spec;
            string error;
            if (!HotkeySpec.TryParse(copy.Peek.TriggerHotkey, out spec, out error)) throw new ArgumentException(error);
            Mode(copy.Peek.WordPreviewMode);
            copy.Normalize();
            host.Controller.Commit(copy);
            return SettingsPayload();
        }

        internal async void Receive(object sender, CoreWebView2WebMessageReceivedEventArgs e)
        {
            if (!Lite2allsResources.TrustedPage(e.Source, "/peek.html")) return;
            object id = null;
            try
            {
                Map request = (Map)Json.DeserializeObject(e.WebMessageAsJson);
                id = Field(request, "id");
                if (!(id is int || id is string || id is long)) throw new ArgumentException("id");
                string method = Str(request, "method");
                Map args = request.ContainsKey("params") ? (Map)request["params"] : new Map();
                await Task.Yield();
                if (!host.IsCurrent(sender) || !host.Visible) return;
                object result = await Invoke(method, args);
                if (host.IsCurrent(sender)) host.Post(new { id, ok = true, result });
            }
            catch (Exception ex)
            {
                if (host.IsCurrent(sender)) host.Post(new { id, ok = false, error = ex.Message });
            }
        }

        private async Task<object> Invoke(string method, Map p)
        {
            switch (method)
            {
                case "getState": return State();
                case "previewPath": return await Preview(Str(p, "path"), p.ContainsKey("wordMode") ? Str(p, "wordMode") : null);
                case "setWordPreviewMode":
                    if (Current == null || Current.metadata.Kind != PreviewKind.WordDocx) throw new ArgumentException("需要 DOCX");
                    return await Preview(Current.metadata.FullPath, Str(p, "mode"), keepOrder: true);
                case "loadMoreText":
                    string token = Str(p, "token");
                    string source = files.Resolve(token);
                    if (source == null || Current == null || Current.text == null) throw new ArgumentException("无效文本令牌");
                    long offset = Convert.ToInt64(Field(p, "offset"), CultureInfo.InvariantCulture);
                    int size = Math.Min(host.Settings.MaxTextPreviewBytes, RangeFileStreamer.Limit);
                    var text = await Task.Run(delegate { return TextEncodingReader.Read(source, offset, size); });
                    if (files.Resolve(token) == null) throw new OperationCanceledException();
                    return text;
                case "listFolder":
                    string folder = Str(p, "path"), sort = Str(p, "sortBy");
                    bool desc = Flag(p, "desc");
                    if (sort != "size" && sort != "name" && sort != "modified") throw new ArgumentException("排序字段无效");
                    return await Task.Run(delegate { return FolderInspector.InspectDirect(folder, sort, desc); });
                case "computeFolderStats":
                    Stats(Str(p, "path"), Str(p, "requestId"));
                    break;
                case "updateOfficeRect":
                    return host.OfficeRect(Number(p, "x"), Number(p, "y"), Number(p, "width"), Number(p, "height"), Flag(p, "visible"));
                case "setOverlaySuppressed": host.Suppress(Flag(p, "suppressed")); break;
                case "setArrowCapture":
                    host.SetArrows(Flag(p, "allow"), p.ContainsKey("inputFocused") && Flag(p, "inputFocused"));
                    break;
                case "setRecordingHotkey": host.Recording(Flag(p, "active")); break;
                case "saveSettings": return Save(p);
                case "getStartupStatus":
                    StartupStatus st = host.Screenshot ? new StartupStatus() : LoginStartupManager.GetStatus();
                    return new { registered = st.Registered, disabled = st.DisabledByWindows, enabled = st.Enabled, command = "" };
                case "setStartupEnabled":
                    if (host.Screenshot) throw new InvalidOperationException("截图模式禁止修改自启");
                    bool en = Flag(p, "enabled");
                    DialogResult ans = MessageBox.Show(host, en ? "允许 Lite2alls 在登录时后台启动？" : "关闭 Lite2alls 登录启动？",
                        "Lite2alls", MessageBoxButtons.YesNo, MessageBoxIcon.Question, MessageBoxDefaultButton.Button2);
                    StartupStatus nextSt = ans == DialogResult.Yes ? LoginStartupManager.SetEnabled(en) : LoginStartupManager.GetStatus();
                    return new { registered = nextSt.Registered, disabled = nextSt.DisabledByWindows, enabled = nextSt.Enabled, command = "" };
                case "openMainSettings":
                    host.Controller.ShowLauncherView("settings", "quickpeek");
                    break;
                case "copyText": Clipboard.SetText(Str(p, "text")); break;
                case "openLogFolder":
                    Directory.CreateDirectory(paths.LogsDir);
                    Process.Start("explorer.exe", "\"" + paths.LogsDir + "\"");
                    break;
                case "openWithDefault":
                case "revealInExplorer":
                    if (Current == null) throw new InvalidOperationException("没有预览目标");
                    string path = Current.metadata.FullPath;
                    if (method == "revealInExplorer") Process.Start("explorer.exe", "/select,\"" + path + "\"");
                    else Process.Start(new ProcessStartInfo(path) { UseShellExecute = true });
                    break;
                case "logClientError": Log(Str(p, "message")); break;
                case "refreshBackdrop": return host.RefreshBackdrop();
                case "setPinned": return host.TopMost = Flag(p, "pinned");
                case "beginDrag": host.BeginDrag(); break;
                case "dragMove": host.DragMove(); break;
                case "endDrag": host.EndDrag(); break;
                case "navigateSibling":
                    int delta = Convert.ToInt32(Field(p, "delta"), CultureInfo.InvariantCulture);
                    if (delta != -1 && delta != 1) throw new ArgumentException("delta 必须为 -1 或 1");
                    return await host.StepSibling(delta);
                case "beginResize":
                    host.BeginResize(Str(p, "edge"));
                    break;
                case "toggleMaximize":
                    return host.ToggleMaximize();
                case "hideWindow": host.HidePeek(); break;
                case "quitApp": host.BeginInvoke(new Action(host.Controller.Quit)); break;
                default: throw new ArgumentException("未知方法 " + method);
            }
            return true;
        }
    }
}
