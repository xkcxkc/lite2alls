@echo off
setlocal
cd /d "%~dp0"
set "CSC=%WINDIR%\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
if not exist "%CSC%" set "CSC=%WINDIR%\Microsoft.NET\Framework\v4.0.30319\csc.exe"
set "TESTEXE=%TEMP%\RightInkTests-%RANDOM%-%RANDOM%.exe"
"%CSC%" /nologo /optimize+ /target:exe /out:"%TESTEXE%" PausePolicy.cs tests\PolicyTests.cs || exit /b 1
"%TESTEXE%"
set "RESULT=%ERRORLEVEL%"
del /q "%TESTEXE%"
if not "%RESULT%"=="0" exit /b %RESULT%
"%CSC%" /nologo /nowarn:0649 /optimize+ /target:winexe /out:RightInk.exe /r:System.Web.Extensions.dll /r:Microsoft.CSharp.dll RightInk.cs Input.cs PausePolicy.cs Exclusions.cs || exit /b 1
start /wait "" RightInk.exe --test
exit /b %errorlevel%
