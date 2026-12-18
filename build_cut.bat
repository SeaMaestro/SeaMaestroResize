@echo off
setlocal
set "SEAMAESTRO_CUT_MODEL=%~dp0models\BEN2_Base.onnx"
if not "%~1"=="" set "SEAMAESTRO_CUT_MODEL=%~f1"
call "%~dp0build_release.bat"
exit /b %errorlevel%
