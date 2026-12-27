import { output, connect } from './桌面环境.js'
import { copyFileSync } from 'node:fs'
import { chromium } from 'playwright-core'
import { spawn } from 'node:child_process'
import { createServer } from 'node:net'
import { setTimeout as delay } from 'node:timers/promises'
import { resolve } from 'node:path'
import assert from 'node:assert/strict'

const server = createServer()
await new Promise((r) => server.listen(0, '127.0.0.1', r))
const port = server.address().port
await new Promise((r) => server.close(r))
const mode = process.argv[2]
const folder =
  process.argv[3] === '包内' || process.argv[5] === '包内'
    ? '阶段1包内实测'
    : 'debug'
console.log('程序目录', resolve('src-tauri/target', folder))
const book = resolve(output, '实账复核.auditbook')
if (mode === '实账') copyFileSync(resolve(process.argv[3]), book)
const app = spawn(
  resolve('src-tauri/target', folder, 'audit-ledger-viewer.exe'),
  mode === '实账' ? [book] : [],
  {
    env: {
      ...process.env,
      WEBVIEW2_USER_DATA_FOLDER: resolve(
        output,
        '桌面验收-' + Date.now() + '.WebView',
      ),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=' + port,
    },
    windowsHide: true,
  },
)
let browser
app.on('exit', (code) => console.log('程序退出', code))
app.stderr.on('data', (d) => console.log(d.toString()))
console.log('测试实例', app.pid, port)
try {
  const url = 'http://127.0.0.1:' + port
  for (let i = 0; i < 100; i++) {
    if (app.exitCode !== null) throw Error('测试实例提前退出')
    try {
      if ((await fetch(url + '/json/version')).ok) break
    } catch {}
    await delay(120)
  }
  browser = await connect(chromium, url)
  const ctx = browser.contexts()[0]
  const p = ctx.pages()[0] ?? (await ctx.waitForEvent('page'))
  p.setDefaultTimeout(6000)
  const errors = []
  p.on('console', (msg) => {
    if (msg.type() === 'error') errors.push(msg.text())
  })
  p.on('pageerror', (e) => errors.push(String(e)))
  p.on('request', (r) => {
    const url = new URL(r.url())
    if (
      !['tauri.localhost', 'ipc.localhost'].includes(url.hostname) &&
      url.protocol !== 'data:'
    )
      errors.push(url.href)
  })
  const grid = p.locator('.grid')
  const cell = (i, j) =>
    p.locator('[data-row="' + i + '"] [data-col="' + j + '"]')
  async function ready(n) {
    if (mode === '实账') {
      if (n === 2) {
        await p.locator('.voucher-paper:visible tbody tr').nth(1).waitFor()
        assert.equal(
          await p.locator('.voucher-paper:visible tbody tr').count(),
          2,
        )
        return
      }
      await p
        .locator(
          '.grid:visible[aria-rowcount="' +
            n +
            '"] [data-row-id] [data-field=day]',
        )
        .first()
        .waitFor()
      await p.locator('.busy:visible').first().waitFor({ state: 'hidden' })
      return
    }
    await p.locator('.grid[aria-rowcount="' + n + '"]').waitFor()
    await p.waitForFunction(() =>
      document.querySelector('[data-col="0"]')?.textContent?.startsWith('202'),
    )
  }
  async function checkBrand() {
    const brand = p.locator('.brand')
    const logo = brand.locator('img')
    await logo.waitFor()
    assert.equal(await p.title(), '超级小账套')
    assert.equal(await brand.innerText(), '超级小账套')
    await logo.evaluate((img) => img.decode())
    const size = () =>
      logo.evaluate((img) => [img.clientWidth, img.clientHeight])
    assert.deepEqual(await size(), [36, 36])
    await brand.click()
    assert.equal(await brand.innerText(), '')
    assert.deepEqual(await size(), [36, 36])
    const exit = p.locator('.exit-demo')
    if (await exit.count()) {
      assert(
        await exit.evaluate(
          (button) =>
            button.getBoundingClientRect().right <=
            button.closest('aside').getBoundingClientRect().right,
        ),
      )
    }
    await brand.click()
    assert.equal(await brand.innerText(), '超级小账套')
  }
  await p.getByRole('button', { name: '账套菜单' }).waitFor()
  assert.equal(await p.title(), '超级小账套')
  const fold = p.getByRole('button', { name: '收起侧栏', exact: true })
  const width = await p
    .locator('aside')
    .first()
    .evaluate((el) => el.clientWidth)
  await fold.click()
  await p.getByRole('button', { name: '展开侧栏', exact: true }).click()
  await fold.waitFor()
  assert.equal(
    await p
      .locator('aside')
      .first()
      .evaluate((el) => el.clientWidth),
    width,
  )
  if (mode === '实账')
    await p.locator('nav').getByRole('button', { name: '序时账' }).click()
  if (mode !== '实账') {
    await p.getByRole('button', { name: '账套菜单' }).click()
    await p.getByText('性能演示', { exact: true }).click()
    await checkBrand()
    await p.locator('.exit-demo').click()
    await p.getByRole('button', { name: '账套菜单' }).click()
    await p.getByText('性能演示', { exact: true }).click()
    await checkBrand()
  }
  await ready(mode === '实账' ? Number(process.argv[4]) : 50000).catch(
    async (e) => {
      console.log(p.url(), await p.locator('body').innerText(), errors)
      throw e
    },
  )
  console.log(
    '运行环境',
    p.url(),
    await p.evaluate(() => [
      navigator.userAgent,
      innerWidth,
      innerHeight,
      devicePixelRatio,
      document.visibilityState,
    ]),
  )
  const cdp = await ctx.newCDPSession(p)
  if (mode === '离线') {
    await ctx.setOffline(true)
    await cdp.send('Network.setCacheDisabled', { cacheDisabled: true })
    await p.reload()
    await p.getByRole('button', { name: '账套菜单' }).click()
    await p.getByText('性能演示', { exact: true }).click()
    await ready(50000)
    assert.equal(await p.evaluate(() => navigator.onLine), false)
    console.log('WebView2 模拟断网并禁用缓存后重新加载成功')
  }
  // 拦截应用交给剪贴板的最后一步，避免改写正在使用的系统剪贴板。
  await p.evaluate(() => {
    navigator.clipboard.write = async ([item]) => {
      const text = await (await item.getType('text/plain')).text()
      const html = await (await item.getType('text/html')).text()
      const rows = text.split('\r\n')
      window.copied = {
        lines: rows.length,
        html:
          html.includes("mso-number-format:'\\@'") && !text.includes('\u200b'),
        first: rows[0],
        last: rows.at(-1),
        ok: rows.every((r) => r.split('\t').length === 10 && !r.includes('=')),
        code:
          !text.includes('\u200b') &&
          text.includes('01020101\t') &&
          html.includes("mso-number-format:'\\@'") &&
          html.includes('>01020101</td>'),
      }
    }
  })
  async function frames(seconds) {
    const records = []
    const collect = ({ value }) => {
      for (const t of value)
        if (t.name === 'AnimationFrame::Presentation' || t.name === '阶段开始')
          records.push(t)
    }
    cdp.on('Tracing.dataCollected', collect)
    await cdp.send('Tracing.start', {
      categories:
        'benchmark,blink.user_timing,devtools.timeline,disabled-by-default-devtools.timeline.frame',
      transferMode: 'ReportEvents',
    })
    const report = await p.evaluate(
      (seconds) =>
        new Promise((done) => {
          const el = document.querySelector('.grid'),
            time = [],
            visible = []
          let start,
            bad = 0,
            duplicates = 0,
            previous = -1
          function frame(t) {
            if (start === undefined) {
              start = t
              performance.mark('阶段开始')
            }
            const elapsed = t - start
            const n = Number(el.dataset.first)
            if (previous === n) duplicates++
            previous = n
            const rows = el.querySelectorAll('[data-row]')
            if (
              !rows.length ||
              [...rows].some(
                (r, i) =>
                  Number(r.dataset.row) !== n + i ||
                  r.children[1].textContent === '…',
              )
            )
              bad++
            visible.push(rows.length)
            time.push(elapsed)
            if (elapsed >= seconds * 1000) {
              const bins = Array.from(
                { length: seconds },
                (_, i) =>
                  time.filter((x) => x >= 1000 * i && x < 1000 * (i + 1))
                    .length,
              )
              done({
                bins,
                maxGap: Math.max(...time.slice(1).map((t, i) => t - time[i])),
                bad,
                duplicates,
                dom: Math.max(...visible),
                first: n,
              })
              return
            }
            el.dispatchEvent(
              new WheelEvent('wheel', { deltaY: 90, cancelable: true }),
            )
            requestAnimationFrame(frame)
          }
          requestAnimationFrame(frame)
        }),
      seconds,
    )
    await delay(120)
    const finish = new Promise((r) => cdp.once('Tracing.tracingComplete', r))
    await cdp.send('Tracing.end')
    await finish
    cdp.off('Tracing.dataCollected', collect)
    console.log('连续滚动', report)
    const marker = records.find((t) => t.name === '阶段开始')
    const stamps = records
      .filter(
        (t) =>
          t.name === 'AnimationFrame::Presentation' &&
          t.pid === marker.pid &&
          t.ts >= marker.ts,
      )
      .map((t) => t.ts)
      .sort((a, b) => a - b)
    const elapsed = stamps.map((t) => (t - stamps[0]) / 1000)
    const bins = Array.from(
      { length: seconds },
      (_, i) =>
        elapsed.filter((x) => x >= 1000 * i && x < 1000 * (i + 1)).length,
    )
    const maxGap = Math.max(...elapsed.slice(1).map((x, i) => x - elapsed[i]))
    console.log(
      '实际呈现',
      JSON.stringify({ bins, maxGap, frames: elapsed.length }),
    )
    assert(
      bins.every((n) => n >= 55) &&
        maxGap <= 50 &&
        report.bad === 0 &&
        report.first > 0,
    )
  }
  if (mode === '实账') {
    p.setDefaultTimeout(20000)
    const n = Number(process.argv[4])
    const check = await import('./实账验收.mjs')
    await check.run({ p, ready, grid, cell, cdp, frames, n, app })
    assert.deepEqual(errors, [])
  } else {
    for (const n of [50000, 500000, 2500000]) {
      if (n !== 50000)
        await p.getByLabel('账套', { exact: true }).selectOption(String(n))
      await ready(n)
      await delay(250)
      if (n === 2500000 && mode === '操作')
        await p.screenshot({
          path: output + '/序时账-' + app.pid + '.png',
          scale: 'css',
        })
      console.log('规模', n)
      if (!mode) await frames(10)
      await grid.focus()
      await p.keyboard.press('End')
      await delay(120)
      console.log(
        '底部',
        await grid.evaluate((el) => [
          el.dataset.first,
          el.scrollTop,
          el.scrollHeight,
          el.clientHeight,
        ]),
      )
      await cell(n - 1, 2).waitFor()
      await p.waitForFunction(
        (n) =>
          document.querySelector('[data-row="' + (n - 1) + '"] [data-col="2"]')
            ?.textContent ===
          '记-' + String(n / 2).padStart(7, '0'),
        n,
      )
      console.log('末行', await cell(n - 1, 2).innerText())
    }
    await grid.focus()
    await p.keyboard.press('Home')
    await ready(2500000)
    await interactions()
    const domains = await p.evaluate(() => [
      ...new Set(
        performance
          .getEntriesByType('resource')
          .map((r) => new URL(r.name).hostname),
      ),
    ])
    console.log('页面资源主机', domains)
    assert(
      domains.every((h) =>
        ['tauri.localhost', 'ipc.localhost', ''].includes(h),
      ),
    )
    assert.deepEqual(errors, [])
    console.log('完成')
    async function interactions() {
      await cell(1, 3).click()
      await cell(5, 7).click({ modifiers: ['Shift'] })
      assert.equal(await p.locator('[aria-selected=true]').count(), 25)
      await cell(7, 9).click({ modifiers: ['Control'] })
      assert.equal(await p.locator('[aria-selected=true]').count(), 26)
      const frozen = () =>
        cell(1, 1).evaluate((e) => e.getBoundingClientRect().x)
      const x = await frozen()
      await grid.evaluate((el) => (el.scrollLeft = 400))
      assert.equal(await frozen(), x)
      await grid.evaluate((el) => (el.scrollLeft = 0))
      const handle = p.locator('.header i').nth(3)
      const h = await handle.boundingBox()
      await p.mouse.move(h.x + 2, h.y + 8)
      await p.mouse.down()
      await p.mouse.move(h.x + 42, h.y + 8)
      await p.mouse.up()
      await delay(150)
      assert.equal(Math.round((await cell(1, 3).boundingBox()).width), 224)
      const b = await grid.boundingBox(),
        a = await cell(2, 3).boundingBox()
      await p.mouse.move(a.x + 10, a.y + 10)
      await p.mouse.down()
      await p.mouse.move(a.x + 270, b.y + b.height + 4, { steps: 6 })
      await delay(950)
      await p.mouse.up()
      const first = Number(await grid.getAttribute('data-first'))
      assert(first > 25)
      assert.equal(await cell(first, 3).getAttribute('aria-selected'), 'true')
      await p.locator('.tabs button').nth(1).click()
      await p.locator('.tabs button').first().click()
      assert.equal(Number(await grid.getAttribute('data-first')), first)
      assert.equal(await cell(first, 4).getAttribute('aria-selected'), 'true')
      console.log('冻结、列宽、连续和多区选择、跨屏、换页保持通过', first)
      await grid.focus()
      await p.keyboard.press('Control+a')
      await p
        .getByText(/计数.*22,500,000/)
        .first()
        .waitFor()
      await p.keyboard.press('Control+c')
      await p.getByText('取消复制').click()
      await p.getByText('已取消复制').waitFor()
      assert.equal(await p.evaluate(() => window.copied), undefined)
      await p.getByText('导出 TSV', { exact: true }).click()
      await p.getByText('取消导出', { exact: true }).click()
      await p.getByText('已取消导出', { exact: true }).waitFor()
      await p.getByLabel('表格缩放').selectOption('1.25')
      await p.waitForFunction(
        () =>
          document.querySelector('.grid').style.getPropertyValue('--rh') ===
          '38px',
      )
      await p.getByLabel('表格缩放').selectOption('1')
      console.log('取消导出、缩放通过')
      const input = p.getByPlaceholder('搜索摘要，支持中文')
      await input.focus()
      await cdp.send('Input.imeSetComposition', {
        text: 'xiao',
        selectionStart: 4,
        selectionEnd: 4,
      })
      await delay(400)
      assert.equal(await grid.getAttribute('aria-rowcount'), '2500000')
      await cdp.send('Input.insertText', { text: '销售' })
      await ready(1875000)
      await p.getByPlaceholder('排除摘要').fill('回款')
      await p.getByPlaceholder('科目编码前缀').fill('6001')
      await ready(625000)
      await p.getByRole('button', { name: '贷方金额' }).click()
      await p.locator('.header button').nth(8).getByText(/↑/).waitFor()
      await p
        .locator('.header button')
        .nth(1)
        .click({ modifiers: ['Shift'] })
      await p.locator('.header button').nth(1).getByText(/↑2/).waitFor()
      await p.getByText('恢复原序').click()
      await ready(625000)
      assert.equal(await cell(0, 2).innerText(), '记-0000001')
      console.log('全选、取消、输入法合成、包含排除、前缀及双列排序通过')
      await p.locator('.tabs button').nth(1).click()
      await p.getByText('全部展开').click()
      await p.locator('[data-code="01020101"]').dblclick()
      await p.waitForFunction(
        () =>
          document.querySelector('[data-col="4"]')?.innerText === '01020101',
      )
      await p.getByText('返回来源').click()
      await p.getByText('回到一级').click()
      assert.equal(await p.locator('[data-code]').count(), 4)
      await p.locator('.tabs button').nth(2).click()
      await p.getByText('柱状图').click()
      await p.locator('.point').nth(5).click()
      await p.getByText('联查收入分录').click()
      await p.waitForFunction(
        () => document.querySelector('[data-col="1"]')?.innerText === '06期',
      )
      await p.getByText('返回来源').click()
      await p.locator('.tabs button').nth(3).click()
      await p.locator('.tree button').nth(5).click()
      await p.getByRole('button', { name: '联查分录', exact: true }).click()
      await ready(625000)
      assert.equal(await cell(0, 4).innerText(), '60010101')
      console.log('树形、趋势、杜邦联查通过')
      await p.getByText('关闭账套').click()
      await p.getByText('账套已关闭').waitFor()
      await p.locator('.closed button').first().click()
      await ready(50000)
      await grid.focus()
      await p.keyboard.press('Control+a')
      await p.keyboard.press('Control+c')
      await p.waitForFunction(() => window.copied?.lines === 50000)
      const data = await p.evaluate(() => window.copied)
      assert(
        data.ok &&
          data.code &&
          data.first.includes('记-0000001') &&
          data.last.includes('记-0025000'),
      )
      console.log('关闭重开、五万行复制文本校验通过')
    }
  }
} finally {
  await browser?.close()
  if (app.exitCode === null) app.kill()
}
