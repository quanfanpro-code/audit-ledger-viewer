param([string]$Directory)
$OutputEncoding = [Console]::OutputEncoding = [Text.Encoding]::UTF8
$python="$HOME\AppData\Local\Programs\Python\Python314\python.exe"
if(!(Test-Path -LiteralPath $python)){throw '请核对本机 Python 3.14 安装位置'}
& $python -X utf8 -u "$PSScriptRoot\阶段3重算.py" $Directory
if($LASTEXITCODE){throw 'Excel 重算未通过'}
