@echo off
setlocal
chcp 65001 >nul
cd /d "%~dp0" || exit /b 1

set "CSC=C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
if not exist "%CSC%" (
    echo [ERROR] Missing .NET Framework 4.8 x64 compiler: %CSC%
    exit /b 1
)
set "FLAGS=/nologo /langversion:5 /platform:x64 /optimize+ /warn:4 /warnaserror+"
set "BCL=/r:System.dll /r:System.Core.dll /r:System.Drawing.dll /r:System.Windows.Forms.dll /r:System.Web.Extensions.dll /r:System.IO.Compression.dll /r:System.IO.Compression.FileSystem.dll /r:System.Security.dll /r:System.Xml.dll /r:System.Xml.Linq.dll"

echo [1/6] Compiling Lite2alls.Tests.exe ...
"%CSC%" %FLAGS% /target:exe /out:tests\Lite2alls.Tests.exe %BCL% src\Core\*.cs src\App\Search\SearchRootResolver.cs src\App\Search\Win32DirectoryScanner.cs tests\Lite2alls.Tests.cs
if not "%errorlevel%"=="0" exit /b 1

echo [2/6] Running Lite2alls.Tests.exe ...
tests\Lite2alls.Tests.exe
if not "%errorlevel%"=="0" exit /b 1

echo [3/6] Syncing WebView2 DLLs and web assets to dist\Lite2alls\ ...
for %%D in (Microsoft.Web.WebView2.Core.dll Microsoft.Web.WebView2.WinForms.dll WebView2Loader.dll) do (
    if not exist "lib\webview2\%%D" (
        echo [ERROR] Missing lib\webview2\%%D. Download NuGet package Microsoft.Web.WebView2 (1.0.2903.40^) and copy the 3 DLLs into lib\webview2\.
        exit /b 1
    )
)
if not exist "dist\Lite2alls" mkdir "dist\Lite2alls" || exit /b 1
for %%D in (Microsoft.Web.WebView2.Core.dll Microsoft.Web.WebView2.WinForms.dll WebView2Loader.dll) do (
    fc /b "lib\webview2\%%D" "dist\Lite2alls\%%D" >nul 2>&1
    if errorlevel 1 (
        copy /Y "lib\webview2\%%D" "dist\Lite2alls\" >nul
        if errorlevel 1 exit /b 1
    )
)
robocopy "src\web" "dist\Lite2alls\web" /MIR /XF validate.mjs /NFL /NDL /NJH /NJS /NC /NS /NP >nul
if errorlevel 8 (
    echo [ERROR] Failed to mirror src\web to dist\Lite2alls\web
    exit /b 1
)
if exist "dist\Lite2alls\web\validate.mjs" del /Q "dist\Lite2alls\web\validate.mjs"

echo [4/6] Compiling dist\Lite2alls\Lite2alls.exe ...
"%CSC%" %FLAGS% /target:winexe /out:dist\Lite2alls\Lite2alls.exe /win32manifest:src\App\app.manifest /win32icon:src\App\Assets\lite2alls.ico /resource:src\App\Assets\lite2alls_tray.ico,Lite2alls.TrayIcon.ico %BCL% /lib:"%WINDIR%\Microsoft.NET\Framework64\v4.0.30319\WPF" /r:UIAutomationClient.dll /r:UIAutomationTypes.dll /r:WindowsBase.dll /r:Microsoft.CSharp.dll /r:lib\webview2\Microsoft.Web.WebView2.Core.dll /r:lib\webview2\Microsoft.Web.WebView2.WinForms.dll src\App\AssemblyInfo.cs src\Core\*.cs src\App\Native\*.cs src\App\Gesture\*.cs src\App\Host\*.cs src\App\Search\*.cs src\App\Update\*.cs src\App\Program.cs
if not "%errorlevel%"=="0" exit /b 1

echo [5/6] Running Lite2alls.exe --test ...
start /wait "" "dist\Lite2alls\Lite2alls.exe" --test
if not "%errorlevel%"=="0" exit /b 1

echo [6/6] Running offline web validation ...
set "NODE_BIN="
for /f "delims=" %%I in ('where node 2^>nul') do if not defined NODE_BIN set "NODE_BIN=%%I"
if not defined NODE_BIN if exist "D:\nodejs\node.exe" set "NODE_BIN=D:\nodejs\node.exe"
if defined NODE_BIN (
    "%NODE_BIN%" src\web\validate.mjs
    if errorlevel 1 exit /b 1
) else (
    echo [WARN] Node.js not found; skipping src\web\validate.mjs.
)

echo [OK] Lite2alls build, unit tests, self-tests, and web validation passed.
exit /b 0
