using System;
using System.Collections;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Text;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows.Forms;
using Lite2alls.Core;
using Map = System.Collections.Generic.Dictionary<string, object>;

namespace Lite2alls.App
{
    public sealed class UpdateStatusDto
    {
        public string CurrentVersion = AppVersion.Current;
        public string Phase = "idle";
        public string LatestVersion = "";
        public string ReleaseName = "";
        public string ReleaseNotes = "";
        public string ReleaseUrl = AppVersion.ReleasesPageUrl;
        public string PublishedAt = "";
        public string AssetName = "";
        public long AssetSize;
        public string ExpectedSha256 = "";
        public int Progress;
        public long DownloadedBytes;
        public long TotalBytes;
        public string Message = "";
        public bool WritableInstallDir = true;
        public string InstallDir = "";
        public string LastCheckedUtc = "";
    }

    internal sealed class ReleaseUpdater
    {
        private const string MarkerFileName = "just-updated.txt";
        private readonly Lite2allsController controller;
        private readonly object gate = new object();
        private readonly JavaScriptSerializer json = new JavaScriptSerializer { MaxJsonLength = 4194304 };
        private readonly string installDir;
        private UpdateStatusDto current = new UpdateStatusDto();
        private string downloadUrl = "";
        private string latestReleaseUrl = AppVersion.ReleasesPageUrl;

        internal event Action<UpdateStatusDto> StatusChanged;
        internal event Action<string> UpdateAvailableSilently;
        internal event Action<string> JustUpdatedNotice;

        internal ReleaseUpdater(Lite2allsController controller)
        {
            this.controller = controller;
            ServicePointManager.SecurityProtocol |= SecurityProtocolType.Tls12;
            installDir = AppDomain.CurrentDomain.BaseDirectory.TrimEnd(Path.DirectorySeparatorChar);
            current.InstallDir = installDir;
            current.WritableInstallDir = UpdateLogic.CanWriteInstallDir(installDir);
            current.LastCheckedUtc = controller.State.Update != null ? (controller.State.Update.LastCheckedUtc ?? "") : "";
        }

        internal UpdateStatusDto GetStatus()
        {
            lock (gate)
            {
                return CloneStatus(current);
            }
        }

        private static UpdateStatusDto CloneStatus(UpdateStatusDto s)
        {
            return new UpdateStatusDto
            {
                CurrentVersion = s.CurrentVersion,
                Phase = s.Phase,
                LatestVersion = s.LatestVersion,
                ReleaseName = s.ReleaseName,
                ReleaseNotes = s.ReleaseNotes,
                ReleaseUrl = s.ReleaseUrl,
                PublishedAt = s.PublishedAt,
                AssetName = s.AssetName,
                AssetSize = s.AssetSize,
                ExpectedSha256 = s.ExpectedSha256,
                Progress = s.Progress,
                DownloadedBytes = s.DownloadedBytes,
                TotalBytes = s.TotalBytes,
                Message = s.Message,
                WritableInstallDir = s.WritableInstallDir,
                InstallDir = s.InstallDir,
                LastCheckedUtc = s.LastCheckedUtc
            };
        }

        private void UpdateState(Action<UpdateStatusDto> mutate)
        {
            UpdateStatusDto snapshot;
            lock (gate)
            {
                mutate(current);
                snapshot = CloneStatus(current);
            }
            Action<UpdateStatusDto> handler = StatusChanged;
            if (handler != null) handler(snapshot);
        }

        internal void OnAppStarted()
        {
            if (controller.Preview) return;
            try
            {
                string updatesDir = controller.Paths.UpdatesDir;
                if (Directory.Exists(updatesDir))
                {
                    string marker = Path.Combine(updatesDir, MarkerFileName);
                    if (File.Exists(marker))
                    {
                        string ver = File.ReadAllText(marker, Encoding.UTF8).Trim().TrimStart('\uFEFF');
                        File.Delete(marker);
                        if (!string.IsNullOrWhiteSpace(ver))
                        {
                            Action<string> notice = JustUpdatedNotice;
                            if (notice != null) notice(ver);
                        }
                    }
                    CleanupStaleFiles(updatesDir);
                }
            }
            catch (Exception ex) { controller.Report("更新标记清理失败: " + ex.Message); }

            if (controller.State.Update != null && controller.State.Update.AutoCheck && ShouldAutoCheck(controller.State.Update.LastCheckedUtc))
            {
                ScheduleSilentCheck();
            }
        }

