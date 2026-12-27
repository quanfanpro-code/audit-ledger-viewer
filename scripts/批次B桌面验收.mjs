// 使用独立的 WebView2 实例和临时合成账套。
import { output, connect } from './桌面环境.js'
import { pickFiles } from './实账副本.js'
import { writeFileSync } from 'node:fs'
import { chromium } from 'playwright-core'
import { createServer } from 'node:net'
import { spawn } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { resolve } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import assert from 'node:assert/strict'

function sample(path) {
  const db = new DatabaseSync(path)
  db.exec(`BEGIN;
    INSERT INTO sources(id,file,sheet) VALUES(1,'合成','表');
    INSERT OR REPLACE INTO config VALUES('无余额表按零推算','1');`)
  const add = db.prepare(
    "INSERT INTO entries(k,p,rawp,day,word,no,v,code,name,memo,dr,cr,dims,main,party,qty,unit,price,fx,src,line,extra) VALUES('J',?,?,?,'记',?,?,?,?,'测试',?,?,?,? ,?,'','','','',1,?,'')",
  )
  let line = 0
  function put(p, no, code, name, d, c, person = '') {
    const raw = String(p)
    add.run(
      p,
      raw,
      raw.slice(0, 4) + '-' + raw.slice(4) + '-01',
      String(no),
      raw + '-' + no,
      code,
      name,
      d * 10000,
      c * 10000,
      person ? '客户:' + person : '',
      person,
      person,
      ++line,
    )
  }
  for (const y of [2024, 2026]) {
    const p = y * 100 + 1
    put(p, 1, '1122', '应收账款', 100, 0, '001 甲')
    put(p, 1, '600101', '主营业务收入', 0, 100)
    put(p, 2, '6602', '管理费用', y === 2024 ? 5 : 10, 0)
    put(p, 2, '1002', '银行存款', 0, y === 2024 ? 5 : 10)
    put(p, 3, '6401', '主营业务成本', 30, 0)
    put(p, 3, '1002', '银行存款', 0, 30)
  }
  put(202601, 4, '1221', '其他应收款', 0, 40, '001 甲')
  put(202601, 4, '1002', '银行存款', 40, 0)
  put(202602, 1, '600101', '主营业务收入', 0, 150)
  put(202602, 2, '600102', '主营业务收入', 30, 0)
  put(202602, 3, '1002', '银行存款', 120, 0)
  put(202412, 9, '1122', '应收账款', 1, 0, '001 旧名')
  for (let i = 0; i < 105; i++) put(202601, 8, '1002', '银行存款', 1, 0)
  put(202412, 10, '6001', '主营业务收入', 0, 0)
  db.exec(`insert into closing(id,amt,why,manual) select id,0,'结转待核',0 from entries where code='600102';
    INSERT INTO flows SELECT * FROM monthly;
    INSERT INTO allocation VALUES('202601-1',7,8,1000000,-1000000,'自动',0);
    INSERT INTO issues(p,item,result,code,v,src,line,rawp,status,group_key,raw_period,evidence)
    VALUES(202501,'辅助跨年衔接','名称变化','1122','',1,1,'202501','待核实','衔接','202501',json_object('from',202412,'prior','客户:001 旧名','current','客户:002 新名'));`)
  const issue = db.prepare(
    "INSERT INTO issues(p,item,result,code,v,src,line,rawp,status,group_key,raw_period,evidence) VALUES(202601,'疑似重复','重复','1002','202601-8',1,1,'202601','待核实',?,'202601',json_object('object',19,'memberCount',105))",
  )
  for (let i = 0; i < 101; i++) issue.run(String(i))
  db.exec('COMMIT')
  db.close()
}
const server = createServer()
await new Promise((ok) => server.listen(0, '127.0.0.1', ok))
const port = server.address().port
await new Promise((ok) => server.close(ok))
const app = spawn(resolve(process.argv[2]), [], {
  windowsHide: true,
  stdio: 'ignore',
  env: {
    ...process.env,
    WEBVIEW2_USER_DATA_FOLDER: resolve(output, 'webview'),
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=' + port,
  },
})
let browser
const errors = []
try {
  const url = 'http://127.0.0.1:' + port
  for (let i = 0; i < 150; i++) {
    if (
      await fetch(url + '/json/version')
        .then((r) => r.ok)
        .catch(() => false)
    )
      break
    await delay(100)
  }
  browser = await connect(chromium, url)
  const p = browser.contexts()[0].pages()[0]
  p.setDefaultTimeout(6500)
  p.on('pageerror', (e) => errors.push(String(e)))
  p.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text())
  })
  await p.locator('nav').waitFor()
  const call = (op, a = {}) =>
    p.evaluate(
      ([op, a]) => window.__TAURI_INTERNALS__.invoke('ledger', { op, a }),
      [op, a],
    )
  const book = await call('new', { dir: output, name: '批次验证' })
  sample(book.path)
  await p.reload()
  const nav = (s) =>
    p.locator('nav').getByRole('button', { name: s, exact: true }).click()
  const btn = (s) => p.getByRole('button', { name: s, exact: true }).first()
  const page = p.locator('.stage:visible').last()
  await nav('月度分析')
  await btn('经营趋势').click()
  const data = p
    .locator('.monthly.trend')
    .locator('[data-period="202602"] [data-value]')
  await data.first().waitFor()
  await data
    .nth(2)
    .filter({ hasText: /%|无法计算/ })
    .waitFor()
  assert.equal(await data.first().getAttribute('data-value'), '')
  assert.equal(await data.nth(2).textContent(), '无法计算')
  console.log('R09 通过')
  const db = new DatabaseSync(book.path)
  db.exec("UPDATE closing SET why='人工确认',manual=1,amt=300000")
  db.close()
  await p.reload()
  await nav('勾稽体检')
  await page.getByText('需要你核实', { exact: true }).waitFor()
  await btn('疑似重复').click()
  assert.equal(await btn('待核实').getAttribute('aria-pressed'), 'true')
  await btn('下一页').click()
  await page.getByText('本页 1 项', { exact: false }).first().waitFor()
  await page.locator('tbody tr').first().waitFor()
  assert.equal(await page.locator('tbody tr').count(), 1)
  await btn('核对依据').click()
  await p.locator('dialog summary').click()
  await btn('下页分录').click()
  await p
    .getByText(/分录 123\s/)
    .first()
    .waitFor()
  await btn('上页分录').click()
  await p
    .getByText(/分录 19\s/)
    .first()
    .waitFor()
  await call('config', { 单位: '合成' })
  await btn('下页分录').click()
  await page
    .getByText(/账套已更新/)
    .first()
    .waitFor()
  await p.locator('dialog[open]').waitFor({ state: 'hidden' })
  await page.locator('tbody tr').first().waitFor()
  console.log('Y12 通过')
  await btn('返回总览').click()
  await btn('辅助跨年衔接').click()
  await page.locator('tbody tr').first().dblclick()
  await btn('本年查明细').waitFor()
  await btn('上年查明细').click()
  await p
    .locator('.panel:visible input')
    .filter({ visible: true })
    .first()
    .waitFor()
  await p.locator('.grid:visible').first().waitFor()
  await p.locator('.grid:visible[aria-rowcount="1"]').first().waitFor()
  await p.getByRole('tab').filter({ hasText: '旧名' }).first().waitFor()
  await p.getByRole('tab').filter({ hasText: '勾稽体检' }).first().click()
  await page.locator('tbody tr').first().dblclick()
  await btn('本年查明细').click()
  await p.getByRole('tab').filter({ hasText: '新名' }).first().waitFor()
  console.log('Y11 通过')
  await nav('往来重分类')
  const enabled = p.getByLabel('本年度全局应用重分类')
  assert.ok(!(await enabled.isChecked()))
  await p.getByLabel('跨页全选').check()
  await btn('批量修改及预览').click()
  await p
    .locator('dialog .pair')
    .filter({ hasText: '每户金额' })
    .locator('input')
    .fill('20')
  await btn('变更预览').click()
  await btn('确认应用').click()
  await p
    .locator('.stage:visible')
    .getByText(/已应用 ·/)
    .first()
    .waitFor()
  assert.ok(await enabled.isChecked())
  const r = await call('reports', { from: 202601, to: 202602, readOnly: true })
  assert.ok(
    r.detail.some(
      (x) => x.manual && x.id[2] === '客户:001 甲' && x.amount === '20.00',
    ),
  )
  console.log('Y06 R08 通过')
  await nav('财务分析')
  await nav('期间费用分析')
  await page.locator('summary').filter({ hasText: '高级分母' }).click()
  await page.getByLabel('资产合计', { exact: true }).check()
  const row = page.locator('tbody tr').filter({ hasText: '管理费用' }).first()
  await row.waitFor()
  await page.locator('th').filter({ hasText: '占资产总额' }).first().waitFor()
  const cells = await row.locator('td').allTextContents()
  const headers = await page
    .locator('thead tr')
    .last()
    .locator('th')
    .allTextContents()
  const index = (suffix) => {
    const j = headers.findLastIndex((h) => h.endsWith(suffix))
    assert.ok(j > 0, suffix)
    return j
  }
  assert.doesNotMatch(cells[index('增减额')] + cells[index('变动率')], /\d/)
  assert.equal(cells[index('占营业收入')], '4.00%')
  assert.equal(cells[index('内部结构占比')], '100.00%')
  assert.doesNotMatch(headers.join(' '), /贡献占比|费用增减额/)
  console.log('Y08 Y09 通过')
  await nav('收入成本分析')
  await page.getByLabel('比较方式').selectOption({ label: '多年度比较' })
  const annual = page.locator('table').first().locator('tr.summary').last()
  await annual.waitFor()
  assert.equal(await annual.locator('td').last().textContent(), '—')
  console.log('Y10 通过')
  const rev = (await call('info')).revision
  await nav('对方科目分析')
  await btn('分配明细').click()
  await page.locator('input[type=radio]').first().check()
  await btn('人工拆分').click()
  await btn('添加分配').click()
  await page.getByPlaceholder('金额', { exact: true }).fill('100')
  await btn('核验并保存').click()
  await btn('添加分配').waitFor({ state: 'hidden' })
  assert.equal((await call('info')).revision, rev + 1)
  await p.getByRole('tab').filter({ hasText: '收入成本分析' }).first().click()
  await annual.waitFor()
  console.log('Y07 通过')
  await call('new', { dir: output, name: '核实演示' })
  await p.reload()
  await p.locator('nav').waitFor()
  console.log(output)
  const journal = [
    '公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额',
  ]
  const balance = [
    '公司,账簿,期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额',
  ]
  for (const period of ['202512', '202601']) {
    const opening = period === '202512' ? 0 : 25000
    const prefix = '演示单位,主账,' + period + ','
    for (let i = 0; i <= 500; i++) {
      const head = prefix + period + '10,记,' + (i + 10) + ','
      const amount = i ? 1 : 12345.6789
      for (let k = 0; k < (i ? 1 : 2); k++) {
        journal.push(
          head + '1002,银行存款,收款,' + amount + ',0',
          head + '1122,应收账款,收款,0,' + amount,
        )
      }
    }
    balance.push(
      prefix +
        '1002,银行存款,' +
        opening +
        ',25191.3578,0,' +
        (opening + 25191.3578),
      prefix +
        '1122,应收账款,' +
        -opening +
        ',0,25191.3578,' +
        (-opening - 25191.3578),
    )
  }
  const files = [journal, balance].map((lines, i) => {
    const file = i ? '余额表.csv' : '序时账.csv'
    const path = resolve(output, file)
    writeFileSync(path, '\ufeff' + lines.join('\n'))
    return { file, path }
  })
  await btn('账套菜单').click()
  const card = p.getByRole('dialog', { name: '识别确认卡' })
  await pickFiles(
    async () => {
      await btn('导入前强制预览').click()
      await card.waitFor({ timeout: 30000 })
      return card
        .locator('.file-tree strong')
        .evaluateAll((nodes) => nodes.map((n) => ({ file: n.textContent })))
    },
    files,
    app.pid,
  )
  if (await btn('确认导入').isDisabled())
    await card
      .getByText(/先导入查账/)
      .locator('input')
      .check()
  await card.getByRole('button', { name: /试算待处理/ }).click()
  const trial = await card.locator('.trial').innerText()
  for (const text of [
    '借贷差额',
    '1,004',
    '25,191.3578',
    '2025年12月 记-10',
    '疑似重复 4 组',
    '不是导入报错',
  ])
    assert.ok(trial.includes(text), trial.slice(0, 500))
  assert.doesNotMatch(trial, /\[\]|\[2025/)
  const shot = async (name) => {
    const clipped = await p
      .locator('.audit-home button:visible,.audit-actions button:visible')
      .evaluateAll((nodes) =>
        nodes
          .filter((n) => n.scrollWidth > n.clientWidth + 1)
          .map((n) => n.textContent),
      )
    assert.deepEqual(clipped, [])
    await p.mouse.move(1, 1)
    await p.screenshot({ path: resolve(output, name + '.png') })
  }
  await shot('1-识别确认卡')
  await btn('确认导入').click()
  await btn('查看勾稽体检').click()
  const badge = p.locator('nav button[aria-label="勾稽体检"] i')
  await badge.getByText('6', { exact: true }).waitFor()
  await btn('跨年衔接').waitFor()
  assert.match(await page.innerText(), /2,008/)
  await shot('2-体检总览')
  await page
    .locator('tr')
    .filter({ hasText: '跨年衔接' })
    .getByRole('button', { name: '去核实' })
    .click()
  await btn('查上年').waitFor()
  assert.match(await page.innerText(), /25,191.3578/)
  await shot('3-待核实明细')
  await btn('标为已核实').click()
  await btn('确定').click()
  await badge.getByText('5', { exact: true }).waitFor()
  await page.getByLabel('全选本页').check()
  await btn('批量标为已核实').click()
  await btn('年初重分类已确认').click()
  await btn('确定').click()
  await badge.getByText('4', { exact: true }).waitFor()
  await btn('已核实').click()
  await page.getByText('年初重分类已确认', { exact: true }).waitFor()
  await shot('4-已核实')
  await page.getByLabel('全选本页').check()
  await btn('批量撤销').click()
  await badge.getByText('6', { exact: true }).waitFor()
  for (const item of ['跨年衔接', '疑似重复']) {
    await btn('返回总览').click()
    await btn(item).click()
    await btn('标为已核实').waitFor()
    if (item === '疑似重复') {
      assert.doesNotMatch(await page.innerText(), /\[2025/)
      await btn('查凭证').click()
      await p.locator('.voucher-paper:visible tbody tr').first().waitFor()
      assert.equal(
        await p.locator('.voucher-paper:visible tbody tr').count(),
        4,
      )
      await p.getByRole('tab').filter({ hasText: '勾稽体检' }).first().click()
      await btn('核对依据').click()
      await p.locator('dialog summary').click()
      await p
        .locator('dialog')
        .getByText(/收款.*12,345.6789/)
        .first()
        .waitFor()
      await p.keyboard.press('Escape')
    }
    await page.getByLabel('全选本页').check()
    await btn('批量标为已核实').click()
    await btn('确定').click()
    await page.getByText(/没有待核实/).waitFor()
  }
  await badge.waitFor({ state: 'detached' })
  await btn('返回总览').click()
  await page
    .getByText(/全部待处理事项已核实清零/)
    .first()
    .waitFor()
  assert.equal((await call('auditOverview')).acked, 6)
  await btn('疑似重复').click()
  await btn('撤销').click()
  await badge.getByText('1', { exact: true }).waitFor()
  await btn('待核实').click()
  await btn('标为已核实').click()
  await btn('经核对非重复').click()
  await page.getByLabel('核实备注（选填）').fill('')
  await btn('确定').click()
  await badge.waitFor({ state: 'detached' })
  console.log('识别确认卡、核实与撤销、角标归零通过')
  assert.deepEqual(errors, [])
  console.log('控制台错误 0')
} finally {
  await browser?.close()
  app.kill()
}
