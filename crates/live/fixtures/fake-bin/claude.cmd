@rem A stand-in for Claude Code on Windows, for the `agent` live test: what
@rem npm puts on PATH is a .cmd too. The turn itself is fake-claude.ps1.
@powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0fake-claude.ps1" %*
@exit /b %ERRORLEVEL%
