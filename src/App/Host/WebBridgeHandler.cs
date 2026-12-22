using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Windows.Forms;
using Microsoft.Web.WebView2.Core;
using Lite2alls.Core;
using Map = System.Collections.Generic.Dictionary<string, object>;

namespace Lite2alls.App
{
    internal sealed class WebBridgeHandler
    {
        internal const string GeekData = @"D:\geekdesk\Data";
        private readonly LauncherHostForm host;
        private readonly IconCacheStore icons;
        private readonly ShellIconExtractor extractor;
        private readonly HashSet<string> picked = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        internal WebBridgeHandler(LauncherHostForm form)
        {
            host = form;
            icons = new IconCacheStore(host.Paths);
            extractor = new ShellIconExtractor(icons);
        }

        private static string Text(Map map, string key)
        {
            object value;
            return map.TryGetValue(key, out value) ? value as string : null;
        }

        private static string Required(Map map, string key)
        {
            string value = Text(map, key);
            if (string.IsNullOrWhiteSpace(value)) throw new ArgumentException("缺少 " + key);
            return value.Trim();
        }

        private static bool Flag(Map map, string key)
        {
            object value;
            return map.TryGetValue(key, out value) && true.Equals(value);
        }

        internal void Receive(CoreWebView2 browser, CoreWebView2WebMessageReceivedEventArgs e)
        {
            object id = null;
            int version = host.PageVersion;
            try
            {
                Map request = host.Json.Deserialize<Map>(e.WebMessageAsJson);
                id = request["id"];
                string method = Required(request, "method");
                Map p = request.ContainsKey("params") ? request["params"] as Map : null;
                p = p ?? new Map();
                if (method == "addAppFromPaths" && e.AdditionalObjects != null)
                {
                    string[] paths = e.AdditionalObjects.OfType<CoreWebView2File>().Select(f => f.Path).ToArray();
                    if (paths.Length != 0) p["paths"] = paths;
                }
                host.BeginInvoke((Action)(async delegate
                {
                    try
                    {
                        if (host.PageVersion != version || host.Browser != browser) return;
                        object data;
                        if (method == "launchApp")
                        {
                            if (host.Preview) throw new InvalidOperationException("截图模式只允许读取预览数据");
                            data = await host.Controller.LaunchAsync(Find(host.State, Required(p, "appId")), host);
                        }
                        else if (method == "relaunchAsAdmin")
                        {
                            if (host.Preview) throw new InvalidOperationException("截图模式禁止以管理员身份重启");
                            data = await host.Controller.RelaunchAsAdminAsync(host);
                        }
                        else if (method == "checkUpdate")
                        {
                            if (host.Preview) throw new InvalidOperationException("截图模式禁止检查更新");
                            data = await host.Controller.Updater.CheckForUpdateAsync(false);
                        }
                        else if (method == "applyUpdate")
                        {
                            if (host.Preview) throw new InvalidOperationException("截图模式禁止执行在线更新");
                            data = await host.Controller.Updater.ApplyUpdateAsync();
                        }
                        else
                        {
                            data = Dispatch(method, p);
                        }
                        if (host.PageVersion == version)
                            host.Post(new { id, ok = true, data, error = (string)null });
                    }
                    catch (Exception ex) { if (host.PageVersion == version) Fail(id, ex); }
                }));
            }
            catch (Exception ex) { Fail(id, ex); }
        }

        private void Fail(object id, Exception ex)
        {
            host.Report("RPC " + ex.Message);
            host.Post(new { id, ok = false, data = (object)null, error = ex.Message });
        }

        private string Pick(string kind)
        {
            return host.WithDialog(delegate
            {
                using (var dialog = new OpenFileDialog { DereferenceLinks = false, RestoreDirectory = true })
                {
                    dialog.Filter = kind == "bak" ? "GeekDesk 备份|*.bak" :
                        kind == "json" ? "RightInk|*.json;*.zip" :
                        kind == "icon" ? "图标|*.png;*.ico;*.exe;*.lnk" : "应用|*.exe;*.lnk;*.url|所有文件|*.*";
                    if (dialog.ShowDialog(host) != DialogResult.OK) return null;
                    picked.Add(dialog.FileName);
                    return dialog.FileName;
                }
            });
        }

        private string ImportPath(Map p, bool geek)
        {
            string file = Text(p, "path");
            if (geek && (string.IsNullOrWhiteSpace(file) || string.Equals(file, GeekData, StringComparison.OrdinalIgnoreCase)))
                return GeekData;
            if (!picked.Contains(file) || (geek && !string.Equals(Path.GetExtension(file), ".bak", StringComparison.OrdinalIgnoreCase)))
                throw new ArgumentException("请先通过 pickFile 选取导入文件");
            return file;
        }

