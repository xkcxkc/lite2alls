using System;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;
using Lite2alls.Core;

namespace Lite2alls.App
{
    internal sealed partial class PeekHostForm
    {
        internal const string PeekPageUrl = Lite2allsResources.Origin + "peek.html";
        private WebView2 web;
        private CoreWebView2 core;
        private int failures;
        private bool loaded;
        internal bool HasPage { get { return File.Exists(Path.Combine(Resources.Root, "peek.html")); } }

        internal bool IsCurrent(object sender) { return !closing && core != null && core == sender; }

        internal void Post(object value)
        {
            if (closing || core == null) return;
            try { core.PostWebMessageAsJson(bridge.Json.Serialize(value)); }
            catch (Exception ex) { bridge.Log(ex.Message); }
        }

        internal void Notify(string name, object data)
        {
            if (loaded) Post(new { type = name, data });
        }

        private async void EnsureBrowser()
        {
            if (closing || web != null) return;
            if (!HasPage) return;
            Controls.Clear();
            WebView2 control = new WebView2 { Dock = DockStyle.Fill, DefaultBackgroundColor = NeutralBackColor() };
            web = control;
            Controls.Add(control);
            try
            {
                CoreWebView2Environment env = await Controller.WebEnv.GetAsync();
                if (control != web || closing || control.IsDisposed) return;
                await control.EnsureCoreWebView2Async(env);
                if (control != web || closing || control.IsDisposed) return;
                core = control.CoreWebView2;
                core.Settings.AreDefaultContextMenusEnabled = false;
                core.Settings.AreDevToolsEnabled = false;
                core.Settings.AreHostObjectsAllowed = false;
                core.Settings.IsZoomControlEnabled = false;
                core.Settings.AreBrowserAcceleratorKeysEnabled = false;
                core.Settings.IsStatusBarEnabled = false;
                core.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All);
                core.WebResourceRequested += Resources.Requested;
                core.WebMessageReceived += bridge.Receive;
                core.NavigationStarting += delegate(object sender, CoreWebView2NavigationStartingEventArgs e)
                {
                    e.Cancel = !Lite2allsResources.TrustedPage(e.Uri, "/peek.html");
                    if (!e.Cancel) loaded = false;
                };
                core.NewWindowRequested += delegate(object sender, CoreWebView2NewWindowRequestedEventArgs e) { e.Handled = true; };
                core.PermissionRequested += delegate(object sender, CoreWebView2PermissionRequestedEventArgs e)
                    { e.State = CoreWebView2PermissionState.Deny; };
                core.DownloadStarting += delegate(object sender, CoreWebView2DownloadStartingEventArgs e) { e.Cancel = true; };
                core.ProcessFailed += delegate(object sender, CoreWebView2ProcessFailedEventArgs e)
                {
                    var kind = e.ProcessFailedKind;
                    if (IsCurrent(sender) && (kind == CoreWebView2ProcessFailedKind.BrowserProcessExited ||
                        kind == CoreWebView2ProcessFailedKind.RenderProcessExited ||
                        kind == CoreWebView2ProcessFailedKind.RenderProcessUnresponsive))
                        BeginInvoke(new Action(delegate { Recover(control, kind.ToString()); }));
                };
                core.NavigationCompleted += async delegate(object sender, CoreWebView2NavigationCompletedEventArgs e)
                {
                    if (!IsCurrent(sender)) return;
                    if (!e.IsSuccess)
                    {
                        string reason = e.WebErrorStatus.ToString();
                        if (e.WebErrorStatus != CoreWebView2WebErrorStatus.OperationCanceled)
                            BeginInvoke(new Action(delegate { Recover(control, reason); }));
                        return;
                    }
                    await NormalizeWebZoom(control);
                    if (!IsCurrent(sender)) return;
                    loaded = true;
                    failures = 0;
                    Notify("ready", bridge.State());
                    if (Visible && !Screenshot) control.Focus();
                };
                core.Navigate(PeekPageUrl);
            }
            catch (Exception ex) { Recover(control, ex.ToString()); }
        }

        private async void DpiChangedZoom(WebView2 control) { await NormalizeWebZoom(control); }

