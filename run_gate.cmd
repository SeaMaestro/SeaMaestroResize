@echo off
setlocal
cd /d "%~dp0" || exit /b 1
if "%~1"=="quick" goto regression
if "%~1"=="full" goto regression
echo Usage: run_gate.cmd quick^|full --bin-dir DIR --report FILE [--data DIR] [options] 1>&2
echo See run_gate.cmd quick --help for all options. 1>&2
exit /b 1

:regression
python -I -B "%~dp0bench\regression.py" %*
exit /b %errorlevel%