        private void Confirm(string prompt)
        {
            if (!host.WithDialog(() => MessageBox.Show(host, prompt, "Lite2alls", MessageBoxButtons.YesNo,
                MessageBoxIcon.Question, MessageBoxDefaultButton.Button2) == DialogResult.Yes))
                throw new OperationCanceledException("已取消");
        }

        private string IconFor(string file)
        {
            if (file == null) return null;
            byte[] png = string.Equals(Path.GetExtension(file), ".png", StringComparison.OrdinalIgnoreCase) ?
                File.ReadAllBytes(file) : extractor.ExtractBestIconPng(file);
            return png == null ? null : icons.SavePng(png);
        }

        private static AppEntry Find(AppState state, string id)
        {
            return state.Launcher.Categories.SelectMany(c => c.Items).First(a => a.Id == id);
        }

        internal object Dispatch(string method, Map p)
        {
            switch (method)
            {
                case "getState": return host.ClientState();
                case "getSearchIndexStatus": return host.Controller.GetSearchIndexStatus();
                case "getUpdateStatus": return host.Controller.Updater.GetStatus();
                case "refreshBackdrop": return host.RefreshBackdrop();
                case "getStartupStatus": return host.Preview ? new StartupStatus() : LoginStartupManager.GetStatus();
                case "testGestureStroke":
                    double[] points = host.Json.ConvertToType<double[]>(p["points"]);
                    if (points.Length < 4 || points.Length % 2 != 0) throw new ArgumentException("轨迹坐标不完整");
                    return DtwRecognizer.MatchDetailed(DtwRecognizer.Points(points), Text(p, "app") ?? "*", host.State.Gesture);
                case "logClientError": host.Report("页面 " + Text(p, "message")); return true;
                case "beginResize": host.BeginResize(Required(p, "edge")); return true;
                case "toggleMaximize": return host.ToggleMaximize();
                case "setRecordingHotkey": host.Controller.SetHotkeyRecording(Flag(p, "active")); return true;
            }
            if (host.Preview) throw new InvalidOperationException("截图模式只允许读取预览数据");
            switch (method)
            {
                case "setStartupEnabled":
                    if (!(p["enabled"] is bool)) throw new ArgumentException("需要 enabled");
                    bool enable = Flag(p, "enabled");
                    Confirm(enable ? "允许 Lite2alls 在登录时后台启动？" : "关闭 Lite2alls 登录启动？");
                    return LoginStartupManager.SetEnabled(enable);
                case "migrateOldStartup":
                    Confirm("将所有用户共用的 MouseInc 启动快捷方式移至 Lite2alls 备份目录？\n不会退出运行中的程序。GeekDesk 启动项保持原样。");
                    return LoginStartupManager.MigrateLegacyStartup();
                case "previewGeekDeskImport": return GeekDeskNrbfReader.Preview(ImportPath(p, true));
                case "pickFile": return Pick(Text(p, "kind"));
                case "pickFolder":
                    return host.WithDialog(delegate
                    {
                        using (var dialog = new FolderBrowserDialog { Description = "选择快速搜索目录", ShowNewFolderButton = false })
                            return dialog.ShowDialog(host) == DialogResult.OK ? dialog.SelectedPath : null;
                    });
                case "openQuickSearch": host.Controller.OpenQuickSearch(); return true;
                case "rebuildSearchIndex": host.Controller.RebuildSearchIndex(); return true;
                case "openReleasePage": return host.Controller.Updater.OpenReleasePage();
                case "pickIcon": return IconFor(Pick("icon"));
                case "launchApp": return host.Controller.Launch(Find(host.State, Required(p, "appId")));
                case "openQuickPeekRecent": host.Controller.OpenQuickPeekRecent(); return true;
                case "openAppLocation":
                    var entry = Find(host.State, Required(p, "appId"));
                    string path = Environment.ExpandEnvironmentVariables(entry.TargetPath ?? "");
                    if (!File.Exists(path) && !Directory.Exists(path)) path = entry.LnkPath;
                    if (!File.Exists(path) && !Directory.Exists(path)) throw new FileNotFoundException("本地目标不存在");
                    return AppLauncher.Launch(new AppEntry
                    {
                        TargetPath = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "explorer.exe"),
                        Arguments = "/select,\"" + Path.GetFullPath(path) + "\""
                    });
                case "openDataFolder":
                case "openLogFolder":
                    return AppLauncher.Launch(new AppEntry { TargetPath = method == "openDataFolder" ? host.Paths.Root : host.Paths.LogsDir });
                case "beginDrag":
                case "dragMove":
                case "endDrag": host.Drag(method); return true;
                case "holdBlur": host.HoldBlur(Flag(p, "hold")); return true;
                case "hideWindow": host.HideLauncher(); return true;
                case "quitApp": host.BeginInvoke((Action)host.Controller.Quit); return true;
                default: return Mutate(method, p);
            }
        }

