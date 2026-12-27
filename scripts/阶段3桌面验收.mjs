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
  assert.equal(await p.locator('nav').getByText('杜邦分析').count(), 0)
  await nav('财务分析')
  await nav('报表结构分析')
  await nav('财务分析')
  const kinds = p.getByLabel('分析类别')
  assert.equal(await kinds.locator('option').count(), 10)
  assert.equal(await p.locator('nav').getByText('杜邦分析').count(), 0)
  const change = async (s) => {
    await kinds.selectOption({ label: s })
    await p.locator('.finance .sheet').waitFor()
  }
  await row('存货').waitFor()
  await p.getByText('选择分母', { exact: true }).click()
  await p.getByLabel('流动资产合计', { exact: true }).check()
  await p.getByLabel('资产合计', { exact: true }).check()
  await row('存货').getByText('12.00%', { exact: true }).first().waitFor()
  await row('存货').getByText('20.00%', { exact: true }).first().waitFor()
  console.log('五年多分母通过')
  await change('收入成本分析')
  await p.bringToFront()
  await p.evaluate(() => {
    const write = navigator.clipboard.write.bind(navigator.clipboard)
    navigator.clipboard.write = async (items) => {
      const text = await (await items[0].getType('text/plain')).text()
      await write(items)
      window.copied = text
    }
  })
  await p.keyboard.press('Control+c')
  await p.waitForFunction(() => window.copied)
  const text = await p.evaluate(() => window.copied)
  assert.match(text, /毛利率\t40%/)
  writeFileSync(resolve(output, '复制值.tsv'), text, { flag: 'wx' })
  console.log('实际 Ctrl+C 复制 40 万与 40%')
  await change('盈利能力分析')
  const roe = await row('净资产收益率').locator('td').nth(1).innerText()
  for (const k of [
    '期间费用分析',
    '偿债能力分析',
    '营运能力分析',
    '成长能力分析',
    '往来及集中度分析',
    '趋势及异常波动分析',
    '杜邦分析',
  ])
    await change(k)
  assert.equal(await row('净资产收益率').locator('td').nth(1).innerText(), roe)
  for (let i = 0; i < 10; i++) {
    await p.locator('.stage svg g[data-depth]').nth(i).click()
    await p.locator('.trace').waitFor()
    assert.ok((await p.locator('.trace button').count()) > 1, '来源缺失 ' + i)
    await btn('关闭取数').click()
  }
  console.log('十类切换和杜邦十节点来源通过', roe)
  await p.locator('.stage svg g[data-depth]').nth(5).click()
  await p
    .locator('.trace button')
    .filter({ hasText: '联查明细' })
    .first()
    .click()
  await grid(1)
  await p.locator('[data-row="0"] [data-field="no"]').dblclick()
  await p.locator('.voucher-paper tbody tr').nth(1).waitFor()
  assert.equal(await p.locator('.voucher-paper tbody tr').count(), 2)
  console.log('收入联查一行明细、两行完整凭证通过')
  assert.deepEqual(errors, [])
  console.log('未观察到外网请求或页面异常')
} catch (e) {
  console.error((await p?.locator('body').innerText())?.slice(-1300), errors)
  throw e
} finally {
  await browser?.close()
  if (app.exitCode === null) app.kill()
}
