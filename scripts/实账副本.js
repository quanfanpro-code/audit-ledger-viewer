import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { join, resolve } from 'node:path'
import { copyFileSync, readFileSync, chmodSync, constants } from 'node:fs'
import { createHash } from 'node:crypto'
import assert from 'node:assert/strict'

const [balance, journal] = [
  process.env.REAL_BALANCE_XLSX?.trim(),
  process.env.REAL_JOURNAL_XLSX?.trim(),
]
const onlySynthetic = ['--synthetic', '--batch', '--cases'].some((flag) =>
  process.argv.includes(flag),
)
if (!onlySynthetic && Boolean(balance) !== Boolean(journal))
  throw Error('实账验收需同时提供 REAL_BALANCE_XLSX 和 REAL_JOURNAL_XLSX')
export const runs =
  !onlySynthetic && balance && journal ? [false, true] : [false]
export const executable = resolve(
  process.argv.slice(2).find((x) => !x.startsWith('--')) ||
    'src-tauri/target/debug/audit-ledger-viewer.exe',
)

const hashes = []
function sha(path) {
  return createHash('sha256').update(readFileSync(path)).digest('hex')
}
export function verifyCopies() {
  for (const { path, label, hash } of hashes) {
    assert.equal(sha(path), hash, label + ' 校验失败')
    console.log('实账 SHA-256 不变', label, hash)
  }
}

// 只向本次启动的 Tauri 进程传入临时目录中的只读副本。
export async function importReal(call, dir, pid) {
  const files = [balance, journal].map((original, i) => {
    const label = i ? '序时账' : '科目余额表'
    const file = '2026年_实账_' + label + '.xlsx'
    const path = join(dir, file)
    try {
      const hash = sha(original)
      copyFileSync(original, path, constants.COPYFILE_EXCL)
      chmodSync(path, 0o444)
      hashes.push(
        { path: original, label: label + '原件', hash },
        { path, label: label + '副本', hash },
      )
      assert.equal(sha(path), hash)
    } catch {
      throw Error('实账' + label + '读取或副本校验失败，请检查文件路径和权限')
    }
    return { file, path, original }
  })
  const cards = await pickFiles(call, files, pid)
  const trial = await call('preview', { cards, review: true })
  if (trial.error) throw Error(trial.error)
  console.log(
    '实账导入',
    cards.map((c) => [c.kind, c.period]),
  )
  await call('commit', { key: '补新', defer: true, auto: false })
  files.forEach(({ path, original }) =>
    assert.ok(readFileSync(path).equals(readFileSync(original))),
  )
}
export async function pickFiles(call, files, pid) {
  const picker = call('pick')
  picker.catch(() => {})
  const ps = `$ErrorActionPreference='Stop'
$OutputEncoding = [Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public class NativePicker {
[DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h,int m,int w,string s);
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,int m,int w,int l);
}
'@
$root=[Windows.Automation.AutomationElement]::RootElement
$c=New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ProcessIdProperty, [int]${pid})
for($i=0;$i -lt 80;$i++){
 foreach($w in $root.FindAll('Children',$c)){
 if($w.Current.Name -like '选择要导入的客户账簿*'){
 $edit=$w.FindFirst('Descendants',(New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty,'1148')))
 if(!$edit){continue}
 $edit=$edit.FindFirst('Descendants',(New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ClassNameProperty,'Edit')))
 if(!$edit){continue}
 $h=[IntPtr]$edit.Current.NativeWindowHandle
 if($h -eq [IntPtr]::Zero){continue}
 Start-Sleep -Milliseconds 450
 $value='${files.map((x) => '"' + x.path.replaceAll("'", "''") + '"').join(' ')}'
 if([NativePicker]::SendMessage($h,12,0,$value) -eq [IntPtr]::Zero){throw '未写入副本路径'}
 [NativePicker]::PostMessage([IntPtr]$w.Current.NativeWindowHandle,273,1,0)
 exit 0
 }
 }
 Start-Sleep -Milliseconds 150
}
throw '未找到文件选择框'`
  await promisify(execFile)(
    join(
      process.env.SystemRoot,
      'System32/WindowsPowerShell/v1.0/powershell.exe',
    ),
    [
      '-NoProfile',
      '-EncodedCommand',
      Buffer.from(ps, 'utf16le').toString('base64'),
    ],
    { windowsHide: true, timeout: 25000 },
  ).catch((e) => {
    throw Error(e.stderr || '选择文件超时')
  })
  const cards = await picker
  assert.deepEqual(
    cards.map((c) => c.file).sort(),
    files.map((f) => f.file).sort(),
  )
  return cards
}