        private T Patch<T>(T value, Map fields, params string[] omit)
        {
            var data = host.Json.Deserialize<Map>(host.Json.Serialize(value));
            foreach (var pair in fields)
                if (data.ContainsKey(pair.Key) && !omit.Contains(pair.Key)) data[pair.Key] = pair.Value;
            return host.Json.ConvertToType<T>(data);
        }

        private static List<T> Ordered<T>(List<T> list, Func<T, string> key, string[] ids)
        {
            if (ids.Length != list.Count || ids.Distinct().Count() != list.Count) throw new ArgumentException("排序列表不完整");
            var index = list.ToDictionary(key);
            return ids.Select(id => index[id]).ToList();
        }

        private string ExtractEntryIcon(string file)
        {
            if (string.IsNullOrEmpty(file)) return null;
            try
            {
                byte[] png = extractor.ExtractBestIconPng(file);
                return png == null ? null : icons.SavePng(png);
            }
            catch (Exception) { return null; }
        }

        internal AppEntry BuildEntryFromPath(string path)
        {
            return FromFile(path);
        }

        internal string AddPathDirect(string path)
        {
            Mutate("addAppFromPaths", new Map { { "paths", new[] { path } } });
            CategoryItem cat = host.State.Launcher.Categories.FirstOrDefault(c => c.Id == host.State.Launcher.LastCategoryId);
            return cat != null ? cat.Name : "常用";
        }

        private AppEntry FromFile(string path)
        {
            string file = Path.GetFullPath(path);
            bool folder = Directory.Exists(file);
            if (!folder && !File.Exists(file))
                throw new ArgumentException("目标文件或文件夹不存在");
            string ext = Path.GetExtension(file).ToLowerInvariant();
            bool stripExt = !folder && (ext == ".exe" || ext == ".lnk" || ext == ".url");
            string name = folder ? new DirectoryInfo(file).Name : (stripExt ? Path.GetFileNameWithoutExtension(file) : Path.GetFileName(file));
            if (string.IsNullOrWhiteSpace(name)) name = Path.GetFileName(file);
            var entry = new AppEntry { TargetPath = file, Name = name };
            if (!folder && ext == ".lnk")
            {
                entry.LnkPath = file;
                try
                {
                    ShortcutInfo link = extractor.ResolveShortcut(file);
                    entry.TargetPath = string.IsNullOrEmpty(link.TargetPath) ? file : link.TargetPath;
                    entry.Arguments = link.Arguments;
                    entry.WorkingDirectory = link.WorkingDirectory;
                }
                catch (Exception) { }
            }
            entry.IconHash = ExtractEntryIcon(file);
            return entry;
        }

