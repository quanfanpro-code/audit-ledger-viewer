// 参数为连接本机 Vite 的 Tauri 调试程序、项目 2022 年 5 万行序时账测试样本。仅操作临时副本。
import { chromium } from 'playwright-core'
import { createServer } from 'vite'
import { spawn } from 'node:child_process'
import { resolve, join } from 'node:path'
import { tmpdir } from 'node:os'
import { mkdtempSync, copyFileSync } from 'node:fs'
import { DatabaseSync } from 'node:sqlite'
import { setTimeout as delay } from 'node:timers/promises'
import assert from 'node:assert/strict'
const dir = mkdtempSync(join(tmpdir(), '阶段A-'))
console.log(dir)
const book = join(dir, '阶段A.auditbook')
copyFileSync(process.argv[3], book)
const db = new DatabaseSync(book)
db.prepare(
  "update entries set memo=? where id in (select id from entries where k='J' order by p,day,id limit 1)",
).run('测试摘要，含跨部门费用及客户辅助核算明细。'.repeat(5))
db.close()
const server = await createServer({
  server: { port: 5173, strictPort: true, hmr: false, watch: null },
})
await server.listen()
const port = 18000 + Math.floor(Math.random() * 10000)
const app = spawn(resolve(process.argv[2]), [book], {
  windowsHide: true,
  stdio: 'ignore',
  env: {
    ...process.env,
    WEBVIEW2_USER_DATA_FOLDER: join(dir, 'webview'),
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=' + port,
  },
})
let edge, desktop
const errors = []
function observe(p) {
  p.on('pageerror', (e) => errors.push(String(e)))
  p.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text())
  })
  p.setDefaultTimeout(15000)
}
try {
  const url = 'http://127.0.0.1:' + port
  for (let i = 0; i < 100; i++) {
    if (
      await fetch(url + '/json/version')
        .then((r) => r.ok)
        .catch(() => false)
    )
      break
    await delay(120)
  }
  desktop = await chromium.connectOverCDP(url)
  const context = desktop.contexts()[0]
  const host = context.pages()[0] ?? (await context.waitForEvent('page'))
  observe(host)
  await host.waitForFunction(
    () => window.__TAURI_INTERNALS__?.invoke !== undefined,
  )
  await host.locator('nav').waitFor()
  await host.locator('nav').getByText('序时账', { exact: true }).click()
  await host
    .locator('[data-row="0"] [data-field=dr]')
    .getByText('1.00', { exact: true })
    .waitFor()
  assert.equal(await host.locator('.error').count(), 0)
  console.log('Tauri WebView2 序时账首行通过')
  edge = await chromium.launch({ channel: 'msedge', headless: true })
  const p = await edge.newPage({
    viewport: { width: 1280, height: 640 },
    deviceScaleFactor: 1.5,
    permissions: ['clipboard-read', 'clipboard-write'],
  })
  observe(p)
  // Edge 无原生 IPC，通过同一次启动的桌面程序访问真实 Rust 查询和分页。
  await p.exposeFunction('ledgerInvoke', (cmd, args) =>
    host.evaluate(
      ([cmd, args]) => window.__TAURI_INTERNALS__.invoke(cmd, args),
      [cmd, args],
    ),
  )
  await p.addInitScript(() => {
    window.__TAURI_INTERNALS__ = {
      invoke: window.ledgerInvoke,
      transformCallback: () => 1,
    }
  })
  await p.goto('http://localhost:5173')
  const btn = (s) => p.getByRole('button', { name: s, exact: true }).first()
  const nav = (s) =>
    p.locator('nav').getByText(s, { exact: true }).first().click()
  const grid = p.locator('.grid:visible').first()
  const row = (i) => grid.locator('[data-row="' + i + '"]')
  await nav('序时账')
  await p.getByRole('button', { name: '列设置', exact: true }).click()
  await p.getByLabel('拆分会计科目').check()
  await p.keyboard.press('Escape')
  const fields = ['day', 'no', 'code', 'name', 'memo', '', 'dr', 'cr']
  const cell = (i, j) => row(i).locator('[data-field="' + fields[j] + '"]')
  await p.waitForFunction(() =>
    document
      .querySelector(
        'main:not([hidden]) .grid [data-row="0"] [data-field="day"]',
      )
      ?.textContent?.includes('202'),
  )
  for (const theme of ['经典蓝', '深色']) {
    if (theme === '深色') await btn('深色模式').click()
    const result = await grid.evaluate((el) => {
      const rows = [...el.querySelectorAll('[data-row]')].map((r) =>
        r.getBoundingClientRect(),
      )
      const bottom =
        el.getBoundingClientRect().top +
        el.clientHeight -
        (el.querySelector('.totals')?.clientHeight || 0)
      return {
        theme: document.documentElement.dataset.theme,
        top: rows[0].top,
        bottom: 640 - bottom,
        rows: rows.filter((r) => r.bottom <= bottom).length,
        height: rows[0].height,
      }
    })
    console.log(result)
    await p.screenshot({ path: join(dir, theme + '.png'), scale: 'css' })
    assert.equal(result.theme, theme)
    assert.ok(
      result.top + result.bottom <= 146 &&
        result.rows >= 16 &&
        result.height === 30,
    )
  }
  await btn('浅色模式').click()
  await p.setViewportSize({ width: 1536, height: 800 })
  await p.waitForFunction(
    () => document.querySelectorAll('.grid [data-row]').length >= 22,
  )
  const rows125 = await grid.evaluate(
    (el) =>
      [...el.querySelectorAll('[data-row]')].filter(
        (r) =>
          r.getBoundingClientRect().bottom <=
          el.getBoundingClientRect().top + el.clientHeight - 30,
      ).length,
  )
  assert.ok(rows125 >= 20)
  console.log('1536×800 可见行', rows125)
  await p.setViewportSize({ width: 1280, height: 640 })
  const font = (loc) =>
    loc.evaluate((el) => [
      getComputedStyle(el).fontFamily,
      getComputedStyle(el).fontSize,
    ])
  const initial = await font(cell(0, 6))
  assert.match(initial[0], /^"?Microsoft YaHei UI/)
  assert.equal(initial[1], '13px')
  await btn('显示偏好').click()
  await p
    .getByLabel('数字字体', { exact: true })
    .selectOption('Times New Roman')
  const roman = await font(cell(0, 6))
  console.log(initial, roman)
  assert.match(roman[0], /^"?Times New Roman/)
  assert.ok(['14.5px', '15px'].includes(roman[1]))
  assert.deepEqual(await font(cell(0, 2)), roman)
  for (const [name, h] of [
    ['紧凑', 26],
    ['舒适', 34],
    ['标准', 30],
  ]) {
    await p.getByLabel('行高密度').selectOption(name)
    await p.waitForFunction(
      (h) =>
        document.querySelector('main:not([hidden]) [data-row="0"]')
          .offsetHeight === h,
      h,
    )
  }
  await btn('完成').click()
  await p.screenshot({ path: join(dir, '新罗马.png'), scale: 'css' })
  await nav('科目余额表')
  await nav('序时账')
  await grid.getByText('借方金额', { exact: true }).waitFor()
  await btn('并排对照').click()
  await p.waitForFunction(
    () =>
      [...document.querySelectorAll('.grid')].filter((e) => e.clientHeight)
        .length === 2,
  )
  await btn('并排对照').click()
  await btn('聚焦看账').click()
  assert.equal(await p.locator('nav:visible').count(), 0)
  await btn('退出聚焦').click()
  const tab = p.getByRole('tab', { selected: true })
  await tab.click({ button: 'right' })
  await btn('复制页签').click()
  assert.equal(await p.getByRole('tab').count(), 3)
  await tab.click({ button: 'right' })
  await btn('关闭其他').click()
  assert.equal(await p.getByRole('tab').count(), 1)
  await btn('账套操作').click()
  await btn('恢复刚关闭页签').click()
  assert.equal(await p.getByRole('tab').count(), 2)
  await nav('序时账')
  await cell(0, 6).getByText('1.00', { exact: true }).waitFor()

  const head = (j) =>
    grid.locator('[role="columnheader"][data-field="' + fields[j] + '"]')
  const total = grid.locator('.totals [data-field="dr"]').first()
  const width = async (el) => (await el.boundingBox()).width
  const edgeHandle = head(6).locator('i')
  const before = await width(head(6))
  const handle = await edgeHandle.boundingBox()
  await p.mouse.move(handle.x + 2, handle.y + 10)
  await p.mouse.down()
  await p.mouse.move(handle.x + 32, handle.y + 10, { steps: 5 })
  assert.equal(await width(head(6)), before + 30)
  assert.equal(await total.count(), 1, '缺少冻结借方合计行')
  assert.equal(await width(total), before + 30)
  await p.mouse.up()
  assert.deepEqual(await font(total), roman)
  assert.equal(
    (await total.boundingBox()).x,
    (await cell(0, 6).boundingBox()).x,
  )
  console.log('借方列宽与合计', before, await width(total))
  await grid.evaluate((el) => (el.scrollLeft = 500))
  await p.waitForTimeout(120)
  assert.ok(
    await total.evaluate(
      (el) =>
        document.elementFromPoint(
          el.getBoundingClientRect().left + 10,
          el.getBoundingClientRect().top + 10,
        ) === el,
    ),
    '水平滚动后状态栏遮住合计',
  )
  await grid.evaluate((el) => (el.scrollLeft = 0))
  await cell(0, 4).click()
  const expanded = (await row(0).boundingBox()).height
  assert.ok(expanded > 30)
  assert.ok(
    await cell(0, 4).evaluate((e) => e.scrollHeight <= e.clientHeight + 1),
  )
  await cell(1, 0).click()
  assert.equal((await row(0).boundingBox()).height, 30)
  console.log('摘要展开及恢复', expanded, 30)
  const memo = head(4)
  const memoWidth = await width(memo)
  await memo.locator('i').dblclick()
  assert.ok((await width(memo)) > memoWidth)
  await grid.evaluate((el) => (el.scrollLeft = 0))
  await head(0).locator('button').click()
  await head(1).locator('button').click()
  await grid.getByText('↑2', { exact: true }).waitFor()
  assert.match(await head(0).innerText(), /↑1/)
  assert.match(await head(1).innerText(), /↑2/)
  await head(1).locator('button').click()
  await grid.getByText('↓2', { exact: true }).waitFor()
  await btn('恢复原序').click()
  await cell(0, 6).getByText('1.00', { exact: true }).waitFor()
  assert.equal(await width(head(6)), before + 30)
  await cell(0, 6).click({ button: 'right' })
  await btn('查看整张凭证').waitFor()
  await btn('查看原表来源').waitFor()
  await p.keyboard.press('Escape')
  await cell(0, 6).click()
  await p.keyboard.press('Control+Shift+c')
  await p.waitForFunction(async () =>
    /^借方金额\r?\n1\.00$/.test(await navigator.clipboard.readText()),
  )
  await p.keyboard.press('Shift+ArrowDown')
  assert.equal(await grid.locator('[aria-selected=true]').count(), 2)
  await p.keyboard.press('Escape')
  await cell(0, 1).dblclick()
  await p.locator('.voucher-paper:visible tbody .source').waitFor()
  await p.keyboard.press('Alt+ArrowLeft')
  await cell(0, 6).getByText('1.00', { exact: true }).waitFor()
  // 自适应后摘要很宽，返回时保留了横向滚动。框选前先把目标列移出冻结区。
  await grid.evaluate((el) => (el.scrollLeft = 0))
  await p.waitForFunction(() => {
    const el = document.querySelector(
      '.grid [data-row="3"] [data-field="code"]',
    )
    if (!el) return false
    const r = el.getBoundingClientRect()
    return document.elementFromPoint(r.left + 12, r.top + 10) === el
  })
  const r1 = await cell(1, 0).boundingBox(),
    r2 = await cell(3, 2).boundingBox()
  await p.mouse.move(r1.x + 8, r1.y + 8)
  await p.mouse.down()
  await p.mouse.move(r2.x + 12, r2.y + 10, { steps: 4 })
  await p.mouse.up()
  assert.equal(await grid.locator('[aria-selected=true]').count(), 9)
  await p.keyboard.press('Escape')
  await cell(1, 1).click()
  await p.keyboard.press('Enter')
  await p.locator('.voucher-paper:visible tbody .source').waitFor()
  await p.keyboard.press('Alt+ArrowLeft')
  await cell(1, 0).getByText('2022-01-01').waitFor()
  await cell(1, 0).click({ button: 'right' })
  await btn('查看原表来源').click()
  await p.getByRole('dialog', { name: '原表来源' }).waitFor()
  await p.mouse.click(60, 260)
  assert.equal(await p.locator('dialog[open]').count(), 0)
  await cell(0, 2).dblclick()
  await p.locator('.grid[aria-label="科目余额表"]').waitFor()
  assert.match(await tab.innerText(), /应收账款/, '钻取页签应带科目名称')
  await p.keyboard.press('Alt+ArrowLeft')
  await cell(0, 0).getByText('2022-01-01').waitFor()
  await p.keyboard.press('Control+f')
  assert.equal(
    await p.evaluate(() => document.activeElement.placeholder),
    '科目编码或名称',
  )
  await cell(0, 0).click()
  await p.keyboard.press('Space')
  await row(0).locator('[data-field=entryMark] input:checked').waitFor()
  await cell(0, 0).click({ button: 'right' })
  await btn('勾选与备注').click()
  await p.getByLabel('备注', { exact: true }).fill('复核测试')
  await btn('保存并勾选').click()
  await grid.getByText('勾选与备注已保存').waitFor()
  await row(0).locator('[data-field=entryMark] input:checked').waitFor()
  await cell(0, 0).click({ button: 'right' })
  await btn('勾选与备注').click()
  assert.equal(
    await p.getByLabel('备注', { exact: true }).inputValue(),
    '复核测试',
  )
  await p.keyboard.press('Escape')
  await cell(0, 0).click()
  await p.keyboard.press('Space')
  await row(0).locator('[data-field=entryMark] input:not(:checked)').waitFor()
  await p.keyboard.press('F5')
  await cell(0, 0).getByText('2022-01-01').waitFor()
  await p.keyboard.press('Control+Tab')
  await p.keyboard.press('Control+w')
  assert.equal(await p.getByRole('tab').count(), 1)
  await btn('更多筛选').click()
  await p.getByRole('dialog', { name: '更多筛选' }).waitFor()
  await p.keyboard.press('Escape')
  assert.equal(await p.locator('dialog[open]').count(), 0)
  await btn('选择期间').click()
  await p.getByRole('dialog', { name: '选择期间' }).getByRole('button', { name: '2022年', exact: true }).click()
  await cell(0, 6).getByText('1.00', { exact: true }).waitFor()
  await cell(0, 0).click()
  await p.keyboard.press('Control+c')
  await p.waitForFunction(
    async () => (await navigator.clipboard.readText()) === '2022-01-01',
  )
  await p.keyboard.press('Control+ArrowDown')
  await row(49999).waitFor()
  await p.keyboard.press('Control+ArrowUp')
  await row(0).waitFor()
  console.log('组合排序、右键、含表头复制、边界跳转、凭证返回、抽屉与期间通过')
  await tab.click({ button: 'right' })
  await btn('固定页签').click()
  await p.keyboard.press('Control+w')
  assert.equal(await p.getByRole('tab').count(), 1)
  assert.match(await tab.innerText(), /◆/)
  await btn('账套操作').click()
  await btn('性能演示').click()
  await p.getByLabel('账套', { exact: true }).selectOption('2500000')
  await p.locator('.grid[aria-rowcount="2500000"]').waitFor({ timeout: 60000 })
  await grid.focus()
  await p.waitForFunction(() =>
    document
      .querySelector('[data-row="0"] [data-col="0"]')
      ?.textContent?.startsWith('2026'),
  )
  await grid.press('Home')
  await grid.evaluate(
    (el) =>
      (el.scrollTop = Math.round(
        (511 * (el.scrollHeight - el.clientHeight)) /
          (2500000 - Math.floor((el.clientHeight - 30) / 30)),
      )),
  )
  for (const i of [511, 512])
    await p.waitForFunction((i) => {
      const t = document.querySelector(
        '[data-row="' + i + '"] [data-col="0"]',
      )?.textContent
      return t && t !== '…'
    }, i)
  await grid.press('End')
  await row(2499999).waitFor()
  await p.waitForFunction(() =>
    document
      .querySelector('[data-row="2499999"] [data-col="0"]')
      ?.textContent?.startsWith('2026'),
  )
  await grid.press('Home')
  await row(0).waitFor()
  const frame = await grid.evaluate(async (el) => {
    const times = []
    for (let i = 0; i < 90; i++) {
      el.scrollTop += 72
      times.push(await new Promise(requestAnimationFrame))
    }
    return [
      Math.round(times.at(-1) - times[0]),
      el.dataset.first,
      el.querySelectorAll('[data-row]').length,
    ]
  })
  assert.ok(+frame[1] > 512 && frame[2] < 50)
  console.log(
    '250万行：511/512、末行通过，90帧滚动耗时毫秒、首行索引、渲染行数',
    frame,
  )
  await p.waitForFunction(() => {
    const grid = document.querySelector('.grid')
    return grid
      .querySelector('[data-row="' + grid.dataset.first + '"] [data-col="0"]')
      ?.textContent?.startsWith('2026')
  })
  const visibleDemo = await grid.evaluate(
    (e) =>
      [...e.querySelectorAll('[data-row]')].filter(
        (r) =>
          r.getBoundingClientRect().bottom <=
          e.clientHeight + e.getBoundingClientRect().top,
      ).length,
  )
  console.log('演示可见行数', visibleDemo)
  assert.ok(visibleDemo >= 16)
  await btn('返回真实账套').click()

  assert.equal(await p.locator('.error:visible').count(), 0)
  await p.evaluate(() =>
    localStorage.setItem(
      '显示偏好',
      JSON.stringify({
        主题: '青绿',
        小数位: '3',
        零值: '数字',
        金额单位: '万元',
      }),
    ),
  )
  await p.reload()
  await nav('序时账')
  await btn('显示偏好').click()
  for (const [k, v] of Object.entries({
    主题: '青绿',
    小数位: '3',
    零值: '数字',
    金额单位: '万元',
    行高密度: '标准',
    数字字体: 'Microsoft YaHei UI',
  }))
    assert.equal(await p.getByLabel(k, { exact: true }).inputValue(), v)
  await p.keyboard.press('Escape')
  await btn('财务分析').click()
  assert.equal(await p.locator('nav .child').count(), 10)
  await nav('盈利能力分析')
  await p.locator('.finance .sheet td.num').first().waitFor()
  await btn('显示偏好').click()
  await p
    .getByLabel('数字字体', { exact: true })
    .selectOption('Times New Roman')
  assert.deepEqual(
    await font(p.locator('.finance .sheet td.num').first()),
    roman,
  )
  await p.keyboard.press('Escape')
  await btn('财务报表').click()
  await nav('利润表')
  await p.locator('main.front .stage .sheet td').first().waitFor()
  assert.equal(await p.locator('.error:visible,.fault:visible').count(), 0)
  const preview = await edge.newPage()
  observe(preview)
  await preview.goto('http://localhost:5173')
  await preview.getByText('打开账套，开始查账').waitFor()
  assert.equal(
    await preview.locator('.error').count(),
    0,
    '纯 Vite 启动不应调用桌面接口',
  )
  assert.deepEqual(errors, [])
  console.log('Tauri 与 Edge 控制台异常', errors.length)
} catch (e) {
  console.error(
    errors,
    await edge
      ?.contexts()[0]
      ?.pages()[0]
      ?.locator('dialog[open],.error,.popup')
      .allTextContents(),
  )
  console.error(
    (await edge?.contexts()[0]?.pages()[0]?.locator('body').innerText())?.slice(
      0,
      85,
    ),
  )
  throw e
} finally {
  await edge?.close()
  await desktop?.close()
  app.kill()
  await server.close()
}
