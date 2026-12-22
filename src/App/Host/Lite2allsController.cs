using System;
using System.IO;
using System.Threading.Tasks;
using System.Windows.Forms;
using Lite2alls.Core;

namespace Lite2alls.App
{
    internal sealed class Lite2allsController : IDisposable
    {
        internal readonly AppPaths Paths;
        internal readonly RollingLogger Log;
        internal readonly AtomicConfigStore Store;
        internal readonly SharedWebEnvironment WebEnv;
        internal readonly bool Preview;
        internal AppState State { get; private set; }
        internal LauncherHostForm Launcher { get; private set; }
        internal PeekHostForm Peek { get; private set; }
        internal SearchHostForm Search { get; private set; }
        internal ReleaseUpdater Updater { get; private set; }
        internal IFileIndexProvider SearchIndex { get; private set; }
        private CompactFileIndex sampleIndex;
        internal CompactFileIndex SearchSnapshot { get { return Preview ? sampleIndex : SearchIndex.Snapshot; } }
        private MouseHookService mouseHook;
        private TrayController tray;
        private FileDialogWatcher dialogs;
        private bool closing;

        internal Lite2allsController(AppPaths paths, AppState previewState)
        {
            Paths = paths;
            Preview = previewState != null;
            paths.EnsureDirectories();
            Log = new RollingLogger(paths);
            Store = new AtomicConfigStore(paths, Log);
            WebEnv = new SharedWebEnvironment(paths);
            State = previewState ?? Store.Load();
            State.Normalize();
            Launcher = new LauncherHostForm(this);
            Search = new SearchHostForm(this);
            Peek = new PeekHostForm(this);
            Updater = new ReleaseUpdater(this);
            Updater.StatusChanged += delegate(UpdateStatusDto status)
            {
                if (!closing && Launcher != null && Launcher.IsHandleCreated && !Launcher.IsDisposed)
                {
                    try { Launcher.BeginInvoke((Action)(() => { if (!closing) Launcher.Post(new { type = "updateStatus", data = status }); })); }
                    catch (InvalidOperationException) { }
                }
            };
            Updater.UpdateAvailableSilently += delegate(string version)
            {
                if (!closing && tray != null)
                {
                    try { Launcher.BeginInvoke((Action)(() => { if (!closing && tray != null) tray.ShowUpdateAvailable(version); })); }
                    catch (InvalidOperationException) { }
                }
            };
            Updater.JustUpdatedNotice += delegate(string version)
            {
                if (!closing && Launcher != null && Launcher.IsHandleCreated && !Launcher.IsDisposed)
                {
                    try
                    {
                        Launcher.BeginInvoke((Action)(() =>
                        {
                            if (closing) return;
                            if (tray != null) tray.ShowUpdatedNotice(version);
                            Launcher.Post(new { type = "updatedNotice", version });
                        }));
                    }
                    catch (InvalidOperationException) { }
                }
            };
            if (!Preview)
            {
                SearchIndex = new DirectoryIndexProvider(paths, Report, Peek.NotifyMouseActivity);
                SearchIndex.StatusChanged += Search.IndexChanged;
            }
        }

        internal void Start(string[] args)
        {
            if (!Preview)
            {
                mouseHook = new MouseHookService(this);
                tray = new TrayController(this, mouseHook);
                mouseHook.Start();
                SearchIndex.Start(State.Search);
                Launcher.CheckProcesses();
                dialogs = new FileDialogWatcher(this);
                dialogs.Reload();
                Updater.OnAppStarted();
                if (State.Search.Enabled) Launcher.BeginInvoke(new Action(WarmSearch));
            }
            DispatchCommand(args);
        }

        private async void WarmSearch()
        {
            await System.Threading.Tasks.Task.Delay(350);
            if (!closing && State.Search.Enabled) Search.Warm();
        }

        internal void DispatchCommand(string[] args)
        {
            if (closing || args == null || args.Length == 0) return;
            switch (args[0])
            {
                case "--exit": Quit(); break;
                case "--background": Launcher.StartBackground(); break;
                case "--toggle": ToggleLauncher(); break;
                case "--settings": ShowLauncherView("settings"); break;
                case "--search": OpenQuickSearch(); break;
                case "--search-settings": ShowLauncherView("settings", "quicksearch"); break;
                case "--peek-settings": ShowLauncherView("settings", "quickpeek"); break;
                case "--preview":
                    if (args.Length >= 2) Peek.OpenFile(args[1]);
                    break;
                default: ShowLauncherView("launcher"); break;
            }
        }