        private static bool ShouldAutoCheck(string lastCheckedUtc)
        {
            if (string.IsNullOrWhiteSpace(lastCheckedUtc)) return true;
            DateTime parsed;
            if (!DateTime.TryParse(lastCheckedUtc, System.Globalization.CultureInfo.InvariantCulture,
                System.Globalization.DateTimeStyles.RoundtripKind, out parsed))
                return true;
            return (DateTime.UtcNow - parsed.ToUniversalTime()).TotalHours >= 24.0;
        }

        private async void ScheduleSilentCheck()
        {
            try
            {
                await Task.Delay(8000);
                if (controller.State.Update != null && controller.State.Update.AutoCheck)
                    await CheckForUpdateAsync(true);
            }
            catch (Exception ex) { controller.Report("静默检查更新失败: " + ex.Message); }
        }

        private static void CleanupStaleFiles(string updatesDir)
        {
            DateTime cutoff = DateTime.UtcNow.AddHours(-12);
            foreach (string file in Directory.GetFiles(updatesDir))
            {
                try
                {
                    if ((file.EndsWith(".part", StringComparison.OrdinalIgnoreCase) ||
                         file.EndsWith(".zip", StringComparison.OrdinalIgnoreCase) ||
                         file.EndsWith(".ps1", StringComparison.OrdinalIgnoreCase)) &&
                        File.GetLastWriteTimeUtc(file) < cutoff)
                        File.Delete(file);
                }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
            foreach (string dir in Directory.GetDirectories(updatesDir))
            {
                try
                {
                    if (Directory.GetLastWriteTimeUtc(dir) < cutoff)
                        Directory.Delete(dir, true);
                }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
        }

        internal async Task<UpdateStatusDto> CheckForUpdateAsync(bool silent)
        {
            lock (gate)
            {
                if (current.Phase == "checking" || current.Phase == "downloading" ||
                    current.Phase == "verifying" || current.Phase == "applying")
                    return CloneStatus(current);
            }

            UpdateState(s =>
            {
                s.Phase = "checking";
                s.Progress = 0;
                s.DownloadedBytes = 0;
                s.TotalBytes = 0;
                s.Message = "正在检查更新…";
                s.WritableInstallDir = UpdateLogic.CanWriteInstallDir(installDir);
            });

            string mirror = controller.State.Update != null ? (controller.State.Update.MirrorPrefix ?? "") : "";
            try
            {
                string rawJson = await FetchReleaseJsonAsync(mirror);
                Map root = json.Deserialize<Map>(rawJson);
                string tag = Text(root, "tag_name");
                string name = Text(root, "name");
                string body = Text(root, "body");
                string htmlUrl = Text(root, "html_url");
                string publishedAt = Text(root, "published_at");
                string sha = UpdateLogic.ExtractSha256(body);

                string assetName = "";
                string assetUrl = "";
                long assetSize = 0;
                FindPackageAsset(root, out assetName, out assetUrl, out assetSize);

                Uri htmlUri;
                if (Uri.TryCreate(htmlUrl, UriKind.Absolute, out htmlUri) && UpdateLogic.IsAllowedOfficialHost(htmlUri))
                    latestReleaseUrl = htmlUrl;
                else
                    latestReleaseUrl = AppVersion.ReleasesPageUrl;

                string nowUtc = DateTime.UtcNow.ToString("o");
                if (!controller.Preview)
                {
                    try
                    {
                        controller.State.Update.LastCheckedUtc = nowUtc;
                        controller.Store.Save(controller.State);
                    }
                    catch (Exception ex) { controller.Report("保存更新检查时间失败: " + ex.Message); }
                }

                bool newer = UpdateLogic.IsNewer(tag, AppVersion.Current);
                if (newer && !string.IsNullOrEmpty(assetUrl))
                {
                    downloadUrl = assetUrl;
                    UpdateState(s =>
                    {
                        s.Phase = "available";
                        s.LatestVersion = tag;
                        s.ReleaseName = string.IsNullOrEmpty(name) ? tag : name;
                        s.ReleaseNotes = body ?? "";
                        s.ReleaseUrl = latestReleaseUrl;
                        s.PublishedAt = publishedAt ?? "";
                        s.AssetName = assetName;
                        s.AssetSize = assetSize;
                        s.ExpectedSha256 = sha ?? "";
                        s.LastCheckedUtc = nowUtc;
                        s.Message = "发现新版本 " + tag;
                    });
                    if (silent)
                    {
                        Action<string> notify = UpdateAvailableSilently;
                        if (notify != null) notify(tag);
                    }
                }
                else
                {
                    downloadUrl = "";
                    UpdateState(s =>
                    {
                        s.Phase = "upToDate";
                        s.LatestVersion = tag;
                        s.ReleaseName = string.IsNullOrEmpty(name) ? tag : name;
                        s.ReleaseNotes = "";
                        s.ReleaseUrl = latestReleaseUrl;
                        s.PublishedAt = publishedAt ?? "";
                        s.AssetName = "";
                        s.AssetSize = 0;
                        s.ExpectedSha256 = "";
                        s.LastCheckedUtc = nowUtc;
                        s.Message = newer
                            ? "发现新版本 " + tag + "，但未找到 x64 安装包，请前往发布页下载。"
                            : "当前已是最新版本 (v" + AppVersion.Current + ")";
                    });
                }
            }
            catch (Exception ex)
            {
                string friendly = FormatNetworkError(ex);
                controller.Report("检查更新失败: " + ex.Message);
                UpdateState(s =>
                {
                    if (silent)
                    {
                        s.Phase = "idle";
                        s.Message = "";
                    }
                    else
                    {
                        s.Phase = "error";
                        s.Message = friendly;
                    }
                });
            }
            return GetStatus();
        }

        private async Task<string> FetchReleaseJsonAsync(string mirror)
        {
            bool retryMirror = false;
            try
            {
                return await GetTextAsync(AppVersion.LatestReleaseApiUrl, false);
            }
            catch (WebException)
            {
                if (string.IsNullOrWhiteSpace(mirror)) throw;
                retryMirror = true;
            }
            if (retryMirror)
            {
                string mirrored = UpdateLogic.BuildRequestUrl(AppVersion.LatestReleaseApiUrl, mirror);
                return await GetTextAsync(mirrored, true);
            }
            throw new InvalidOperationException("检查更新失败");
        }

        private static async Task<string> GetTextAsync(string url, bool allowAnyRedirect)
        {
            HttpWebRequest req = CreateRequest(url);
            req.Accept = "application/vnd.github+json";
            using (HttpWebResponse resp = (HttpWebResponse)await req.GetResponseAsync())
            {
                if (!allowAnyRedirect && !UpdateLogic.IsAllowedOfficialHost(resp.ResponseUri))
                    throw new InvalidDataException("更新地址重定向到了不受信任的主机");
                using (Stream stream = resp.GetResponseStream())
                using (var reader = new StreamReader(stream, Encoding.UTF8))
                    return await reader.ReadToEndAsync();
            }
        }

        private static HttpWebRequest CreateRequest(string url)
        {
            var req = (HttpWebRequest)WebRequest.Create(url);
            req.Method = "GET";
            req.UserAgent = "Lite2alls/" + AppVersion.Current;
            req.Timeout = 15000;
            req.ReadWriteTimeout = 20000;
            req.AllowAutoRedirect = true;
            req.MaximumAutomaticRedirections = 5;
            req.AutomaticDecompression = DecompressionMethods.GZip | DecompressionMethods.Deflate;
            req.Proxy = WebRequest.DefaultWebProxy;
            if (req.Proxy != null) req.Proxy.Credentials = CredentialCache.DefaultCredentials;
            return req;
        }

        private static void FindPackageAsset(Map root, out string assetName, out string assetUrl, out long assetSize)
        {
            assetName = "";
            assetUrl = "";
            assetSize = 0;
            object rawAssets;
            if (root == null || !root.TryGetValue("assets", out rawAssets) || rawAssets == null) return;
            IEnumerable items = rawAssets as IEnumerable;
            if (items == null) return;
            string fallbackName = "", fallbackUrl = "";
            long fallbackSize = 0;
            foreach (object obj in items)
            {
                Map asset = obj as Map;
                if (asset == null) continue;
                string name = Text(asset, "name");
                string url = Text(asset, "browser_download_url");
                long size = 0;
                object rawSize;
                if (asset.TryGetValue("size", out rawSize) && rawSize != null)
                {
                    try { size = Convert.ToInt64(rawSize); }
                    catch (Exception) { size = 0; }
                }
                Uri uri;
                if (!Uri.TryCreate(url, UriKind.Absolute, out uri) || !UpdateLogic.IsAllowedOfficialHost(uri))
                    continue;
                if (name.StartsWith("Lite2alls-", StringComparison.OrdinalIgnoreCase) &&
                    name.EndsWith("-win-x64.zip", StringComparison.OrdinalIgnoreCase))
                {
                    assetName = name;
                    assetUrl = url;
                    assetSize = size;
                    return;
                }
                if (fallbackUrl.Length == 0 &&
                    name.IndexOf("win-x64", StringComparison.OrdinalIgnoreCase) >= 0 &&
                    name.EndsWith(".zip", StringComparison.OrdinalIgnoreCase))
                {
                    fallbackName = name;
                    fallbackUrl = url;
                    fallbackSize = size;
                }
            }
            if (fallbackUrl.Length > 0)
            {
                assetName = fallbackName;
                assetUrl = fallbackUrl;
                assetSize = fallbackSize;
            }
        }

        internal async Task<UpdateStatusDto> ApplyUpdateAsync()
        {
            if (controller.Preview)
                throw new InvalidOperationException("截图模式禁止执行在线更新");

            string targetVer;
            string targetUrl;
            string expectedSha;
            long expectedSize;
            lock (gate)
            {
                if (current.Phase != "available" || string.IsNullOrEmpty(downloadUrl))
                    return CloneStatus(current);
                targetVer = current.LatestVersion;
                targetUrl = downloadUrl;
                expectedSha = current.ExpectedSha256;
                expectedSize = current.AssetSize;
            }

            bool writable = UpdateLogic.CanWriteInstallDir(installDir);
            if (!writable)
            {
                UpdateState(s =>
                {
                    s.WritableInstallDir = false;
                    s.Phase = "error";
                    s.Message = "当前程序目录无写入权限，请点击「发布页」手动下载覆盖，或将 Lite2alls 移至便携目录。";
                });
                return GetStatus();
            }

            string mirror = controller.State.Update != null ? (controller.State.Update.MirrorPrefix ?? "") : "";
            string finalUrl = UpdateLogic.BuildRequestUrl(targetUrl, mirror);
            bool usingMirror = !string.IsNullOrWhiteSpace(mirror);

            string updatesDir = controller.Paths.UpdatesDir;
            Directory.CreateDirectory(updatesDir);
            string safeVer = SanitizeFileToken(targetVer);
            string partPath = Path.Combine(updatesDir, "download-" + safeVer + ".zip.part");
            string zipPath = Path.Combine(updatesDir, "download-" + safeVer + ".zip");
            string stageRoot = Path.Combine(updatesDir, "stage-" + safeVer + "-" + Guid.NewGuid().ToString("N").Substring(0, 8));
            string scriptPath = Path.Combine(updatesDir, "apply-update.ps1");
            string markerPath = Path.Combine(updatesDir, MarkerFileName);

            try
            {
                if (File.Exists(partPath)) File.Delete(partPath);
                if (File.Exists(zipPath)) File.Delete(zipPath);

                UpdateState(s =>
                {
                    s.Phase = "downloading";
                    s.Progress = 0;
                    s.DownloadedBytes = 0;
                    s.TotalBytes = expectedSize;
                    s.Message = "正在下载 " + targetVer + "…";
                });

                await DownloadFileAsync(finalUrl, partPath, expectedSize, usingMirror);
                File.Move(partPath, zipPath);

                UpdateState(s =>
                {
                    s.Phase = "verifying";
                    s.Progress = 100;
                    s.Message = "正在校验安装包完整性…";
                });

                string payloadDir = await Task.Run(delegate
                {
                    if (!string.IsNullOrEmpty(expectedSha))
                    {
                        string actual = UpdateLogic.ComputeFileSha256(zipPath);
                        if (!string.Equals(actual, expectedSha, StringComparison.OrdinalIgnoreCase))
                            throw new InvalidDataException("安装包 SHA-256 校验失败，已中止更新。");
                    }
                    string extracted = UpdateLogic.SafeExtractZip(zipPath, stageRoot);
                    string err;
                    if (!UpdateLogic.ValidateStagedPayload(extracted, out err))
                        throw new InvalidDataException(err);
                    return extracted;
                });

                UpdateState(s =>
                {
                    s.Phase = "applying";
                    s.Message = "正在重启并应用更新…";
                });

                int pid;
                using (Process self = Process.GetCurrentProcess()) pid = self.Id;
                string cleanVer = targetVer.TrimStart('v', 'V');
                string script = UpdateLogic.BuildApplyScript(
                    pid,
                    installDir,
                    payloadDir,
                    stageRoot,
                    zipPath,
                    controller.Paths.LogPath,
                    markerPath,
                    cleanVer);
                // 使用带 BOM 的 UTF-8，确保 Windows PowerShell 5.1 正确解析中文路径。
                File.WriteAllText(scriptPath, script, new UTF8Encoding(true));

                var startInfo = new ProcessStartInfo
                {
                    FileName = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"),
                    Arguments = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File \"" + scriptPath + "\"",
                    UseShellExecute = false,
                    CreateNoWindow = true,
                    WorkingDirectory = updatesDir
                };
                using (Process helper = Process.Start(startInfo))
                {
                    if (helper == null) throw new IOException("无法启动更新替换进程");
                }

                ScheduleQuit();
            }
            catch (Exception ex)
            {
                try { if (File.Exists(partPath)) File.Delete(partPath); } catch (IOException) { }
                try { if (File.Exists(zipPath)) File.Delete(zipPath); } catch (IOException) { }
                try { if (Directory.Exists(stageRoot)) Directory.Delete(stageRoot, true); } catch (IOException) { }
                controller.Report("应用更新失败: " + ex.Message);
                UpdateState(s =>
                {
                    s.Phase = "error";
                    s.Message = ex is InvalidDataException ? ex.Message : FormatNetworkError(ex);
                });
            }
            return GetStatus();
        }

        private async Task DownloadFileAsync(string url, string partPath, long expectedSize, bool allowAnyRedirect)
        {
            HttpWebRequest req = CreateRequest(url);
            req.Accept = "application/octet-stream";
            req.Timeout = 30000;
            req.ReadWriteTimeout = 30000;
            using (HttpWebResponse resp = (HttpWebResponse)await req.GetResponseAsync())
            {
                if (!allowAnyRedirect && !UpdateLogic.IsAllowedOfficialHost(resp.ResponseUri))
                    throw new InvalidDataException("下载链接重定向到了不受信任的主机");
                long total = resp.ContentLength > 0 ? resp.ContentLength : expectedSize;
                long received = 0;
                int lastTick = Environment.TickCount;
                byte[] buffer = new byte[32768];
                using (Stream input = resp.GetResponseStream())
                using (FileStream output = File.Create(partPath))
                {
                    int read;
                    while ((read = await input.ReadAsync(buffer, 0, buffer.Length)) > 0)
                    {
                        await output.WriteAsync(buffer, 0, read);
                        received += read;
                        int now = Environment.TickCount;
                        if (unchecked((uint)(now - lastTick)) >= 120 || (total > 0 && received >= total))
                        {
                            lastTick = now;
                            long r = received;
                            long t = total;
                            int pct = t > 0 ? (int)Math.Min(100, (r * 100L) / t) : 0;
                            UpdateState(s =>
                            {
                                s.DownloadedBytes = r;
                                s.TotalBytes = t;
                                s.Progress = pct;
                                s.Message = t > 0
                                    ? "正在下载 " + s.LatestVersion + " · " + pct + "%"
                                    : "正在下载 " + s.LatestVersion + " · " + (r / 1024) + " KB";
                            });
                        }
                    }
                }
            }
        }

        private async void ScheduleQuit()
        {
            await Task.Delay(180);
            if (controller.Launcher != null && controller.Launcher.IsHandleCreated && !controller.Launcher.IsDisposed)
                controller.Launcher.BeginInvoke((Action)controller.Quit);
            else
                controller.Quit();
        }

        internal LaunchResult OpenReleasePage()
        {
            string url = AppVersion.ReleasesPageUrl;
            Uri uri;
            if (Uri.TryCreate(latestReleaseUrl, UriKind.Absolute, out uri) && UpdateLogic.IsAllowedOfficialHost(uri))
                url = latestReleaseUrl;
            return AppLauncher.Launch(new AppEntry { TargetPath = url });
        }

        private static string SanitizeFileToken(string value)
        {
            var sb = new StringBuilder();
            foreach (char c in (value ?? "latest"))
            {
                if ((c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '.' || c == '-' || c == '_')
                    sb.Append(c);
            }
            return sb.Length == 0 ? "latest" : sb.ToString();
        }

        private static string FormatNetworkError(Exception ex)
        {
            WebException wex = ex as WebException;
            if (wex != null)
            {
                HttpWebResponse http = wex.Response as HttpWebResponse;
                if (http != null)
                {
                    int code = (int)http.StatusCode;
                    if (code == 403 || code == 429)
                        return "GitHub API 访问频率受限，请稍后再试或配置代理/镜像。";
                    if (code == 404)
                        return "未找到可更新的正式版本。";
                    return "请求失败（HTTP " + code + "），请稍后重试。";
                }
                return "无法连接 GitHub，请检查网络、系统代理或配置加速镜像。";
            }
            return string.IsNullOrWhiteSpace(ex.Message) ? "更新检查失败，请稍后重试。" : ex.Message;
        }

        private static string Text(Map map, string key)
        {
            object value;
            return map != null && map.TryGetValue(key, out value) ? value as string ?? "" : "";
        }
    }
}
