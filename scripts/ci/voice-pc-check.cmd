@echo off
chcp 65001 >nul
title unim-voice PC check
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0voice-pc-check.ps1"
echo.
echo Done. Press any key to close this window.
pause >nul