        internal void ToggleLauncher()
        {
            if (closing) return;
            if (Launcher.Visible) Launcher.HideLauncher();
            else ShowLauncherView("launcher");
        }

        internal void ShowLauncherView(string view, string anchor = null)
        {
            if (closing) return;
            Launcher.ShowView(view, anchor);
        }

        internal void SetSampleIndex(CompactFileIndex index)
        {
            if (!Preview) throw new InvalidOperationException();
            sampleIndex = index;
        }

        internal SearchIndexStatus GetSearchIndexStatus()
        {
            if (!Preview) return SearchIndex.Status;
            return new SearchIndexStatus {
                Enabled = true, HasSnapshot = sampleIndex != null, ProviderName = "DirectoryScanner",
                FileCount = sampleIndex == null ? 0 : sampleIndex.FileCount,
                FolderCount = sampleIndex == null ? 0 : sampleIndex.FolderCount,
                EstimatedMemoryBytes = sampleIndex == null ? 0 : sampleIndex.EstimatedMemoryBytes
            };
        }

        internal void RebuildSearchIndex()
        {
            if (!closing && !Preview && State.Search.Enabled) SearchIndex.TriggerRebuild();
        }

        internal void NotifySearchMouseActivity()
        {
            if (SearchIndex != null) SearchIndex.NotifyMouseActivity();
        }

        internal void ToggleSearchEnabled()
        {
            AppState next = Launcher.Json.Deserialize<AppState>(Launcher.Json.Serialize(State));
            next.Search.Enabled = !next.Search.Enabled;
            Commit(next);
        }

        internal void OpenQuickSearch()
        {
            if (closing) return;
            if (!State.Search.Enabled) { ShowLauncherView("settings", "quicksearch"); return; }
            Search.Present();
        }

        internal void ToggleQuickSearch()
        {
            if (closing || !State.Search.Enabled) return;
            if (Search.Compact) Search.Expand();
            else if (Search.Visible && Search.IsForeground()) Search.Dismiss();
            else OpenQuickSearch();
        }

        internal void RecordSearchOpened(string path)
        {
            if (Preview || string.IsNullOrWhiteSpace(path)) return;
            SearchIndex.RecordOpened(path);
            try { Store.Save(State); } catch (Exception ex) { Report(ex.Message); }
            Launcher.Post(new { type = "stateChanged" });
        }

        internal void OpenQuickPeekRecent()
        {
            if (closing) return;
            Peek.Recent();
        }

        internal void TriggerQuickPeekFromForeground(IntPtr fg)
        {
            if (closing || !State.Peek.Enabled) return;
            Peek.TriggerFromGesture(fg);
        }

        internal void TogglePeekEnabled()
        {
            AppState next = Launcher.Json.Deserialize<AppState>(Launcher.Json.Serialize(State));
            next.Peek.Enabled = !next.Peek.Enabled;
            Commit(next);
        }

        internal void SetHotkeyRecording(bool active)
        {
            Peek.Recording(active);
        }

        internal void RecoverHooks()
        {
            if (mouseHook != null) mouseHook.Recover();
            Peek.RecoverHook();
            if (dialogs != null) dialogs.Refresh();
        }

        internal void Commit(AppState next)
        {
            next.Normalize();
            if (!Preview) Store.Save(next);
            GlassSettings oldGlass = State.Glass;
            string oldGesture = Launcher.Json.Serialize(State.Gesture);
            string newGesture = Launcher.Json.Serialize(next.Gesture);
            string oldPeek = Launcher.Json.Serialize(State.Peek);
            string newPeek = Launcher.Json.Serialize(next.Peek);
            bool searchChanged = Launcher.Json.Serialize(State.Search) != Launcher.Json.Serialize(next.Search);
            string oldGlassJson = Launcher.Json.Serialize(oldGlass);
            string newGlassJson = Launcher.Json.Serialize(next.Glass);
            State = next;
            if (SearchIndex != null) SearchIndex.Reload(next.Search);
            if (searchChanged) Peek.ReloadSearch();
            if (searchChanged || oldGlassJson != newGlassJson) Search.SyncSettings();
            if (searchChanged && dialogs != null) dialogs.Reload();
            if (mouseHook != null && oldGesture != newGesture) mouseHook.RefreshSettings();
            if (oldPeek != newPeek || oldGlassJson != newGlassJson) Peek.SyncFromController();
            Launcher.OnStateCommitted(oldGlass, next.Glass);
        }

