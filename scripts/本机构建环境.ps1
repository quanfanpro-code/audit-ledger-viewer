$OutputEncoding = [Console]::OutputEncoding = [Text.Encoding]::UTF8
# 仅为当前 PowerShell 会话启用项目里的编译工具。已安装完整生成工具的电脑可直接用 Cargo。
$root = Split-Path $PSScriptRoot -Parent
$tools = Join-Path $root 'node_modules\.msvc'
$vc = Join-Path $tools 'Contents\VC\Tools\MSVC\14.44.35207'
$sdk = Join-Path $tools 'sdk\Windows Kits\10'
$version = '10.0.22621.0'
$node = 'C:\Program Files\nodejs'
$cargo = "$HOME\.cargo\bin"
$linker = "$HOME\.rustup\toolchains\1.95.0-x86_64-pc-windows-msvc\lib\rustlib\x86_64-pc-windows-msvc\bin\rust-lld.exe"
foreach ($tool in @("$vc\bin\Hostx64\x64\cl.exe","$sdk\bin\$version\x64\rc.exe","$node\node.exe","$cargo\cargo.exe",$linker)){
    if (!(Test-Path -LiteralPath $tool)) { throw "找不到构建工具 $tool" }
}
$env:PATH = "$vc\bin\Hostx64\x64;$sdk\bin\$version\x64;$node;$cargo;$env:PATH"
$env:INCLUDE = "$vc\include;$sdk\Include\$version\ucrt;$sdk\Include\$version\um;$sdk\Include\$version\shared;$sdk\Include\$version\winrt"
$env:LIB = "$vc\lib\x64;$sdk\Lib\$version\um\x64;$sdk\Lib\$version\ucrt\x64"
$env:RC = "$sdk\bin\$version\x64\rc.exe"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $linker
$env:CARGO_BUILD_JOBS = 10
$env:TMP = $env:TEMP = "$tools\tmp"
New-Item -ItemType Directory -Force $env:TMP | Out-Null
