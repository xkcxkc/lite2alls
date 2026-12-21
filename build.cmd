@echo off
cd /d "%~dp0"
"%WINDIR%\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /nowarn:0649 /optimize+ /target:winexe /out:RightInk.exe /r:System.Web.Extensions.dll RightInk.cs || exit /b 1
start /wait "" RightInk.exe --test
exit /b %errorlevel%
