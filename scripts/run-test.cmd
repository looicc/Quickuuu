@echo off
rem Quickuuu 单元测试脚本
rem 用法：双击或在仓库根目录执行 scripts\run-test.cmd
setlocal
pushd "%~dp0.."
if not exist "logs\test" mkdir "logs\test"
pushd "src-tauri"
cargo test > "..\logs\test\test.log" 2>&1
set "CODE=%errorlevel%"
popd
echo EXIT=%CODE% >> "logs\test\test.log"
echo [run-test] EXIT=%CODE%  日志：logs\test\test.log
popd
exit /b %CODE%