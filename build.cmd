@echo off
setlocal
cd /d "%~dp0"
if exist "D:\anaconda3\python.exe" (
  "D:\anaconda3\python.exe" "build.py" %*
) else (
  python "build.py" %*
)
set "code=%errorlevel%"
exit /b %code%
