@echo off
rem SDK-free build. Options are passed through to build.ps1, e.g.  build.cmd -Configuration Debug
rem -ExecutionPolicy Bypass applies to this process only, so a Restricted user policy does not block the script.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0build.ps1" %*
exit /b %ERRORLEVEL%
