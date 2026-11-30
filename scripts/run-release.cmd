@echo off
rem Quickuuu release 构建脚本
rem 用法：双击或在仓库根目录执行 scripts\run-release.cmd
rem 若 Rust 工具链未加入系统 PATH，请先设置 CARGO_HOME / RUSTUP_HOME 环境变量
setlocal
pushd "%~dp0.."
if not exist "logs\build" mkdir "logs\build"
pushd "src-tauri"
cargo build --release > "..\logs\build\release.log" 2>&1
set "CODE=%errorlevel%"
popd
echo EXIT=%CODE% >> "logs\build\release.log"
echo [run-release] EXIT=%CODE%  日志：logs\build\release.log
popd
exit /b %CODE%