        private async Task NormalizeWebZoom(WebView2 control)
        {
            try
            {
                if (control != web || closing || control.IsDisposed || control.CoreWebView2 == null) return;
                double currentZoom = control.ZoomFactor;
                string raw = await control.ExecuteScriptAsync("window.devicePixelRatio");
                if (control != web || closing || control.IsDisposed) return;
                double dpr;
                if (!double.TryParse(raw, NumberStyles.Float, CultureInfo.InvariantCulture, out dpr) || dpr <= 0) return;
                double desiredZoom = (DeviceDpi / 96.0) / (dpr / currentZoom);
                if (Math.Abs(currentZoom - desiredZoom) > 0.001) control.ZoomFactor = desiredZoom;
            }
            catch (Exception ex) { bridge.Log(ex.Message); }
        }

        private async void Recover(WebView2 control, string reason)
        {
            if (closing || control != web) return;
            bridge.Log(reason);
            loaded = false;
            core = null;
            web = null;
            ResetOffice();
            Recording(false);
            Controls.Remove(control);
            control.Dispose();
            if (++failures > 3) return;
            await Task.Delay(400 * failures);
            if (!closing && Visible) EnsureBrowser();
        }

        private int frameNavSeq;
        internal async Task CaptureScreenshotsAsync(string samples, string output)
        {
            ScreenshotSamples.PopulateSyntheticBackdrop(ScreenBackdrop, new Rectangle(0, 0, 2560, 1440));
            Present(false);
            DateTime deadline = DateTime.UtcNow.AddSeconds(25);
            while (!loaded || await web.ExecuteScriptAsync(
                "!!window.__rightPeekReady && typeof window.__rightPeekSetView === 'function'") != "true")
            {
                if (DateTime.UtcNow >= deadline) throw new TimeoutException("Peek 前端未就绪");
                await Task.Delay(80);
            }
            core.FrameNavigationCompleted += delegate { System.Threading.Interlocked.Increment(ref frameNavSeq); };
            string[] names = { "05_peek_image", "06_peek_html_render", "07_peek_folder", "09_peek_cad_dxf" };
            string[] files = { Path.Combine("Gallery", "01_mountain.png"), "demo.html", "SampleFolder", "floorplan.dxf" };
            Rectangle area = new Rectangle(0, 0, 1920, 1040);
            for (int i = 0; i < names.Length; i++)
            {
                Suppress(false);
                int beforeNav = System.Threading.Volatile.Read(ref frameNavSeq);
                PreviewPayload data = await bridge.Preview(Path.Combine(samples, files[i]), "fast");
                ApplyAutoSize(data, area);
                ApplyWindowRegion();
                ScreenBackdrop.SliceRegion(Bounds);
                string script = "window.__rpDone=false;Promise.resolve(window.__rightPeekSetView('preview'," +
                    bridge.Json.Serialize(bridge.State()) +
                    ")).then(()=>document.fonts.ready).then(()=>requestAnimationFrame(()=>requestAnimationFrame(()=>window.__rpDone=true)));";
                await web.ExecuteScriptAsync(script);
                deadline = DateTime.UtcNow.AddSeconds(12);
                while (await web.ExecuteScriptAsync("window.__rpDone === true") != "true")
                {
                    if (DateTime.UtcNow >= deadline) throw new TimeoutException(names[i]);
                    await Task.Delay(60);
                }
                if (names[i] == "06_peek_html_render")
                {
                    DateTime navEnd = DateTime.UtcNow.AddSeconds(4);
                    while (System.Threading.Volatile.Read(ref frameNavSeq) == beforeNav && DateTime.UtcNow < navEnd)
                        await Task.Delay(60);
                    await Task.Delay(900);
                }
                else await Task.Delay(450);
                string file = Path.Combine(output, names[i] + ".png");
                using (var stream = new FileStream(file, FileMode.Create, FileAccess.Write, FileShare.None))
                    await core.CapturePreviewAsync(CoreWebView2CapturePreviewImageFormat.Png, stream);
                Console.WriteLine("PASS {0}.png ({1}x{2})", names[i], Width, Height);
            }
            HidePeek();
        }
    }
}
