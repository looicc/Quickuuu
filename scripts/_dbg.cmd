@echo off
rem Quickuuu debug 构建脚本
rem 用法：双击或在仓库根目录执行脚本
setlocal
pushd "%~dp0.."
if not exist "logs\build" mkdir "logs\build"
pushd "src-tauri"
cargo build > "..\logs\build\debug.log" 2>&1
set "CODE=%errorlevel%"
popd
echo EXIT=%CODE% >> "logs\build\debug.log"
echo [debug] EXIT=%CODE%  日志：logs\build\debug.log
popd
exit /b %CODE%