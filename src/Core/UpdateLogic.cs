using System;
using System.IO;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;

namespace Lite2alls.Core
{
    public static class UpdateLogic
    {
        private const int MaxZipEntries = 500;
        private const long MaxZipBytes = 100L * 1024L * 1024L;
        private static readonly Regex Sha256Regex = new Regex(
            @"SHA-?256[^\r\n0-9a-fA-F]{0,16}([0-9a-fA-F]{64})\b",
            RegexOptions.IgnoreCase | RegexOptions.Compiled);

        private static readonly string[] AllowedHosts =
        {
            "api.github.com",
            "github.com",
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com",
            "codeload.github.com"
        };

        private static readonly string[] RequiredPayloadFiles =
        {
            "Lite2alls.exe",
            "Microsoft.Web.WebView2.Core.dll",
            "Microsoft.Web.WebView2.WinForms.dll",
            "WebView2Loader.dll",
            @"web\index.html",
            @"web\peek.html",
            @"web\search.html"
        };

        public static bool TryParseSemVer(string raw, out Version version)
        {
            version = null;
            if (string.IsNullOrWhiteSpace(raw)) return false;
            string clean = raw.Trim();
            if (clean.StartsWith("v", StringComparison.OrdinalIgnoreCase)) clean = clean.Substring(1);
            int dash = clean.IndexOf('-');
            if (dash >= 0) clean = clean.Substring(0, dash);
            int plus = clean.IndexOf('+');
            if (plus >= 0) clean = clean.Substring(0, plus);
            string[] parts = clean.Split('.');
            if (parts.Length < 2 || parts.Length > 3) return false;
            int[] nums = new int[3];
            for (int i = 0; i < parts.Length; i++)
            {
                if (parts[i].Length == 0) return false;
                for (int j = 0; j < parts[i].Length; j++)
                    if (parts[i][j] < '0' || parts[i][j] > '9') return false;
                if (!int.TryParse(parts[i], out nums[i]) || nums[i] < 0) return false;
            }
            version = new Version(nums[0], nums[1], nums[2]);
            return true;
        }

        public static bool IsNewer(string remoteTag, string currentVersion)
        {
            Version remote;
            Version current;
            return TryParseSemVer(remoteTag, out remote) &&
                TryParseSemVer(currentVersion, out current) &&
                remote > current;
        }

        public static string ExtractSha256(string text)
        {
            if (string.IsNullOrEmpty(text)) return null;
            Match match = Sha256Regex.Match(text);
            return match.Success ? match.Groups[1].Value.ToUpperInvariant() : null;
        }

        public static string NormalizeMirrorPrefix(string raw, bool silentFallback)
        {
            if (string.IsNullOrWhiteSpace(raw)) return "";
            string trimmed = raw.Trim();
            if (trimmed.IndexOf(' ') >= 0 || trimmed.IndexOf('\t') >= 0 ||
                trimmed.IndexOf('\r') >= 0 || trimmed.IndexOf('\n') >= 0 ||
                trimmed.IndexOf('"') >= 0 || trimmed.IndexOf('\'') >= 0 || trimmed.IndexOf('`') >= 0)
            {
                if (silentFallback) return "";
                throw new ArgumentException("镜像地址格式无效");
            }
            if (trimmed.IndexOf("://", StringComparison.Ordinal) < 0) trimmed = "https://" + trimmed;
            Uri uri;
            if (!Uri.TryCreate(trimmed, UriKind.Absolute, out uri) ||
                (!string.Equals(uri.Scheme, "https", StringComparison.OrdinalIgnoreCase) &&
                 !string.Equals(uri.Scheme, "http", StringComparison.OrdinalIgnoreCase)) ||
                string.IsNullOrWhiteSpace(uri.Host))
            {
                if (silentFallback) return "";
                throw new ArgumentException("镜像地址格式无效");
            }
            string normalized = trimmed.EndsWith("/", StringComparison.Ordinal) ? trimmed : trimmed + "/";
            return normalized;
        }

        public static bool IsAllowedOfficialHost(Uri uri)
        {
            if (uri == null || !string.Equals(uri.Scheme, "https", StringComparison.OrdinalIgnoreCase))
                return false;
            string host = uri.Host;
            for (int i = 0; i < AllowedHosts.Length; i++)
                if (string.Equals(host, AllowedHosts[i], StringComparison.OrdinalIgnoreCase))
                    return true;
            return false;
        }

