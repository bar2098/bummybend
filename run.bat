@echo off
rem Start bummybend on Windows inside the project's venv (Python 3.12, created on first run via uv).
setlocal
cd /d "%~dp0"
set "UV="
for /f "delims=" %%i in ('where uv 2^>nul') do if not defined UV set "UV=%%i"
if not defined UV (
  if not exist ".tools\Scripts\uv.exe" (
    py -3 -m venv .tools 2>nul || python -m venv .tools
    ".tools\Scripts\python" -m pip install -q --disable-pip-version-check --upgrade pip uv
  )
  set "UV=.tools\Scripts\uv.exe"
)
".venv\Scripts\python" -c "import sys; sys.exit(sys.version_info[:2] != (3, 12))" 2>nul
if errorlevel 1 (
  if exist .venv rmdir /s /q .venv
  "%UV%" venv -q --python 3.12 .venv || exit /b 1
)
"%UV%" pip install -q --python .venv\Scripts\python.exe -r requirements.txt || exit /b 1
".venv\Scripts\python" -m bummybend %*
