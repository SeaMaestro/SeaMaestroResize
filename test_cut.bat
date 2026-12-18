@echo off
rem Unit tests need the same compile-time paths as the release build: build_release.bat sets them
rem inside its own cmd process, so `cargo test --features bg` from a plain shell cannot see them.
setlocal
set "SEAMAESTRO_CUT_MODEL=%~dp0models\BEN2_Base.onnx"
if /i "%~x1"==".onnx" set "SEAMAESTRO_CUT_MODEL=%~f1"
cd /d "%~dp0"
python -I .github\scripts\ben2_fp32norm.py "%SEAMAESTRO_CUT_MODEL%" --verify-local
if errorlevel 1 exit /b 1
if not defined SEAMAESTRO_ORT_DLL        set SEAMAESTRO_ORT_DLL=%~dp0runtime\onnxruntime.dll
if not defined SEAMAESTRO_DML_DLL        set SEAMAESTRO_DML_DLL=%~dp0runtime\DirectML.dll
if not defined SEAMAESTRO_ORT_SHARED_DLL set SEAMAESTRO_ORT_SHARED_DLL=%~dp0runtime\onnxruntime_providers_shared.dll
if /i "%~x1"==".onnx" goto custom
cargo test --locked --features bg %*
exit /b %errorlevel%
:custom
shift
cargo test --locked --features bg %1 %2 %3 %4 %5 %6 %7 %8 %9
exit /b %errorlevel%
