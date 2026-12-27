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
  stdio: 'inherit',
  windowsHide: true,
  env: {
    ...process.env,
    WEBVIEW2_USER_DATA_FOLDER: book + '.WebView',
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=' + port,
  },
})
let browser, p
const errors = []
const real = process.argv.includes('--real')
console.log(output)
try {
  const url = 'http://127.0.0.1:' + port
  for (let i = 0; i < 120; i++) {
    assert.equal(app.exitCode, null, '验收程序提前退出')
    try {
      if ((await fetch(url + '/json/version')).ok) break
    } catch {}
    await wait(100)
  }
  browser = await connect(chromium, url)
  const ctx = browser.contexts()[0]
  p = ctx.pages()[0] ?? (await ctx.waitForEvent('page'))
  p.setDefaultTimeout(real ? 60000 : 12000)
  p.on('pageerror', (e) => errors.push(String(e)))
  p.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text())
  })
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
  {
    await nav('勾稽体检')
    const overview = await p.evaluate(() =>
      window.__TAURI_INTERNALS__.invoke('ledger', {
        op: 'auditOverview',
        a: {},
      }),
    )
    const badge = p.locator('nav button[aria-label="勾稽体检"] i')
    if (overview.pending)
      await badge
        .getByText(overview.pending.toLocaleString('zh-CN'), { exact: true })
        .waitFor()
    else await badge.waitFor({ state: 'detached' })
    const groups = p.locator('.audit-home:visible')
    await groups.waitFor()
    assert.equal(
      new Set(await groups.locator('.audit-link').allTextContents()).size,
      new Set(overview.groups.map((g) => g.item)).size,
    )
    assert.equal(
      overview.pending,
      overview.groups.reduce((sum, g) => sum + g.pending, 0),
    )
  }
  if (real) {
    await p
      .locator('[aria-label="资料覆盖"]')
      .getByText(/年度累计/)
      .first()
      .waitFor()
    await btn('账表发生核对').click()
    await p.getByLabel('按原核对结果筛选').selectOption('已相符')
    const search = p.getByPlaceholder('搜索检查结果')
    await search.fill('红冲')
    await p.locator('.stage:visible tbody tr').first().waitFor()
    const n = await p.locator('.stage:visible tbody tr').count()
    for (let i = 0; i < n; i++) {
      await p.locator('.stage:visible tbody tr').nth(i).dblclick()
      const proof = await p.locator('dialog[open]').innerText()
      assert.equal((proof.match(/ 通过/g) || []).length, 6)
      await p.keyboard.press('Escape')
    }
    console.log('实账总览、角标、六项独立证据通过', overview.pending, n)
    await nav('财务报表')
    await nav('资产负债表')
    await p.locator('[data-item="资产合计"][data-year="2025"]').waitFor()
    const value = await p
      .locator('[data-item="资产合计"][data-year="2025"]')
      .getAttribute('data-value')
    assert.equal(value, process.env.LEDGER_EXPECT_ASSET)
    await nav('财务分析')
    await nav('杜邦分析')
    await p.locator('.finance .band').waitFor()
    const periods = p.getByLabel('杜邦期间')
    if (await periods.count()) await periods.selectOption('0')
    else await p.locator('.finance .band button[aria-pressed]').first().click()
    assert.equal(
      await p.locator('[data-depth="0"] text').nth(1).textContent(),
      '缺依据',
    )
    assert.match(
      await p.locator('[data-depth="0"] title').textContent(),
      /净利润|损益|结转/,
    )
    assert.deepEqual(errors, [])
    console.log('资产合计与杜邦缺依据通过')
  } else {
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
    const category = p.getByLabel('结构类别', { exact: true })
    const base = p.getByLabel('主分母', { exact: true })
    const filter = p.getByPlaceholder('筛选项目')
    await row('存货').getByText('12.00%', { exact: true }).first().waitFor()
    await base.selectOption('流动资产合计')
    await row('存货').getByText('20.00%', { exact: true }).first().waitFor()
    await filter.fill('存货')
    assert.equal(await p.locator('.finance .chart rect').count(), 2)
    const pair = p.getByLabel('结构图期间')
    assert.equal(await pair.locator('option').count(), 4)
    await pair.selectOption('1')
    await btn('占比变动图（百分点）').click()
    assert.equal(await p.locator('.finance .chart rect').count(), 1)
    await category.selectOption('资本结构')
    await row('负债和权益合计').waitFor()
    assert.equal(await filter.inputValue(), '')
    assert.equal(await base.inputValue(), '负债和权益合计')
    assert.equal(await base.locator('option').count(), 1)
    assert.equal(await p.locator('.finance .chart rect').count(), 4)
    await category.selectOption('权益结构')
    await row('实收资本').waitFor()
    assert.equal(await base.inputValue(), '权益合计')
    assert.ok(
      await p
        .locator('.chart rect')
        .evaluateAll((rs) =>
          rs.some(
            (r) =>
              +r.getAttribute('x') <
              +r.closest('svg').querySelector('line.zero').getAttribute('x1'),
          ),
        ),
    )
    await category.selectOption('资产结构')
    await row('存货').waitFor()
    assert.equal(await base.inputValue(), '资产合计')
    const idle = p.getByLabel('显示无业务项目')
    assert.equal(await idle.isChecked(), false)
    await idle.check()
    await p.locator('td[data-state="无业务"]').first().waitFor()
    await p.getByLabel('比较方式').selectOption('分月分季度')
    await p.locator('.finance .sheet').waitFor()
    assert.equal(await btn('占比变动图（百分点）').isDisabled(), true)
    assert.equal(await pair.locator('option').count(), 1)
    await p.getByLabel('比较方式').selectOption('同比分析')
    await p.locator('.finance .sheet').waitFor()
    await change('期间费用分析')
    await p.getByText('高级分母', { exact: true }).click()
    await p.getByLabel('流动资产合计', { exact: true }).check()
    await p.locator('.finance .sheet').waitFor()
    await p
      .locator('.rulebox label')
      .filter({ hasText: '科目:' })
      .first()
      .locator('input')
      .check()
    await p.locator('.finance .sheet').waitFor()
    await p
      .locator('.finance thead th')
      .filter({ hasText: '占科目:' })
      .first()
      .waitFor()
    const titles = await p.locator('.finance thead th').allTextContents()
    assert.match(titles[2], /内部结构占比/)
    assert.match(titles[3], /费用率.*占营业收入/)
    assert.match(titles[4], /流动资产合计/)
    assert.match(titles[5], /科目:/)
    console.log('五年结构分母、图表、无业务项目及费用多分母通过')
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
    assert.equal(
      await row('净资产收益率').locator('td').nth(1).innerText(),
      roe,
    )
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
  }
} catch (e) {
  if (!real)
    console.error((await p?.locator('body').innerText())?.slice(-1300), errors)
  throw e
} finally {
  await browser?.close()
  if (app.exitCode === null) app.kill()
}
