// 使用独立的 WebView2 实例和临时合成账套。
import { output, connect } from './桌面环境.js'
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
  await btn('疑似重复').click()
  await btn('下一页').click()
  await page.getByText('本页 1 项', { exact: false }).first().waitFor()
  await page.locator('tbody tr').first().waitFor()
  assert.equal(await page.locator('tbody tr').count(), 1)
  await page.locator('tbody tr').first().dblclick()
  await p.locator('dialog summary').click()
  await btn('下页分录').click()
  await p
    .getByText(/分录 123 /)
    .first()
    .waitFor()
  await btn('上页分录').click()
  await p
    .getByText(/分录 19 /)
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
  await page.locator('summary').filter({ hasText: '选择分母' }).click()
  for (const k of ['营业收入', '资产合计'])
    await page.getByLabel(k, { exact: true }).check()
  const row = page.locator('tbody tr').filter({ hasText: '管理费用' }).first()
  await row.waitFor()
  await page.locator('th').filter({ hasText: '占资产总额' }).first().waitFor()
  const cells = await row.locator('td').allTextContents()
  assert.doesNotMatch(cells[1] + cells[3], /\d/)
  assert.equal(cells[2], '4.00%')
  assert.equal(
    cells[2],
    cells[
      await page
        .locator('thead tr')
        .last()
        .locator('th')
        .evaluateAll((xs) =>
          xs
            .map((x) => x.textContent.trim())
            .findLastIndex((x) => x.endsWith('占营业收入')),
        )
    ],
  )
  console.log('Y08 Y09 通过')
  await nav('收入成本分析')
  await page.getByLabel('比较方式').selectOption({ label: '多年度比较' })
  const annual = page.locator('tr.summary').last()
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
  assert.deepEqual(errors, [])
  console.log('控制台错误 0')
} finally {
  await browser?.close()
  app.kill()
}
