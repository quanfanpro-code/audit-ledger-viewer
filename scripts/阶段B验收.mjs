// 使用阶段 A 的调试程序。真实账和截图只存入系统临时目录。
import { runs, executable, importReal, verifyCopies } from './实账副本.js'
import { chromium } from 'playwright-core'
import { createServer } from 'vite'
import { spawn } from 'node:child_process'
import { join } from 'node:path'
import { tmpdir } from 'node:os'
import { mkdtempSync } from 'node:fs'
import { DatabaseSync } from 'node:sqlite'
import { setTimeout as delay } from 'node:timers/promises'
import assert from 'node:assert/strict'
const dir = mkdtempSync(join(tmpdir(), '阶段B-'))
console.log(dir)
const server = await createServer({
  server: { port: 5173, strictPort: true, hmr: false, watch: null },
})
await server.listen()
const port = 18000 + Math.floor(Math.random() * 10000)
const app = spawn(executable, [], {
  windowsHide: true,
  stdio: 'ignore',
  env: {
    ...process.env,
    WEBVIEW2_USER_DATA_FOLDER: join(dir, 'webview'),
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=' + port,
  },
})
let edge, desktop, p, name
const errors = []
function observe(page) {
  page.setDefaultTimeout(10000)
  page.on('pageerror', (e) => errors.push(String(e)))
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text())
  })
}
function synthetic(path) {
  const db = new DatabaseSync(path)
  db.exec(
    "BEGIN; INSERT INTO sources(id,file,sheet) VALUES(1,'合成账','序时账'); INSERT OR REPLACE INTO config VALUES('无余额表按零推算','1'),('单位','多年度测试公司')",
  )
  const add = db.prepare(
    "INSERT INTO entries(k,p,rawp,day,word,no,v,code,name,memo,dr,cr,dims,main,party,qty,unit,price,fx,src,line,extra) VALUES('J',?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,1,?,'')",
  )
  let line = 0
  function pair(raw, no, value, opts = {}) {
    const word = opts.word ?? '记',
      v = JSON.stringify([raw, word, no]),
      period = raw === '2026-AA' ? 202699 : +raw
    const day =
      raw.slice(0, 4) +
      '-' +
      String(Math.min(12, period % 100)).padStart(2, '0') +
      '-' +
      (opts.day || '02')
    const party = opts.none ? '' : '远航机电'
    const dims = party ? '客户:远航机电；项目:生产线；部门:工程部' : ''
    const amount = value * 10000
    const put = (code, name, d, c, aux) =>
      add.run(
        period,
        raw,
        day,
        word,
        no,
        v,
        code,
        name,
        opts.memo || '购销业务',
        d,
        c,
        aux ? dims : '',
        aux ? '客户' : '',
        aux ? party : '',
        '2',
        '件',
        '50',
        'USD 15 汇率 6.67',
        ++line,
      )
    put(opts.code || '11220101', opts.name || '工程款', amount, 0, true)
    put('2202', '应付账款', 0, amount, true)
  }
  pair('202512', '1', 0, { code: '1122', name: '应收账款', none: true })
  pair('202512', '2', 0, { code: '112201', name: '国内客户', none: true })
  pair('202601', '2', 1200000, {
    memo: '大额销售' + '长期工程合同进度款'.repeat(8),
  })
  pair('202601', '1', -1200000, { memo: '大额红字' })
  pair('202601', '3', 300, { none: true })
  pair('202612', '001', 600, { memo: '验收货款' })
  pair('202612', '1', 100, { memo: '冲销货款' })
  pair('202613', '1', 50, { word: '' })
  pair('202699', '1', 30)
  pair('2026-AA', '9', 20)
  for (let i = 0; i < 50; i++) pair('202612', '100', 1, { memo: '长凭证' + i })
  for (let i = 0; i < 30; i++)
    pair('202602', String(i + 1), i % 2 ? 100 : -100, { memo: '专项抽查' })
  db.exec('INSERT INTO flows SELECT * FROM monthly;COMMIT')
  db.close()
}