        private object Mutate(string method, Map p)
        {
            AppState next = host.Json.Deserialize<AppState>(host.Json.Serialize(host.State));
            var launcher = next.Launcher;
            var categories = launcher.Categories;
            var gesture = next.Gesture;
            string categoryId = Text(p, "categoryId") ?? launcher.LastCategoryId;
            Func<CategoryItem> category = () => categories.First(c => c.Id == categoryId);
            Func<AppEntry> app = () => Find(next, Required(p, "appId"));
            object result = true;
            switch (method)
            {
                case "saveGlassSettings": next.Glass = Patch(next.Glass, p); break;
                case "saveQuickSearchSettings":
                    next.Search = Patch(next.Search, p, "RecentOpened");
                    next.Search.Normalize();
                    result = next.Search;
                    break;
                case "saveUpdateSettings":
                    next.Update = Patch(next.Update, p, "LastCheckedUtc");
                    next.Update.MirrorPrefix = UpdateLogic.NormalizeMirrorPrefix(next.Update.MirrorPrefix, false);
                    next.Update.Normalize();
                    result = next.Update;
                    break;
                case "saveGestureSettings": next.Gesture = Patch(gesture, p, "Rules", "Templates"); break;
                case "saveLauncherSettings": next.Launcher = Patch(launcher, p, "Categories"); break;
                case "savePeekSettings":
                    PeekSettings updatedPeek = Patch(next.Peek, p);
                    HotkeySpec spec;
                    string err;
                    if (!HotkeySpec.TryParse(updatedPeek.TriggerHotkey, out spec, out err))
                        throw new ArgumentException(err);
                    if (updatedPeek.WordPreviewMode != "fast" && updatedPeek.WordPreviewMode != "office")
                        throw new ArgumentException("Word 预览模式无效");
                    next.Peek = updatedPeek;
                    result = updatedPeek;
                    break;
                case "addCategory":
                    var created = new CategoryItem { Name = Required(p, "name") };
                    categories.Add(created);
                    launcher.LastCategoryId = created.Id;
                    result = created;
                    break;
                case "renameCategory": category().Name = Required(p, "name"); break;
                case "deleteCategory": categories.Remove(category()); break;
                case "reorderCategories":
                    launcher.Categories = Ordered(categories, c => c.Id, host.Json.ConvertToType<string[]>(p["ids"])); break;
                case "addAppFromPaths":
                    var added = host.Json.ConvertToType<string[]>(p["paths"]).Select(FromFile).ToList();
                    category().Items.AddRange(added);
                    result = added;
                    break;
                case "updateApp":
                    AppEntry old = app();
                    var items = categories.First(c => c.Items.Contains(old)).Items;
                    var changes = (Map)p["app"];
                    var updated = Patch(old, changes, "Id", "SourceKey", "CreatedUtc", "LastLaunchedUtc", "LaunchCount");
                    if (old.TargetPath != updated.TargetPath || old.Arguments != updated.Arguments) updated.LnkPath = null;
                    items[items.IndexOf(old)] = updated;
                    result = updated;
                    break;
                case "deleteApp":
                case "moveApp":
                    var moved = app();
                    categories.First(c => c.Items.Contains(moved)).Items.Remove(moved);
                    if (method == "moveApp")
                    {
                        var dest = category().Items;
                        dest.Insert(p.ContainsKey("index") ? Convert.ToInt32(p["index"]) : dest.Count, moved);
                    }
                    break;
                case "reorderApps":
                    var cat = category();
                    cat.Items = Ordered(cat.Items, a => a.Id, host.Json.ConvertToType<string[]>(p["ids"])); break;
                case "commitGeekDeskImport":
                    result = GeekDeskNrbfReader.ImportIntoState(ImportPath(p, true), next, icons, Flag(p, "overwrite")); break;
                case "importRightInkJson":
                    RightInkMigrator.ImportIntoState(ImportPath(p, false), next, Flag(p, "overwrite")); break;
                case "importLegacySuite":
                    string src = Required(p, "source").ToLowerInvariant();
                    bool ow = Flag(p, "overwrite");
                    if (src == "rightdesk")
                        result = LegacySuiteMigrator.ImportRightDesk(null, next, icons, ow);
                    else if (src == "rightpeek")
                        result = LegacySuiteMigrator.ImportRightPeek(null, next, ow);
                    else throw new ArgumentException("不支持的迁移来源: " + src);
                    break;
                case "saveGestureRule":
                    var rule = host.Json.ConvertToType<GestureRule>(p["rule"]);
                    if (string.IsNullOrWhiteSpace(rule.Id)) rule.Id = Guid.NewGuid().ToString("N");
                    if (string.IsNullOrWhiteSpace(rule.App)) rule.App = "*";
                    if (rule.ActionType == GestureActionType.LaunchApp)
                        rule.ActionValue = rule.AppEntryId = Find(next, rule.AppEntryId ?? rule.ActionValue).Id;
                    if (string.IsNullOrWhiteSpace(rule.Sign) || !ShortcutParser.ValidateAction(rule.ActionType, rule.ActionValue, rule.App))
                        throw new ArgumentException("手势或动作无效");
                    if (gesture.Rules.Any(r => r.Id != rule.Id && r.Sign == rule.Sign && string.Equals(r.App, rule.App, StringComparison.OrdinalIgnoreCase)))
                        throw new ArgumentException("同一程序已有该手势");
                    gesture.Rules.RemoveAll(r => r.Id == rule.Id);
                    gesture.Rules.Add(rule);
                    if (p.ContainsKey("points"))
                    {
                        var template = new GestureTemplate { Sign = rule.Sign, Data = host.Json.ConvertToType<double[]>(p["points"]) };
                        if (!template.IsValid()) throw new ArgumentException("轨迹数据无效");
                        gesture.Templates.RemoveAll(t => t.Sign == rule.Sign);
                        gesture.Templates.Add(template);
                    }
                    result = rule;
                    break;
                case "deleteGestureRule":
                    gesture.Rules.Remove(gesture.Rules.First(r => r.Id == Required(p, "ruleId"))); break;
                default: throw new ArgumentException("未知 RPC " + method);
            }
            launcher = next.Launcher;
            if (launcher.Categories.Count == 0) launcher.Categories.Add(new CategoryItem { Name = "常用" });
            if (!launcher.Categories.Any(c => c.Id == launcher.LastCategoryId))
                launcher.LastCategoryId = launcher.Categories[0].Id;
            host.Controller.Commit(next);
            return result;
        }
    }
}
