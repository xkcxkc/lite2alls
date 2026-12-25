use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub const REQUIRED_PAYLOAD_FILES: [&str; 5] = [
    "Lite2allsRust.exe",
    "WebView2Loader.dll",
    "web/index.html",
    "web/peek.html",
    "web/search.html",
];
fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}
fn reparse(p: &Path) -> io::Result<bool> {
    Ok(fs::symlink_metadata(p)?.file_attributes() & 0x400 != 0)
}

fn host(url: &str) -> Option<&str> {
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '"' | '\'' | '\x60'))
    {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let (name, port) = if authority.starts_with('[') {
        let (ip, tail) = authority.split_once(']')?;
        ip[1..].parse::<std::net::Ipv6Addr>().ok()?;
        (
            ip,
            if tail.is_empty() {
                None
            } else {
                Some(tail.strip_prefix(':')?)
            },
        )
    } else {
        let (name, port) = authority
            .split_once(':')
            .map_or((authority, None), |(n, p)| (n, Some(p)));
        if name.is_empty()
            || name.split('.').any(|s| {
                s.is_empty()
                    || !s
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
            })
        {
            return None;
        }
        (name, port)
    };
    if let Some(port) = port {
        port.parse::<u16>().ok()?;
    }
    Some(name)
}
fn safe_component(part: &str) -> bool {
    let base = part
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    !part.is_empty()
        && !part.ends_with(['.', ' '])
        && !part
            .chars()
            .any(|c| c.is_control() || "<>:\"|?*".contains(c))
        && !matches!(
            base.as_str(),
            "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|p| {
            base.strip_prefix(p)
                .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
        })
}

