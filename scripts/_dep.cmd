@echo off
rem 添加 Rust 依赖的辅助脚本（按需修改参数使用）
rem 用法：scripts\_dep.cmd <cargo add 参数>
setlocal
if "%~1"=="" (
  echo 用法：scripts\_dep.cmd ^<cargo add 参数^>，例如 scripts\_dep.cmd pinyin --features plain
  exit /b 1
)
pushd "%~dp0.."
if not exist "logs\build" mkdir "logs\build"
pushd "src-tauri"
cargo add %* > "..\logs\build\add-dep.log" 2>&1
set "CODE=%errorlevel%"
popd
echo EXIT=%CODE% >> "logs\build\add-dep.log"
echo [add-dep] EXIT=%CODE%  日志：logs\build\add-dep.log
popd
exit /b %CODE%