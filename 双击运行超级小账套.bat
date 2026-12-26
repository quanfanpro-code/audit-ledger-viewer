@echo off
setlocal
chcp 65001 >nul
cd /d "%~dp0"
title 超级小账套 - 源码启动

powershell.exe -NoProfile -ExecutionPolicy Bypass -Command ^
    "$OutputEncoding = [Console]::OutputEncoding = [Text.Encoding]::UTF8;" ^
    "Write-Host '正在从最新源码启动《超级小账套》。';" ^
    "Write-Host '首次启动会自动编译，可能需要 1 至 2 分钟，请耐心等待。';" ^
    "Write-Host '软件窗口打开后，请保持这个黑色窗口开启。用完直接关闭软件窗口即可。';" ^
    "$ErrorActionPreference = 'Stop';" ^
    "if (-not (Test-Path -LiteralPath 'node_modules' -PathType Container)) {" ^
    "    Write-Host '缺少运行所需的文件，请先在源码根目录运行 npm install。'; exit 1" ^
    "};" ^
    "if ((Test-Path -LiteralPath 'node_modules\.msvc' -PathType Container) -and (Test-Path -LiteralPath 'scripts\本机构建环境.ps1' -PathType Leaf)) {" ^
    "    . .\scripts\本机构建环境.ps1;" ^
    "    Write-Host '已加载本机构建环境。'" ^
    "} else {" ^
    "    foreach ($tool in 'npm', 'cargo') {" ^
    "        if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {" ^
    "            Write-Host ('找不到 ' + $tool + '，请先装好编译工具，再重新打开。'); exit 1" ^
    "        }" ^
    "    }" ^
    "};" ^
    "$env:CARGO_TARGET_DIR = Join-Path $PWD 'node_modules\.cache\tauri';" ^
    "npm run tauri dev; exit $LASTEXITCODE"

set "code=%errorlevel%"
if not "%code%"=="0" (
    echo.
    echo 启动失败，请查看上面的报错信息。
    pause
)
exit /b %code%