        internal LaunchResult Launch(AppEntry app)
        {
            if (Preview) return new LaunchResult { ErrorMessage = "预览模式禁止启动" };
            LaunchResult result = AppLauncher.Launch(app);
            FinishLaunch(app, result, null);
            return result;
        }

        internal async Task<LaunchResult> LaunchAsync(AppEntry app, LauncherHostForm owner)
        {
            if (Preview) return new LaunchResult { ErrorMessage = "预览模式禁止启动" };
            IntPtr ownerHwnd = owner != null && owner.Visible && owner.IsHandleCreated ? owner.Handle : IntPtr.Zero;
            LaunchResult result = await AppLauncher.LaunchAsync(
                app,
                ownerHwnd,
                owner != null ? (Action)owner.BeginShellLaunch : null,
                owner != null ? (Action)owner.EndShellLaunch : null);
            FinishLaunch(app, result, owner);
            return result;
        }

        internal async Task<LaunchResult> RelaunchAsAdminAsync(LauncherHostForm owner)
        {
            if (Preview) return new LaunchResult { ErrorMessage = "预览模式禁止以管理员身份重启" };
            if (Win32Interop.IsCurrentProcessElevated()) return new LaunchResult { Ok = true };
            var entry = new AppEntry
            {
                TargetPath = Application.ExecutablePath,
                Arguments = "--relaunch",
                RunAsAdmin = true
            };
            IntPtr ownerHwnd = owner.Visible && owner.IsHandleCreated ? owner.Handle : IntPtr.Zero;
            LaunchResult result = await AppLauncher.LaunchAsync(entry, ownerHwnd, owner.BeginShellLaunch, owner.EndShellLaunch);
            if (result.Ok)
            {
                // 等待 WebView 收到本次调用的回复，再释放旧实例。
                var timer = new Timer { Interval = 120 };
                timer.Tick += delegate { timer.Dispose(); Quit(); };
                timer.Start();
            }
            return result;
        }

        private void FinishLaunch(AppEntry app, LaunchResult result, LauncherHostForm owner)
        {
            if (result.Ok)
            {
                if (app.LaunchCount < int.MaxValue) app.LaunchCount++;
                app.LastLaunchedUtc = DateTime.UtcNow;
                try { Store.Save(State); } catch (Exception ex) { Report(ex.Message); }
                if (State.Launcher.HideAfterLaunch) Launcher.HideLauncher();
                Launcher.Post(new { type = "stateChanged" });
            }
            else
            {
                Report("启动失败 [" + app.Name + "] target=" + app.TargetPath +
                    " lnk=" + app.LnkPath + " admin=" + app.RunAsAdmin + " err=" + result.ErrorMessage);
                if (owner != null && owner.Visible && !closing) owner.Activate();
            }
        }

        internal void Report(string message)
        {
            try { Log.Write(message); }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }

        internal void Quit()
        {
            if (closing) return;
            closing = true;
            Application.ExitThread();
        }

        public void Dispose()
        {
            closing = true;
            if (dialogs != null) dialogs.Dispose();
            if (tray != null) tray.Dispose();
            if (mouseHook != null) mouseHook.Dispose();
            if (SearchIndex != null)
            {
                SearchIndex.StatusChanged -= Search.IndexChanged;
                SearchIndex.Dispose();
            }
            if (Peek != null && !Peek.IsDisposed) Peek.Dispose();
            if (Search != null && !Search.IsDisposed) Search.Dispose();
            if (Launcher != null && !Launcher.IsDisposed) Launcher.Dispose();
        }
    }
}