try {
  await delay(1600)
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
  console.log('调试端口就绪', performance.now())
  desktop = await chromium.connectOverCDP(
    (await (await fetch(url + '/json/version')).json()).webSocketDebuggerUrl,
  )
  const context = desktop.contexts()[0],
    host = context.pages()[0] ?? (await context.waitForEvent('page'))
  observe(host)
  console.log('连接', performance.now())
  await host.locator('nav').waitFor({ timeout: 30000 })
  const invoke = (cmd, args) =>
    host.evaluate(
      ([cmd, args]) => window.__TAURI_INTERNALS__.invoke(cmd, args),
      [cmd, args],
    )
  const call = (op, a = {}) => invoke('ledger', { op, a })
  edge = await chromium.launch({ channel: 'msedge', headless: true })
  console.log('启动', performance.now())
  for (const real of runs) {
    name = real ? '实账' : '合成'
    const book = await call('new', { dir, name })
    if (real) await importReal(call, dir, app.pid)
    else synthetic(book.path)
    const summary = await call('startup')
    console.log(name, summary.start, summary.end)
    if (real) {
      assert.equal(summary.start, 202601)
      assert.equal(summary.end, 202612)
    }
    p = await edge.newPage({
      viewport: { width: 1280, height: 640 },
      deviceScaleFactor: 1.5,
      permissions: ['clipboard-read', 'clipboard-write'],
    })
    observe(p)
    await p.exposeFunction('ledgerInvoke', invoke)
    await p.addInitScript(() => {
      window.__TAURI_INTERNALS__ = {
        invoke: window.ledgerInvoke,
        transformCallback: () => 1,
      }
    })
    await p.goto('http://localhost:5173')
    const btn = (s) => p.getByRole('button', { name: s, exact: true }).first()
    const nav = (s) =>
      p.locator('nav').getByRole('button', { name: s, exact: true }).click()
    const grid = p.locator('.grid:visible').first()
    const row = (i) => grid.locator('[data-row="' + i + '"]')
    const ready = async () => {
      await grid.locator('[data-row-id]').first().waitFor()
      await p.locator('.busy:visible').first().waitFor({ state: 'hidden' })
    }
    const headers = () => grid.getByRole('columnheader').allTextContents()
    const label = (s) =>
      p.getByLabel(s, { exact: true }).filter({ visible: true }).first()
    const shots = async (title) => {
      await p.mouse.move(0, 0)
      for (const theme of ['浅色', '深色']) {
        if (theme === '深色') await btn('深色模式').click()
        await delay(160)
        assert.equal(await p.locator('.error:visible').count(), 0)
        if (await grid.count()) {
          const dims = await grid.evaluate((el) => [
            el.scrollWidth,
            el.clientWidth,
          ])
          assert.ok(dims[0] <= dims[1], title + ' 存在横向截断 ' + dims)
        }
        await p.screenshot({
          path: join(dir, name + '-' + title + '-' + theme + '.png'),
        })
      }
      await btn('浅色模式').click()
    }
    await ready()
    console.log('一级', await grid.getAttribute('aria-rowcount'))
    assert.deepEqual(await headers(), [
      '科目编码',
      '科目名称',
      '期初方向',
      '期初余额',
      '借方发生',
      '贷方发生',
      '期末方向',
      '期末余额',
    ])
    assert.ok(await label('隐藏全零科目').isChecked())
    await shots('余额表')
    if (real) {
      await btn('展开 1122').click()
      await ready()
      await grid.locator('[data-row-kind=aux]').first().waitFor()
      await shots('余额表辅助展开')
      for (const r of await grid.locator('[data-row-kind=aux]').all()) {
        if (
          (await r.locator('[data-field=opening]').innerText()) &&
          (await r.locator('[data-field=closing]').innerText())
        )
          assert.doesNotMatch(await r.innerText(), /无余额依据/)
      }
      await grid.evaluate((g) => {
        g.scrollTop = 30 * 15
      })
      await row(18).waitFor()
      const selected = row(18).locator('[data-field=closing]')
      await selected.dblclick()
      await grid.getByRole('columnheader', { name: '记账日期' }).waitFor()
      await btn('‹ 返回').click()
      await ready()
      assert.equal(await grid.getAttribute('data-first'), '15')
      assert.equal(await selected.getAttribute('aria-selected'), 'true')
    }
    const levels = label('科目级次')
    if (!real) {
      assert.equal(await grid.getAttribute('aria-rowcount'), '2')
      const full = () => grid.locator('.totals .row').first().innerText()
      const before = await full()
      assert.match(before, /借贷平衡/)
      await btn('展开 1122').click()
      await btn('展开 112201').click()
      await btn('展开 11220101').click()
      await label('辅助维度').selectOption('客户')
      await grid.getByText('未指定客户', { exact: false }).first().waitFor()
      assert.equal(await full(), before)
      await label('辅助维度').selectOption('项目')
      await grid.getByText('生产线', { exact: false }).first().waitFor()
      assert.equal(await levels.inputValue(), 'custom')
      await label('辅助维度').selectOption('客户')
      await grid.getByText('远航机电', { exact: false }).first().waitFor()
      await shots('余额表辅助展开')
      await grid
        .locator('[data-row-kind=unassigned] [data-field=dr]')
        .dblclick()
      await grid.getByRole('columnheader', { name: '记账日期' }).waitFor()
      assert.equal(await grid.getAttribute('aria-rowcount'), '1')
      assert.equal(
        await grid.locator('.totals [data-field=dr]').innerText(),
        '300.00',
      )
      await btn('‹ 返回').click()
      await ready()
      await row(2).locator('[data-field=dr]').dblclick()
      await grid.getByRole('columnheader', { name: '记账日期' }).waitFor()
      await btn('‹ 返回').click()
      await grid.getByText('未指定客户', { exact: false }).first().waitFor()
      assert.equal(
        await row(2).locator('[data-field=dr]').getAttribute('aria-selected'),
        'true',
      )
      await levels.selectOption('exact2')
      await ready()
      assert.equal(await grid.getAttribute('aria-rowcount'), '1')
      assert.equal(await full(), before)
      await levels.selectOption('leaf')
      await ready()
      assert.equal(await grid.getAttribute('aria-rowcount'), '2')
    }
    await levels.selectOption('99')
    await ready()
    await btn('方向 + 余额').click()
    await ready()
    assert.equal((await headers()).length, 6)
    if (!real) {
      const credit = grid
        .locator('[data-row]')
        .filter({ hasText: '应付账款' })
        .locator('[data-field=closing]')
      assert.equal(await credit.innerText(), '-1,150.00')
      assert.doesNotMatch(await credit.getAttribute('class'), /negative/)
    }
    await btn('借正贷负').click()
    await ready()
    console.log(name, 'Task 7 通过', await grid.getAttribute('aria-rowcount'))
    await nav('序时账')
    await ready()
    assert.deepEqual(await headers(), [
      '勾选',
      '记账日期',
      '凭证字号',
      '会计科目',
      '摘要',
      '辅助项目',
      '借方金额',
      '贷方金额',
    ])
    assert.equal(await row(0).getByRole('checkbox').count(), 1)
    const count = () => grid.getAttribute('aria-rowcount')
    const field = (i, k) => row(i).locator('[data-field=' + k + ']')
    const clean = async () =>
      assert.doesNotMatch(await grid.innerText(), /(?:原文)?未拆分:/)
    if (real) assert.equal(await count(), '16195')
    await clean()
    await shots('序时账')
    if (!real) {
      await btn('列设置').click()
      await label('拆分会计科目').check()
      await label('项目').check()
      await ready()
      assert.deepEqual((await headers()).slice(3, 5), ['科目编码', '科目名称'])
      assert.ok((await headers()).includes('项目'))
      await grid
        .locator('[data-field="dim:项目"]')
        .filter({ hasText: '生产线' })
        .first()
        .waitFor({ state: 'attached' })
      await label('项目').uncheck()
      await label('拆分会计科目').uncheck()
      await p.keyboard.press('Escape')
      await label('摘要关键词').fill('货款')
      await p.locator('.grid:visible[aria-rowcount="4"]').waitFor()
      await label('摘要关键词').fill('货款 !冲销')
      await p.locator('.grid:visible[aria-rowcount="2"]').waitFor()
      for (const i of [0, 1])
        assert.equal(await field(i, 'memo').innerText(), '验收货款')
      await btn('列设置').click()
      await label('排除').fill('验收')
      await p
        .locator('.grid:visible[aria-rowcount="0"]')
        .waitFor({ state: 'attached' })
      await label('排除').fill('')
      await p.keyboard.press('Escape')
      await p.locator('.grid:visible[aria-rowcount="2"]').waitFor()
      await label('摘要关键词').fill('')
      await p
        .locator('.grid:visible[aria-rowcount="2"]')
        .waitFor({ state: 'hidden' })
      await field(0, 'entryMark').getByRole('checkbox').click()
      await row(0).locator('input:checked').waitFor()
      await row(0).getByRole('checkbox').click()
      await row(0).locator('input:not(:checked)').waitFor()
    }
    if (real) {
      await field(0, 'memo').click({ button: 'right' })
      await btn('查看原表来源').click()
      await p
        .getByText(/序时账.xlsx/)
        .first()
        .waitFor()
      await p.keyboard.press('Escape')
      await grid.focus()
      await p.keyboard.press('Control+End')
      await field(511, 'day').waitFor({ state: 'hidden' })
      await grid.evaluate((g) => {
        g.scrollTop = 506 * 30
      })
      await field(512, 'day').getByText(/2026/).waitFor()
      assert.match(await field(511, 'day').innerText(), /2026/)
      await grid.focus()
      await p.keyboard.press('Home')
      await ready()
    } else {
      await btn('金额').click()
      await label('金额条件').selectOption('abs')
      await label('最低金额').fill('1000000')
      await btn('应用').click()
      await ready()
      assert.equal(await count(), '4')
      assert.match(await grid.innerText(), /-1,200,000.00/)
      await field(0, 'memo').click()
      assert.ok((await row(0).boundingBox()).height > 30)
      await field(2, 'memo').click()
      assert.equal((await row(0).boundingBox()).height, 30)
      await btn('记账日期').click()
      await ready()
      await btn('凭证字号').click()
      await ready()
      assert.match((await headers()).join(''), /记账日期↑1凭证字号↑2/)
      assert.equal(await field(0, 'no').innerText(), '记-1')
      await btn('恢复原序').click()
      await ready()
      await btn('金额').click()
      await btn('清除金额').click()
      await ready()
    }
    await nav('科目明细账')
    await ready()
    assert.equal(await p.locator('.account-tree:visible').count(), 0)
    await btn('科目树').click()
    await p.locator('.account-tree:visible').waitFor()
    assert.equal(await p.locator('aside.small').count(), 1)
    await btn('科目树').click()
    await label('科目速切').fill(real ? '1002.01' : '11220101')
    await label('科目速切').press('Enter')
    await ready()
    assert.ok(!(await headers()).includes('科目编码'))
    const total = () => grid.locator('.totals [data-field=dr]').innerText()
    const dr = await total()
    await btn('按月小计').click()
    await ready()
    await grid.focus()
    await p.keyboard.press('End')
    await grid.locator('[data-row-kind=subtotal]').first().waitFor()
    assert.equal(await total(), dr)
    assert.equal(
      await grid.locator('[data-row-kind=subtotal] input').count(),
      0,
    )
    await shots('科目明细账')
    await nav('辅助账')
    await ready()
    await clean()
    await shots('辅助余额')
    if (real) {
      const match = grid
        .locator('[data-row]')
        .filter({ has: p.locator('[data-field=code]', { hasText: '1122' }) })
        .filter({ has: p.locator('[data-field=dr]', { hasText: /[1-9]/ }) })
        .first()
      const expected = await match.locator('[data-field=dr]').innerText()
      await match.locator('[data-field=dr]').dblclick()
      await grid.getByRole('columnheader', { name: '记账日期' }).waitFor()
      assert.equal(
        await total(),
        expected,
        '客户分录明细应包含挂项目的同一客户记录',
      )
      assert.doesNotMatch(
        await p.locator('.topbar').innerText(),
        /(原文)?未拆分:/,
      )
      await btn('‹ 返回').click()
      await ready()
    }
    await btn('辅助明细').click()
    await ready()
    await clean()
    await shots('辅助明细')
    if (!real) {
      await btn('跨科目汇总').click()
      await label('搜索辅助项').fill('远航机电')
      await label('辅助具体项').selectOption('远航机电')
      await grid.getByRole('columnheader', { name: '期末借方余额' }).waitFor()
      assert.equal(
        await grid.locator('.totals [data-field=closingDr]').innerText(),
        '850.00',
      )
      assert.equal(
        await grid.locator('.totals [data-field=closingCr]').innerText(),
        '850.00',
      )
    }
    console.log(name, 'Task 8 通过')
    await nav('凭证查阅')
    await btn('上一张').waitFor()
    assert.equal(await label('凭证年度').count(), 1, '缺少凭证年度级联选择')
    const paper = p.locator('.voucher-paper:visible')
    const num = label('凭证号')
    const period = label('凭证期间')
    const showNo = async (value) => {
      await num.click()
      await label('搜索凭证号').fill(value)
      await btn(value).click()
      await paper.waitFor()
    }
    await paper.waitFor()
    if (!real) {
      assert.equal(await label('翻页范围').locator('option').count(), 4)
      await label('凭证年度').selectOption('2026')
      await period.selectOption('202612')
      await paper.getByText(/期间 2026-12/).waitFor()
      await showNo('001')
      assert.match(await paper.innerText(), /记-001/)
      assert.equal(
        await paper.locator('tbody tr:first-child .dimension').count(),
        3,
      )
      await showNo('1')
      assert.match(await paper.innerText(), /记-1\s/)
      await period.selectOption('202613')
      await paper
        .getByText(/2026-13/)
        .first()
        .waitFor()
      assert.equal(await label('凭证字').inputValue(), '')
      for (const raw of ['202699', '2026-AA', '202612']) {
        await period.selectOption(raw)
        await paper
          .getByText(
            new RegExp('期间 ' + raw.replace(/^2026([0-9]{2})$/, '2026-$1')),
          )
          .waitFor()
        assert.equal(await period.inputValue(), raw)
      }
      await showNo('001')
      await label('整张勾选').click()
      await paper.locator('input:checked').waitFor()
      await label('审计标签').selectOption('疑点')
      await paper
        .locator('select option:checked')
        .filter({ hasText: '疑点' })
        .waitFor({ state: 'attached' })
      await btn('审计备注').click()
      await label('凭证备注').fill('核对回款')
      await btn('保存并勾选').click()
      await btn('下一张').click()
      await paper.getByText('记-1', { exact: true }).waitFor()
      await btn('上一张').click()
      await paper.getByText('记-001', { exact: true }).waitFor()
      assert.equal(await label('审计标签').inputValue(), '疑点')
      await btn('审计备注').click()
      assert.equal(await label('凭证备注').inputValue(), '核对回款')
      await p.keyboard.press('Escape')
    } else {
      await num.click()
      await btn('加载更多').click()
      await p.locator('.voucher-list .digits').nth(100).waitFor()
      await p.keyboard.press('Escape')
      await period.selectOption('202606')
      await paper.getByText(/期间 2026-06/).waitFor()
      await showNo('287')
      assert.equal(await paper.locator('tbody tr').count(), 239)
      await period.selectOption('202601')
      await paper.getByText(/期间 2026-01/).waitFor()
      await showNo('1')
    }
    await shots('仿真凭证')
    if (real)
      assert.equal(
        await paper.locator('tbody tr:nth-child(2) .dimension').count(),
        2,
        '已拆出的客户名称与编码应只显示一次',
      )
    await btn('显示偏好').click()
    await label('数字字体').selectOption('Times New Roman')
    for (const tag of ['tbody', 'tfoot']) {
      const font = await paper
        .locator(tag + ' .amount')
        .first()
        .evaluate((el) => [
          getComputedStyle(el).fontFamily,
          getComputedStyle(el).fontSize,
        ])
      assert.match(font[0], /Times New Roman/)
      assert.equal(font[1], '15px')
    }
    await label('数字字体').selectOption('Microsoft YaHei UI')
    await p.keyboard.press('Escape')
    assert.match(await paper.innerText(), /人民币（大写）/)
    await nav('序时账')
    await ready()
    if (!real) {
      await btn('金额').click()
      await label('金额条件').selectOption('signed_pair')
      await p
        .getByRole('spinbutton', { name: '金额', exact: true })
        .fill('1200000')
      await btn('应用').click()
      await ready()
      await btn('记账日期').click()
      await ready()
      await btn('凭证字号').click()
      await ready()
    }
    await field(1, 'no').dblclick()
    await paper.locator('.source').waitFor({ timeout: 30000 })
    assert.equal(await paper.locator('tbody tr:nth-child(2).source').count(), 1)
    if (!real) {
      await p.getByText('筛选结果第 1 / 2 张', { exact: true }).waitFor()
      for (const scope of ['同科目', '同客商', '全账顺序', '筛选结果']) {
        await label('翻页范围').selectOption({ label: scope })
        const position = p.getByText(new RegExp(scope + '第 '))
        await position.waitFor()
        const index = Number((await position.innerText()).match(/第 (\d+)/)[1])
        await btn('下一张').click()
        await p
          .getByText(new RegExp(scope + '第 ' + (index + 1) + ' /'))
          .waitFor()
        await btn('上一张').click()
        await p.getByText(new RegExp(scope + '第 ' + index + ' /')).waitFor()
        await paper.getByText('记-1', { exact: true }).waitFor()
      }
      await btn('下一张').click()
      await paper.getByText('记-2', { exact: true }).waitFor()
      assert.equal(await paper.locator('.source').count(), 1)
      await p.keyboard.press('PageUp')
      await paper.getByText('记-1', { exact: true }).waitFor()
    }
    await shots('凭证来源高亮')
    await paper.locator('.source .voucher-account').dblclick()
    await ready()
    await btn('‹ 返回').click()
    await paper.locator('.source').waitFor()
    if (!real) {
      await btn('下一张').click()
      await paper.getByText('记-2', { exact: true }).waitFor()
      await btn('上一张').click()
      await paper.getByText('记-1', { exact: true }).waitFor()
    }
    await btn('‹ 返回').click()
    await ready()
    if (!real) {
      await btn('金额').click()
      await btn('清除金额').click()
      await ready()
      await btn('恢复原序').click()
      await ready()
      await label('摘要关键词').fill('长凭证')
      await label('摘要关键词').press('Enter')
      await ready()
      await field(1, 'no').dblclick()
      await paper.locator('.source').waitFor()
      assert.equal(await paper.locator('tbody tr').count(), 100)
      assert.equal(await paper.locator('.dimension').count(), 300)
      await shots('长凭证')
      await btn('收起全部辅助').click()
      assert.equal(await paper.locator('.dimension').count(), 0)
      await btn('展开全部辅助').click()
      assert.equal(await paper.locator('.dimension').count(), 300)
      await btn('外币 / 数量').click()
      assert.match(await paper.innerText(), /数量/)
    }
    if (!real) {
      await btn('‹ 返回').click()
      await ready()
      await label('摘要关键词').fill('专项抽查')
      await label('摘要关键词').press('Enter')
      await ready()
      await field(0, 'no').dblclick()
      for (let n = 1; n <= 30; n++) {
        await p
          .getByText('筛选结果第 ' + n + ' / 30 张', { exact: true })
          .waitFor()
        assert.equal(await paper.locator('.source').count(), 1)
        assert.equal(
          await paper.locator('.paper-caption b').innerText(),
          '记-' + n,
        )
        if (n < 30) await btn('下一张').click()
      }
      assert.ok(await btn('下一张').isDisabled())
    }
    console.log(name, 'Task 9 通过')
    await p.close()
  }
  assert.deepEqual(errors, [])
  console.log('控制台错误', errors.length)
} catch (e) {
  if (p && !p.isClosed()) {
    if (name === '合成')
      console.log((await p.locator('body').innerText()).slice(0, 760))
    await p.screenshot({ path: join(dir, name + '-失败.png') })
  }
  if (name === '合成') console.log(errors)
  throw e
} finally {
  await edge?.close()
  app.kill()
  await desktop?.close()
  await server.close()
  verifyCopies()
}
