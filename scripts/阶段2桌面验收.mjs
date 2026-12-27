import { output, connect } from './桌面环境.js'
import { chromium } from 'playwright-core'
import { spawn } from 'node:child_process'
import { createServer } from 'node:net'
import { setTimeout as wait } from 'node:timers/promises'
import { resolve } from 'node:path'
import { copyFileSync, constants } from 'node:fs'
import assert from 'node:assert/strict'
const server = createServer()
await new Promise((ok) => server.listen(0, '127.0.0.1', ok))
const port = server.address().port
await new Promise((ok) => server.close(ok))
const book = resolve(output, '阶段2桌面-' + Date.now() + '.auditbook')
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
  const batch = process.argv[4] === '跨页'
  if (batch)
    await p
      .locator('nav')
      .getByRole('button', { name: '往来重分类', exact: true })
      .waitFor()
  else {
    await nav('序时账')
    await grid(5)
  }
  await ctx.setOffline(true)
  assert.equal(await p.evaluate(() => navigator.onLine), false)
  console.log('已开启 WebView2 模拟离线')
  console.log(exe, book)
  if (batch) {
    await nav('往来重分类')
    const active = p.getByLabel('本年度全局应用重分类')
    if (!(await active.isChecked())) await active.click()
    const feedback = p.locator('.stage:visible .band')
    await feedback.filter({ hasText: '共 120 条' }).waitFor()
    await p.getByLabel('跨页全选').check()
    const confirm = async (mode) => {
      await btn('批量修改及预览').click()
      if (mode === '批量取消') await p.getByLabel('纳入调整').uncheck()
      await btn('变更预览').click()
      await btn('确认应用').click()
      await p.locator('dialog').waitFor({ state: 'hidden' })
    }
    await confirm('批量纳入')
    await feedback.filter({ hasText: '已纳入 120 条' }).waitFor()
    for (let page = 0; page < 2; page++) {
      if (page) await btn('下一页').click()
      const boxes = p.locator('main.front .stage tbody input[type=checkbox]')
      for (let i = 0; i < 10; i++) await boxes.nth(i).check()
    }
    await confirm('批量取消')
    await feedback.filter({ hasText: '已纳入 100 条' }).waitFor()
    await p.getByLabel('仅纳入').check()
    await p.evaluate(() => {
      navigator.clipboard.write = async ([item]) => {
        window.copied = await (await item.getType('text/plain')).text()
      }
      navigator.clipboard.writeText = async (text) => {
        window.copied = text
      }
    })
    await btn('复制筛选结果').click()
    await feedback.filter({ hasText: '已复制 100 行' }).waitFor()
    const records = (await p.evaluate(() => window.copied))
      .split('\r\n')
      .slice(1)
      .map((r) => r.split('\t'))
    assert.equal(new Set(records.map((r) => r[2])).size, 100)
    assert.ok(records.every((r) => r[6] === '纳入'))
    assert.equal(
      records.reduce((v, r) => v + Number(r[7]), 0),
      100,
    )
    console.log('跨页120条，分两页各取消10条，拦截复制100个不同客户合计100元')
    await nav('财务报表')
    await nav('资产负债表')
    await row('预收账款').waitFor()
    assert.match(await row('预收账款').innerText(), /100\.00/)
    console.log('资产负债表预收账款100元与跨页复制一致')
  } else {
    await nav('财务报表')
    await nav('利润表')
    await row('营业收入').waitFor()
    assert.match(await row('营业收入').innerText(), /100\.00/)
    await row('营业收入').locator('td').last().dblclick()
    await p
      .locator('dialog summary')
      .filter({ hasText: '主营业务收入' })
      .first()
      .click()
    await btn('查明细').click()
    await grid(2)
    console.log('利润表100，科目来源，2行明细通过')
    await nav('月度分析')
    await p.locator('.monthly [data-period]').first().waitFor()
    if (
      !(await p
        .locator('.monthly .band')
        .getByText(/应收账款/)
        .count())
    ) {
      await btn('添加对比项目').click()
      await p.locator('dialog button[data-code="001"]').click()
      await p.locator('.monthly .band button').first().click()
    }
    await p
      .locator('.monthly th')
      .filter({ hasText: '应收账款' })
      .first()
      .waitFor()
    assert.match(await row('202601').innerText(), /113/)
    await p.getByLabel('图表指标').selectOption({ label: '借方发生' })
    await btn('柱状图').click()
    await p.locator('.monthly .chart svg rect').first().waitFor()
    await row('202601').locator('td').nth(2).dblclick()
    await grid(1)
    await p.locator('[data-row="0"] [data-field="no"]').dblclick()
    await p.locator('.voucher-paper:visible tbody tr').nth(2).waitFor()
    assert.equal(await p.locator('.voucher-paper:visible tbody tr').count(), 3)
    console.log('月间借方113，柱图，1行明细，整张3行通过')
    await nav('往来重分类')
    await p.getByLabel('本年度全局应用重分类').click()
    await p
      .locator('.stage:visible .band')
      .filter({ hasText: '已应用' })
      .waitFor()
    assert.ok(await p.getByLabel('本年度全局应用重分类').isChecked())
    await p.getByLabel('本年度全局应用重分类').click()
    await p
      .locator('.stage:visible .band')
      .filter({ hasText: '未应用' })
      .waitFor()
    console.log('重分类开启、通知及恢复通过')
    await nav('对方科目分析')
    await btn('结转依据').click()
    await row('主营业务收入').waitFor()
    await nav('对方科目分析')
    await btn('开始全量拆分').click()
    await p
      .locator('.stage:visible')
      .getByText(/已完成 2 张/)
      .first()
      .waitFor()
    await p
      .locator('.stage:visible')
      .getByRole('button', { name: '分配明细', exact: true })
      .click()
    await p.locator('.stage:visible').getByPlaceholder('科目或编码').fill('001')
    await btn('筛选').click()
    await p.waitForFunction(
      () =>
        document.querySelectorAll('main.front .stage tbody tr').length === 2,
    )
    assert.match(await p.locator('.stage:visible').innerText(), /借方 113\.00/)
    await p
      .locator('main.front .stage tbody tr')
      .first()
      .locator('td')
      .nth(1)
      .dblclick()
    await p.locator('.voucher-paper:visible tbody tr').nth(2).waitFor()
    assert.equal(await p.locator('.voucher-paper:visible tbody tr').count(), 3)
    console.log('后台拆分、二笔合计113、双击3行原凭证通过')
  }
  assert.deepEqual(errors, [])
  console.log('未观察到外网请求或页面异常')
} catch (e) {
  console.error((await p?.locator('body').innerText())?.slice(-1300), errors)
  throw e
} finally {
  await browser?.close()
  if (app.exitCode === null) app.kill()
}