        public static string BuildRequestUrl(string officialUrl, string mirrorPrefix)
        {
            Uri officialUri;
            if (!Uri.TryCreate(officialUrl, UriKind.Absolute, out officialUri) || !IsAllowedOfficialHost(officialUri))
                throw new ArgumentException("不受信任的更新地址");
            string mirror = NormalizeMirrorPrefix(mirrorPrefix, false);
            return mirror.Length == 0 ? officialUrl : mirror + officialUrl;
        }

        public static string ComputeFileSha256(string filePath)
        {
            using (var stream = new FileStream(filePath, FileMode.Open, FileAccess.Read, FileShare.Read))
            using (SHA256 sha = SHA256.Create())
            {
                byte[] hash = sha.ComputeHash(stream);
                return BitConverter.ToString(hash).Replace("-", "").ToUpperInvariant();
            }
        }

        public static string SafeExtractZip(string zipPath, string destDir)
        {
            if (Directory.Exists(destDir)) Directory.Delete(destDir, true);
            Directory.CreateDirectory(destDir);
            string destRoot = Path.GetFullPath(destDir);
            if (!destRoot.EndsWith(Path.DirectorySeparatorChar.ToString(), StringComparison.Ordinal))
                destRoot += Path.DirectorySeparatorChar;

            int entryCount = 0;
            long totalBytes = 0;
            byte[] buffer = new byte[32768];
            using (ZipArchive archive = ZipFile.OpenRead(zipPath))
            {
                foreach (ZipArchiveEntry entry in archive.Entries)
                {
                    if (++entryCount > MaxZipEntries)
                        throw new InvalidDataException("更新包文件数量超出安全限制");
                    string relative = (entry.FullName ?? "").Replace('/', Path.DirectorySeparatorChar);
                    if (relative.Length == 0 || relative.EndsWith(Path.DirectorySeparatorChar.ToString(), StringComparison.Ordinal))
                        continue;
                    if (Path.IsPathRooted(relative))
                        throw new InvalidDataException("压缩包包含非法路径");
                    string target = Path.GetFullPath(Path.Combine(destRoot, relative));
                    if (!target.StartsWith(destRoot, StringComparison.OrdinalIgnoreCase))
                        throw new InvalidDataException("压缩包包含非法路径");
                    string dir = Path.GetDirectoryName(target);
                    if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
                    using (Stream input = entry.Open())
                    using (FileStream output = File.Create(target))
                    {
                        int read;
                        while ((read = input.Read(buffer, 0, buffer.Length)) > 0)
                        {
                            totalBytes += read;
                            if (totalBytes > MaxZipBytes)
                                throw new InvalidDataException("更新包解压体积超出安全限制");
                            output.Write(buffer, 0, read);
                        }
                    }
                }
            }

            if (File.Exists(Path.Combine(destRoot, "Lite2alls.exe")))
                return destRoot.TrimEnd(Path.DirectorySeparatorChar);
            string nested = Path.Combine(destRoot, "Lite2alls");
            if (File.Exists(Path.Combine(nested, "Lite2alls.exe")))
                return nested;
            return destRoot.TrimEnd(Path.DirectorySeparatorChar);
        }

        public static bool ValidateStagedPayload(string payloadDir, out string error)
        {
            error = null;
            if (string.IsNullOrWhiteSpace(payloadDir) || !Directory.Exists(payloadDir))
            {
                error = "解压目录无效";
                return false;
            }
            for (int i = 0; i < RequiredPayloadFiles.Length; i++)
            {
                string file = Path.Combine(payloadDir, RequiredPayloadFiles[i]);
                if (!File.Exists(file))
                {
                    error = "更新包缺少必要文件：" + RequiredPayloadFiles[i];
                    return false;
                }
                if (new FileInfo(file).Length <= 0)
                {
                    error = "更新包文件损坏（空文件）：" + RequiredPayloadFiles[i];
                    return false;
                }
            }
            return true;
        }

        public static bool CanWriteInstallDir(string installDir)
        {
            if (string.IsNullOrWhiteSpace(installDir) || !Directory.Exists(installDir)) return false;
            string probe = Path.Combine(installDir, ".__l2a_update_probe_" + Guid.NewGuid().ToString("N"));
            try
            {
                using (FileStream fs = File.Create(probe, 1, FileOptions.DeleteOnClose)) { }
                return true;
            }
            catch (UnauthorizedAccessException) { return false; }
            catch (IOException) { return false; }
        }

