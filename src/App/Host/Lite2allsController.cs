using System;
using System.IO;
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
        private MouseHookService mouseHook;
        private TrayController tray;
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
            Peek = new PeekHostForm(this);
        }

        internal void Start(string[] args)
        {
            if (!Preview)
            {
                mouseHook = new MouseHookService(this);
                tray = new TrayController(this, mouseHook);
                mouseHook.Start();
                Launcher.CheckProcesses();
            }
            DispatchCommand(args);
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
            string oldGlassJson = Launcher.Json.Serialize(oldGlass);
            string newGlassJson = Launcher.Json.Serialize(next.Glass);
            State = next;
            if (mouseHook != null && oldGesture != newGesture) mouseHook.RefreshSettings();
            if (oldPeek != newPeek || oldGlassJson != newGlassJson) Peek.SyncFromController();
            Launcher.OnStateCommitted(oldGlass, next.Glass);
        }

        internal LaunchResult Launch(AppEntry app)
        {
            if (Preview) return new LaunchResult { ErrorMessage = "预览模式禁止启动" };
            LaunchResult result = AppLauncher.Launch(app);
            if (result.Ok)
            {
                if (app.LaunchCount < int.MaxValue) app.LaunchCount++;
                app.LastLaunchedUtc = DateTime.UtcNow;
                try { Store.Save(State); } catch (Exception ex) { Report(ex.Message); }
                if (State.Launcher.HideAfterLaunch) Launcher.HideLauncher();
                Launcher.Post(new { type = "stateChanged" });
            }
            return result;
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
            if (tray != null) tray.Dispose();
            if (mouseHook != null) mouseHook.Dispose();
            if (Peek != null && !Peek.IsDisposed) Peek.Dispose();
            if (Launcher != null && !Launcher.IsDisposed) Launcher.Dispose();
        }
    }
}
