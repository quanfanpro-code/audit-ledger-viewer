import { output, connect } from './桌面环境.js'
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

  p.setDefaultTimeout(30000)
  await nav('序时账')
  await grid(2500000)
  const pos = await p.locator('[data-row="0"] [data-field="dr"]').boundingBox()
  const rect = await p.locator('.grid').boundingBox()
  await p.mouse.move(pos.x + 20, pos.y + 9)
  await p.mouse.down()
  await p.mouse.move(pos.x + 20, rect.y + rect.height + 7, { steps: 8 })
  await wait(1250)
  await p.mouse.up()
  await p.evaluate(() => {
    navigator.clipboard.write = async (items) => {
      window.sample = await (await items[0].getType('text/plain')).text()
    }
  })
  await p.keyboard.press('Control+c')
  await p.waitForFunction(() => window.sample)
  const values = (await p.evaluate(() => window.sample)).split('\r\n')
  assert.ok(values.length > 35)
  values.forEach((x, i) => assert.equal(+x, i % 2 ? 0 : 1 + i / 2))
  console.log('250万行跨屏拖选、Ctrl+C 逐行比对', values.length)
  const start = performance.now()
  await nav('财务分析')
  await nav('报表结构分析')
  // 默认页是资产结构，营业收入在损益结构中。
  await p.getByLabel('结构类别', { exact: true }).selectOption('损益结构')
  await row('营业收入').waitFor()
  console.log('250 万行首次财务分析毫秒', performance.now() - start)
  const times = []
  for (let i = 0; i < 5; i++) {
    const t = performance.now()
    await btn('刷新').click()
    await p.locator('.finance .feedback').waitFor({ state: 'hidden' })
    await row('营业收入').waitFor()
    times.push(performance.now() - t)
  }
  console.log(
    '五轮毫秒',
    times,
    '中位数',
    times.slice().sort((a, b) => a - b)[2],
  )
  const h = await p.locator('.finance thead').innerText()
  for (let y = 2022; y <= 2026; y++) assert.ok(h.includes(y + '01'))
  assert.deepEqual(errors, [])
  console.log('未观察到外网请求或页面异常')
} catch (e) {
  console.error((await p?.locator('body').innerText())?.slice(-1300), errors)
  throw e
} finally {
  await browser?.close()
  if (app.exitCode === null) app.kill()
}