        private static string PsQuote(string value)
        {
            return "'" + (value ?? "").Replace("'", "''") + "'";
        }

        public static string BuildApplyScript(
            int targetPid,
            string installDir,
            string payloadDir,
            string stageRoot,
            string zipPath,
            string logPath,
            string markerPath,
            string newVersion)
        {
            string backupDir = Path.Combine(stageRoot, "__backup");
            var sb = new StringBuilder();
            sb.AppendLine("$ErrorActionPreference = 'Stop'");
            sb.AppendLine("$targetPid = " + targetPid);
            sb.AppendLine("$installDir = " + PsQuote(installDir));
            sb.AppendLine("$payloadDir = " + PsQuote(payloadDir));
            sb.AppendLine("$stageRoot = " + PsQuote(stageRoot));
            sb.AppendLine("$backupDir = " + PsQuote(backupDir));
            sb.AppendLine("$zipPath = " + PsQuote(zipPath));
            sb.AppendLine("$logPath = " + PsQuote(logPath));
            sb.AppendLine("$markerPath = " + PsQuote(markerPath));
            sb.AppendLine("$newVersion = " + PsQuote(newVersion));
            sb.AppendLine("$dlls = @('Microsoft.Web.WebView2.Core.dll','Microsoft.Web.WebView2.WinForms.dll','WebView2Loader.dll')");
            sb.AppendLine("function Write-UpdateLog($msg) {");
            sb.AppendLine("  try {");
            sb.AppendLine("    $logDir = Split-Path -Parent $logPath");
            sb.AppendLine("    if (-not (Test-Path -LiteralPath $logDir)) { New-Item -ItemType Directory -Path $logDir -Force | Out-Null }");
            sb.AppendLine("    $line = (Get-Date -Format 'yyyy-MM-dd HH:mm:ss') + ' [Updater] ' + $msg");
            sb.AppendLine("    Add-Content -LiteralPath $logPath -Value $line -Encoding UTF8");
            sb.AppendLine("  } catch {}");
            sb.AppendLine("}");
            sb.AppendLine("$deadline = (Get-Date).AddSeconds(20)");
            sb.AppendLine("while ((Get-Date) -lt $deadline) {");
            sb.AppendLine("  $proc = Get-Process -Id $targetPid -ErrorAction SilentlyContinue");
            sb.AppendLine("  if (-not $proc) { break }");
            sb.AppendLine("  Start-Sleep -Milliseconds 200");
            sb.AppendLine("}");
            sb.AppendLine("Start-Sleep -Milliseconds 600");
            sb.AppendLine("$backedUp = $false");
            sb.AppendLine("try {");
            sb.AppendLine("  if (Test-Path -LiteralPath $backupDir) { Remove-Item -LiteralPath $backupDir -Recurse -Force }");
            sb.AppendLine("  New-Item -ItemType Directory -Path $backupDir -Force | Out-Null");
            sb.AppendLine("  $oldExe = Join-Path $installDir 'Lite2alls.exe'");
            sb.AppendLine("  if (Test-Path -LiteralPath $oldExe) { Copy-Item -LiteralPath $oldExe -Destination (Join-Path $backupDir 'Lite2alls.exe') -Force }");
            sb.AppendLine("  foreach ($d in $dlls) {");
            sb.AppendLine("    $src = Join-Path $installDir $d");
            sb.AppendLine("    if (Test-Path -LiteralPath $src) { Copy-Item -LiteralPath $src -Destination (Join-Path $backupDir $d) -Force }");
            sb.AppendLine("  }");
            sb.AppendLine("  $oldWeb = Join-Path $installDir 'web'");
            sb.AppendLine("  if (Test-Path -LiteralPath $oldWeb) { Copy-Item -LiteralPath $oldWeb -Destination (Join-Path $backupDir 'web') -Recurse -Force }");
            sb.AppendLine("  $backedUp = $true");
            sb.AppendLine("  $copied = $false");
            sb.AppendLine("  $lastErr = $null");
            sb.AppendLine("  for ($attempt = 1; $attempt -le 12; $attempt++) {");
            sb.AppendLine("    try {");
            sb.AppendLine("      Copy-Item -LiteralPath (Join-Path $payloadDir 'Lite2alls.exe') -Destination $oldExe -Force");
            sb.AppendLine("      foreach ($d in $dlls) {");
            sb.AppendLine("        Copy-Item -LiteralPath (Join-Path $payloadDir $d) -Destination (Join-Path $installDir $d) -Force");
            sb.AppendLine("      }");
            sb.AppendLine("      $newWeb = Join-Path $payloadDir 'web'");
            sb.AppendLine("      if (Test-Path -LiteralPath $oldWeb) { Remove-Item -LiteralPath $oldWeb -Recurse -Force }");
            sb.AppendLine("      Copy-Item -LiteralPath $newWeb -Destination $oldWeb -Recurse -Force");
            sb.AppendLine("      $copied = $true");
            sb.AppendLine("      break");
            sb.AppendLine("    } catch {");
            sb.AppendLine("      $lastErr = $_");
            sb.AppendLine("      Start-Sleep -Milliseconds 400");
            sb.AppendLine("    }");
            sb.AppendLine("  }");
            sb.AppendLine("  if (-not $copied) { throw $lastErr }");
            sb.AppendLine("  $markerDir = Split-Path -Parent $markerPath");
            sb.AppendLine("  if (-not (Test-Path -LiteralPath $markerDir)) { New-Item -ItemType Directory -Path $markerDir -Force | Out-Null }");
            sb.AppendLine("  Set-Content -LiteralPath $markerPath -Value $newVersion -Encoding UTF8 -NoNewline");
            sb.AppendLine("  Write-UpdateLog ('Updated successfully to v' + $newVersion)");
            sb.AppendLine("  Start-Process -FilePath $oldExe -ArgumentList '--show' -WorkingDirectory $installDir");
            sb.AppendLine("} catch {");
            sb.AppendLine("  Write-UpdateLog ('Update failed: ' + $_.Exception.Message)");
            sb.AppendLine("  if ($backedUp) {");
            sb.AppendLine("    try {");
            sb.AppendLine("      $bExe = Join-Path $backupDir 'Lite2alls.exe'");
            sb.AppendLine("      if (Test-Path -LiteralPath $bExe) { Copy-Item -LiteralPath $bExe -Destination (Join-Path $installDir 'Lite2alls.exe') -Force }");
            sb.AppendLine("      foreach ($d in $dlls) {");
            sb.AppendLine("        $bDll = Join-Path $backupDir $d");
            sb.AppendLine("        if (Test-Path -LiteralPath $bDll) { Copy-Item -LiteralPath $bDll -Destination (Join-Path $installDir $d) -Force }");
            sb.AppendLine("      }");
            sb.AppendLine("      $bWeb = Join-Path $backupDir 'web'");
            sb.AppendLine("      $iWeb = Join-Path $installDir 'web'");
            sb.AppendLine("      if (Test-Path -LiteralPath $bWeb) {");
            sb.AppendLine("        if (Test-Path -LiteralPath $iWeb) { Remove-Item -LiteralPath $iWeb -Recurse -Force }");
            sb.AppendLine("        Copy-Item -LiteralPath $bWeb -Destination $iWeb -Recurse -Force");
            sb.AppendLine("      }");
            sb.AppendLine("    } catch { Write-UpdateLog ('Rollback failed: ' + $_.Exception.Message) }");
            sb.AppendLine("  }");
            sb.AppendLine("  $fallbackExe = Join-Path $installDir 'Lite2alls.exe'");
            sb.AppendLine("  if (Test-Path -LiteralPath $fallbackExe) { Start-Process -FilePath $fallbackExe -ArgumentList '--show' -WorkingDirectory $installDir }");
            sb.AppendLine("} finally {");
            sb.AppendLine("  try { if (Test-Path -LiteralPath $stageRoot) { Remove-Item -LiteralPath $stageRoot -Recurse -Force } } catch {}");
            sb.AppendLine("  try { if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force } } catch {}");
            sb.AppendLine("  try { if ($PSCommandPath -and (Test-Path -LiteralPath $PSCommandPath)) { Remove-Item -LiteralPath $PSCommandPath -Force } } catch {}");
            sb.AppendLine("}");
            return sb.ToString();
        }
    }
}