pub struct UpdateLogic;
impl UpdateLogic {
    pub fn try_parse_sem_ver(raw: &str) -> Option<[i32; 3]> {
        let raw = raw.trim();
        let mut iter = raw
            .strip_prefix(['v', 'V'])
            .unwrap_or(raw)
            .split(['-', '+'])
            .next()?
            .split('.');
        let number = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| s.parse::<i32>().ok())
                .flatten()
        };
        let v = [
            number(iter.next()?)?,
            number(iter.next()?)?,
            number(iter.next().unwrap_or("0"))?,
        ];
        iter.next().is_none().then_some(v)
    }
    pub fn is_newer(remote: &str, current: &str) -> bool {
        Self::try_parse_sem_ver(remote)
            .zip(Self::try_parse_sem_ver(current))
            .is_some_and(|(r, c)| r > c)
    }
    pub fn extract_sha256(text: &str) -> Option<String> {
        let text = text.to_ascii_uppercase();
        for (i, _) in text.match_indices("SHA") {
            let tail = &text[i + 3..];
            let Some(tail) = tail.strip_prefix('-').unwrap_or(tail).strip_prefix("256") else {
                continue;
            };
            let sep = tail
                .split(|c: char| c.is_ascii_hexdigit() || matches!(c, '\r' | '\n'))
                .next()?;
            if sep.encode_utf16().count() > 16 {
                continue;
            }
            let rest = &tail[sep.len()..];
            if let Some(hash) = rest.get(..64) {
                if hash.bytes().all(|b| b.is_ascii_hexdigit())
                    && !rest[64..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
                {
                    return Some(hash.into());
                }
            }
        }
        None
    }
    pub fn normalize_mirror_prefix(raw: &str, silent: bool) -> io::Result<String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Ok(String::new());
        }
        let mut url = if raw.contains("://") {
            raw.to_string()
        } else {
            format!("https://{raw}")
        };
        if host(&url).is_none() {
            return if silent {
                Ok(String::new())
            } else {
                Err(bad("镜像地址无效"))
            };
        }
        if !url.ends_with('/') {
            url.push('/')
        }
        Ok(url)
    }
    pub fn is_allowed_official_host(url: &str) -> bool {
        url.get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
            && host(url).is_some_and(|s| {
                matches!(
                    s.to_ascii_lowercase().as_str(),
                    "api.github.com"
                        | "github.com"
                        | "objects.githubusercontent.com"
                        | "release-assets.githubusercontent.com"
                        | "codeload.github.com"
                )
            })
    }
    pub fn build_request_url(url: &str, mirror: &str) -> io::Result<String> {
        if !Self::is_allowed_official_host(url) {
            return Err(bad("不受信任的更新地址"));
        }
        Ok(Self::normalize_mirror_prefix(mirror, false)? + url)
    }
    pub fn compute_file_sha256(path: impl AsRef<Path>) -> io::Result<String> {
        let mut sha = Sha256::new();
        io::copy(&mut File::open(path)?, &mut sha)?;
        Ok(format!("{:X}", sha.finalize()))
    }
    pub fn verify_sha256(path: impl AsRef<Path>, expected: &str) -> io::Result<bool> {
        Ok(Self::compute_file_sha256(path)?.eq_ignore_ascii_case(expected))
    }
    pub fn safe_extract_zip(zip: impl AsRef<Path>, dest: impl AsRef<Path>) -> io::Result<PathBuf> {
        let mut archive = zip::ZipArchive::new(File::open(zip)?)?;
        if archive.len() > 500 {
            return Err(bad("更新包文件数量超限"));
        }
        let root = dest.as_ref();
        // 不跟随旧目录里的重解析点，也不删除调用方已有文件。
        fs::create_dir_all(root)?;
        if root.read_dir()?.next().is_some() || reparse(root)? {
            return Err(bad("解压目录必须为空且不能为链接"));
        }
        let mut remaining = 100 * 1024 * 1024u64;
        let mut buf = [0u8; 32768];
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            let name = entry.name().replace('\\', "/");
            let rel = name.strip_suffix('/').unwrap_or(&name);
            if entry.is_symlink() || !rel.split('/').all(safe_component) {
                return Err(bad("压缩包包含非法路径"));
            }
            if name.ends_with('/') {
                continue;
            }
            if entry.size() > remaining {
                return Err(bad("更新包解压体积超限"));
            }
            let target = root.join(rel);
            fs::create_dir_all(target.parent().unwrap())?;
            let mut out = File::create_new(target)?;
            loop {
                let n = entry.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                remaining = remaining
                    .checked_sub(n as u64)
                    .ok_or_else(|| bad("更新包解压体积超限"))?;
                out.write_all(&buf[..n])?;
            }
        }
        for sub in ["", "Lite2allsRust", "Lite2alls"] {
            let d = root.join(sub);
            if d.join(REQUIRED_PAYLOAD_FILES[0]).is_file() {
                return Ok(d);
            }
        }
        Ok(root.into())
    }
    pub fn validate_staged_payload(dir: impl AsRef<Path>) -> io::Result<()> {
        let dir = dir.as_ref();
        if !dir.is_dir()
            || reparse(dir)?
            || dir.join("Lite2alls.exe").try_exists()?
            || reparse(&dir.join("web"))?
        {
            return Err(bad("不是 Rust 发行包"));
        }
        for name in REQUIRED_PAYLOAD_FILES {
            let file = dir.join(name);
            if !file.is_file() || reparse(&file)? || file.metadata()?.len() == 0 {
                return Err(bad(&format!("缺失或无效的更新文件 {name}")));
            }
        }
        Ok(())
    }
    pub fn can_write_install_dir(dir: impl AsRef<Path>) -> bool {
        let p = dir
            .as_ref()
            .join(format!(".__l2a_update_probe_{}", super::models::new_id()));
        File::create_new(&p)
            .and_then(|f| {
                drop(f);
                fs::remove_file(p)
            })
            .is_ok()
    }
    #[allow(clippy::too_many_arguments)]
    pub fn build_apply_script(
        pid: u32,
        install: &str,
        payload: &str,
        stage: &str,
        zip: &str,
        log: &str,
        marker: &str,
        version: &str,
    ) -> String {
        let mut script = format!("$ErrorActionPreference = 'Stop'\r\n$targetPid = {pid}\r\n");
        for (key, value) in [
            ("installDir", install),
            ("payloadDir", payload),
            ("stageRoot", stage),
            ("zipPath", zip),
            ("logPath", log),
            ("markerPath", marker),
            ("newVersion", version),
        ] {
            let value = value.replace(['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'], "''");
            script.push_str(&format!("${key} = '{value}'\r\n"));
        }
        script.push_str(r#"
$success = $false
$markerWritten = $false
foreach ($p in @($installDir,$payloadDir,$stageRoot)) {
    if ($p -notmatch '^[a-zA-Z]:\\' -or !(Test-Path -LiteralPath $p -PathType Container)) { throw 'Invalid directory' }
    if ((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unsafe directory' }
}
$installDir = [IO.Path]::GetFullPath($installDir).TrimEnd('\')
$payloadDir = [IO.Path]::GetFullPath($payloadDir).TrimEnd('\')
$stageRoot = [IO.Path]::GetFullPath($stageRoot).TrimEnd('\')
if ($stageRoot.Length -le 3 -or $installDir.Length -le 3 -or
    !($payloadDir+'\').StartsWith($stageRoot+'\',[StringComparison]::OrdinalIgnoreCase) -or
    ($installDir+'\').StartsWith($stageRoot+'\',[StringComparison]::OrdinalIgnoreCase)) { throw 'Unsafe stage' }
$backupDir = Join-Path $stageRoot ('__backup_' + [guid]::NewGuid().ToString('N'))
if (Test-Path -LiteralPath (Join-Path $payloadDir 'Lite2alls.exe')) { throw 'Wrong release' }
foreach ($name in @('Lite2allsRust.exe','WebView2Loader.dll','web\index.html','web\peek.html','web\search.html')) {
    $file = Get-Item -LiteralPath (Join-Path $payloadDir $name)
    if ($file.PSIsContainer -or !$file.Length) { throw 'Invalid release' }
}
foreach ($base in @($payloadDir,$installDir)) {
    foreach ($part in @('web','WebView2Loader.dll','Lite2allsRust.exe')) {
        $p = Join-Path $base $part
        if ((Test-Path -LiteralPath $p) -and ((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Unsafe release path'
        }
    }
}
$dlls = @('WebView2Loader.dll')
function Write-UpdateLog($msg) {
  try {
    $logDir = Split-Path -Parent $logPath
    if (-not (Test-Path -LiteralPath $logDir)) { New-Item -ItemType Directory -Path $logDir -Force | Out-Null }
    $line = (Get-Date -Format 'yyyy-MM-dd HH:mm:ss') + ' [Updater] ' + $msg
    Add-Content -LiteralPath $logPath -Value $line -Encoding UTF8
  } catch {}
}
$deadline = (Get-Date).AddSeconds(20)
while ((Get-Date) -lt $deadline) {
  $proc = Get-Process -Id $targetPid -ErrorAction SilentlyContinue
  if (-not $proc) { break }
  Start-Sleep -Milliseconds 200
}
if (Get-Process -Id $targetPid -ErrorAction SilentlyContinue) { throw "Application busy" }
Start-Sleep -Milliseconds 600
$backedUp = $false
try {
  if (Test-Path -LiteralPath $backupDir) { throw "Backup already exists" }
  New-Item -ItemType Directory -Path $backupDir -Force | Out-Null
  $oldExe = Join-Path $installDir 'Lite2allsRust.exe'
  if (Test-Path -LiteralPath $oldExe) { Copy-Item -LiteralPath $oldExe -Destination (Join-Path $backupDir 'Lite2allsRust.exe') -Force }
  foreach ($d in $dlls) {
    $src = Join-Path $installDir $d
    if (Test-Path -LiteralPath $src) { Copy-Item -LiteralPath $src -Destination (Join-Path $backupDir $d) -Force }
  }
  $oldWeb = Join-Path $installDir 'web'
  if (Test-Path -LiteralPath $oldWeb) { Copy-Item -LiteralPath $oldWeb -Destination (Join-Path $backupDir 'web') -Recurse -Force }
  $backedUp = $true
  $copied = $false
  $lastErr = $null
  for ($attempt = 1; $attempt -le 12; $attempt++) {
    try {
      Copy-Item -LiteralPath (Join-Path $payloadDir 'Lite2allsRust.exe') -Destination $oldExe -Force
      foreach ($d in $dlls) {
        Copy-Item -LiteralPath (Join-Path $payloadDir $d) -Destination (Join-Path $installDir $d) -Force
      }
      $newWeb = Join-Path $payloadDir 'web'
      if (Test-Path -LiteralPath $oldWeb) { Remove-Item -LiteralPath $oldWeb -Recurse -Force }
      Copy-Item -LiteralPath $newWeb -Destination $oldWeb -Recurse -Force
      $copied = $true
      break
    } catch {
      $lastErr = $_
      Start-Sleep -Milliseconds 400
    }
  }
  if (-not $copied) { throw $lastErr }
  $markerDir = Split-Path -Parent $markerPath
  if (-not (Test-Path -LiteralPath $markerDir)) { New-Item -ItemType Directory -Path $markerDir -Force | Out-Null }
  Set-Content -LiteralPath $markerPath -Value $newVersion -Encoding UTF8 -NoNewline
  $markerWritten = $true
  Start-Process -FilePath $oldExe -ArgumentList '--show' -WorkingDirectory $installDir
  $success = $true
  Write-UpdateLog ('Updated successfully to v' + $newVersion)
} catch {
  Write-UpdateLog ('Update failed: ' + $_.Exception.Message)
  if ($markerWritten) { Remove-Item -LiteralPath $markerPath -Force -ErrorAction SilentlyContinue }
  if ($backedUp) {
    try {
      $bExe = Join-Path $backupDir 'Lite2allsRust.exe'
      if (Test-Path -LiteralPath $bExe) { Copy-Item -LiteralPath $bExe -Destination (Join-Path $installDir 'Lite2allsRust.exe') -Force }
      foreach ($d in $dlls) {
        $bDll = Join-Path $backupDir $d
        if (Test-Path -LiteralPath $bDll) { Copy-Item -LiteralPath $bDll -Destination (Join-Path $installDir $d) -Force }
      }
      $bWeb = Join-Path $backupDir 'web'
      $iWeb = Join-Path $installDir 'web'
      if (Test-Path -LiteralPath $bWeb) {
        if (Test-Path -LiteralPath $iWeb) { Remove-Item -LiteralPath $iWeb -Recurse -Force }
        Copy-Item -LiteralPath $bWeb -Destination $iWeb -Recurse -Force
      }
    } catch { Write-UpdateLog ('Rollback failed: ' + $_.Exception.Message) }
  }
  $fallbackExe = Join-Path $installDir 'Lite2allsRust.exe'
  if (Test-Path -LiteralPath $fallbackExe) { Start-Process -FilePath $fallbackExe -ArgumentList '--show' -WorkingDirectory $installDir }
  throw
} finally {
  if ($success) { Remove-Item -LiteralPath $backupDir -Recurse -Force -ErrorAction SilentlyContinue }
  try { if ($success -and [IO.Path]::GetExtension($zipPath) -eq '.zip' -and (Test-Path -LiteralPath $zipPath)) { Remove-Item -LiteralPath $zipPath -Force } } catch {}
  try { if ($PSCommandPath -and (Test-Path -LiteralPath $PSCommandPath)) { Remove-Item -LiteralPath $PSCommandPath -Force } } catch {}
}"#);
        script
    }
}
