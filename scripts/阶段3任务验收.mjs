import { output, connect } from './桌面环境.js'
import { spawnSync } from 'node:child_process'
import { existsSync, statSync, readdirSync } from 'node:fs'
const dialog =
  "import sys,time,win32gui as w,win32process as proc,win32con as con,os\npid=int(sys.argv[1])\nassert not os.path.exists(sys.argv[2])\nfor _ in range(100):\n wins=[]\n w.EnumWindows(lambda h,_:wins.append(h) if proc.GetWindowThreadProcessId(h)[1]==pid and w.GetClassName(h)=='#32770' and w.IsWindowVisible(h) else None,None)\n for h in wins:\n  kids=[]\n  w.EnumChildWindows(h,lambda c,_:kids.append(c) if w.GetClassName(c)=='Edit' and w.IsWindowVisible(c) else None,None)\n  for c in kids:\n   if '查账结果' in w.GetWindowText(c) or w.GetDlgCtrlID(c)==1001:\n    w.SendMessage(c,con.WM_SETTEXT,0,sys.argv[2])\n    w.PostMessage(h,con.WM_COMMAND,1,w.GetDlgItem(h,1))\n    sys.exit(0)\n time.sleep(.1)\nraise Exception('未找到验收程序的保存对话框')"
import { chromium } from 'playwright-core'
import { spawn } from 'node:child_process'
import { createServer } from 'node:net'
import { setTimeout as wait } from 'node:timers/promises'
import { resolve } from 'node:path'
import { writeFileSync, copyFileSync, constants } from 'node:fs'
import assert from 'node:assert/strict'
const server = createServer()
await new Promise((ok) => server.listen(0, '127.0.0.1', ok))
const port = server.address().port
await new Promise((ok) => server.close(ok))
const book = resolve(output, '阶段3桌面-' + Date.now() + '.auditbook')
copyFileSync(resolve(process.argv[2]), book, constants.COPYFILE_EXCL)
const exe = resolve(
  process.argv[3] || 'src-tauri/target/debug/audit-ledger-viewer.exe',
)
const app = spawn(exe, [book], {
  windowsHide: true,
  env: {
    ...process.env,
    WEBVIEW2_USER_DATA_FOLDER: book + '.WebView',
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=' + port,
  },
})
let browser, p
const errors = []
try {
  const url = 'http://127.0.0.1:' + port
  for (let i = 0; i < 120; i++) {
    try {
      if ((await fetch(url + '/json/version')).ok) break
    } catch {}
    await wait(100)
  }
  browser = await connect(chromium, url)
  const ctx = browser.contexts()[0]
  p = ctx.pages()[0] ?? (await ctx.waitForEvent('page'))
  p.setDefaultTimeout(12000)
  p.on('pageerror', (e) => errors.push(String(e)))
  p.on('request', (r) => {
    if (
      /^https?:/.test(r.url()) &&
      !r.url().includes('tauri.localhost') &&
      !r.url().includes('ipc.localhost')
    )
      errors.push(r.url())
  })
  const btn = (s) => p.getByRole('button', { name: s, exact: true }).first()
  const nav = (s) =>
    p.locator('nav').getByRole('button', { name: s, exact: true }).click()
  const row = (s) =>
    p.locator('.stage:visible tbody tr').filter({ hasText: s }).first()
  const grid = (n) => p.locator('.grid[aria-rowcount="' + n + '"]').waitFor()

  await p
    .locator('nav')
    .getByRole('button', { name: '财务分析', exact: true })
    .waitFor()
  await ctx.setOffline(true)

  p.setDefaultTimeout(90000)
  await nav('序时账')
  await grid(2500000)
  await p
    .locator('select:visible')
    .filter({ hasText: '全部筛选结果' })
    .selectOption({ label: '全部筛选结果' })
  const progress = async (re) => {
    const el = p.locator('.status:visible').filter({ hasText: re }).first()
    await el.waitFor()
    console.log(await el.innerText())
  }
  await btn('复制').click()
  await progress(/复制 [1-9]/)
  await btn('取消任务').click()
  await p
    .getByText(/已取消复制/)
    .first()
    .waitFor()
  // 记录真实命令的最终返回，页面卸载后仍能等待后台写出线程。
  await p.evaluate(() => {
    window.exportsDone = []
    window.addEventListener('ledger-export-end', (e) =>
      window.exportsDone.push(e.detail),
    )
  })
  const stopped = async (index, path, before) => {
    await p.waitForFunction((i) => window.exportsDone.length > i, index)
    const result = await p.evaluate((i) => window.exportsDone[i], index)
    console.log('导出终止结果', index, result)
    assert.match(result?.error ?? '', /取消导出|导出已取消/)
    assert.ok(!existsSync(path))
    assert.deepEqual(
      readdirSync(output).filter((x) => !before.includes(x)),
      [],
    )
    console.log('后台已终止', result.error, '新增文件 0')
  }
  const save = async (what, csv = false) => {
    const name = book + '.' + what + (csv ? '.csv' : '.xlsx')
    await btn('导出 XLSX').click()
    await btn(csv ? '轻量 CSV' : '继续 XLSX').click()
    const r = spawnSync(
      resolve(process.env.LOCALAPPDATA, 'Programs/Python/Python314/python.exe'),
      ['-X', 'utf8', '-c', dialog, String(app.pid), name],
      { windowsHide: true, encoding: 'utf8', timeout: 15000 },
    )
    assert.equal(r.status, 0, r.stderr)
    await progress(/导出已处理 [1-9]/)
    return name
  }
  const cancelled = await save('取消')
  await nav('科目余额表')
  await nav('序时账')
  await progress(/导出已处理 [1-9]/)
  await btn('取消任务').click()
  await p
    .getByText(/已取消导出/)
    .first()
    .waitFor()
  assert.ok(!existsSync(cancelled))
  console.log('取消后无完成文件，切换科目余额表通过')
  await nav('序时账')
  await grid(2500000)
  const normal = await save('完整', true)
  await nav('科目余额表')
  await nav('序时账')
  await p
    .locator('.status:visible')
    .getByText(/已导出 2500000 行/)
    .waitFor()
  assert.ok(existsSync(normal))
  console.log('切换后导出完成', normal, statSync(normal).size)
  await nav('序时账')
  await grid(2500000)
  const beforeReload = readdirSync(output)
  const reload = await save('重导')
  await btn('账套菜单').click()
  await btn('导入结构映射').click()
  await p.locator('.dialog input[type=checkbox]').first().check()
  await btn('重导所选 1 张原表').click()
  await btn('更新重叠月份并补新').click()
  await btn('开始查账').click()
  await nav('序时账')
  await grid(2500000)
  await stopped(2, reload, beforeReload)
  console.log('导出中重导后 250 万行可查，无旧导出文件')
  assert.ok(
    !(await p.getByText('结果已更新，请重试', { exact: false }).count()),
  )
  const beforeClose = readdirSync(output)
  const close = await save('关闭')
  await btn('账套菜单').click()
  await btn('关闭账套').click()
  await btn('打开账套').waitFor()
  await stopped(3, close, beforeClose)
  console.log('关闭账套，未产生文件', book)
  assert.deepEqual(errors, [])
  console.log('未观察到外网请求或页面异常')
} catch (e) {
  console.error((await p?.locator('body').innerText())?.slice(-1300), errors)
  throw e
} finally {
  await browser?.close()
  if (app.exitCode === null) app.kill()
}
