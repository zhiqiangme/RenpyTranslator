@echo off
pwsh.exe -NoProfile -File "%~dp0Build-FullTranslations.ps1" %*
if errorlevel 1 (
    pause
    exit /b 1
)
timeout /t 3 /nobreak >nul 2>&1
exit /b 0
