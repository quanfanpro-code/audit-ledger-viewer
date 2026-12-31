const dialog =
  "import sys,time,win32gui as w,win32process as proc,win32con as con,os\npid=int(sys.argv[1])\nassert not os.path.exists(sys.argv[2])\nfor _ in range(100):\n wins=[]\n w.EnumWindows(lambda h,_:wins.append(h) if proc.GetWindowThreadProcessId(h)[1]==pid and w.GetClassName(h)=='#32770' and w.IsWindowVisible(h) else None,None)\n for h in wins:\n  kids=[]\n  w.EnumChildWindows(h,lambda c,_:kids.append(c) if w.GetClassName(c)=='Edit' and w.IsWindowVisible(c) else None,None)\n  for c in kids:\n   if '财务分析' in w.GetWindowText(c) or w.GetDlgCtrlID(c)==1001:\n    w.SendMessage(c,con.WM_SETTEXT,0,sys.argv[2])\n    w.PostMessage(h,con.WM_COMMAND,1,w.GetDlgItem(h,1))\n    sys.exit(0)\n time.sleep(.1)\nraise Exception('未找到验收程序的保存对话框')"
// 使用阶段 A 的调试程序。真实账和截图只存入系统临时目录。
import {
  runs,
  executable,
  importReal,
  verifyCopies,
  pickFiles,
} from './实账副本.js'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { chromium } from 'playwright-core'
import { createServer } from 'vite'
import { spawn, execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { join } from 'node:path'
import { tmpdir, homedir } from 'node:os'
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs'
import { DatabaseSync } from 'node:sqlite'
import { setTimeout as delay } from 'node:timers/promises'
import assert from 'node:assert/strict'
const dir = mkdtempSync(join(tmpdir(), '阶段C-'))
console.log(dir)
const portUI = process.argv.includes('--125') ? 5177 : 5176
const server = await createServer({
  server: { port: portUI, strictPort: true, hmr: false, watch: null },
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
  page.on('pageerror', (e) => errors.push(e.stack ?? String(e)))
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
    put(opts.credit || '2202', opts.creditName || '应付账款', 0, amount, true)
  }
  pair('202512', '1', 0, { code: '1122', name: '应收账款', none: true })
  pair('202512', '2', 0, { code: '112201', name: '国内客户', none: true })
  pair('202601', '2', 1200000, {
    memo: '大额销售' + '长期工程合同进度款'.repeat(8),
  })
  pair('202601', '1', -1200000, { memo: '大额红字' })
  pair('202601', '3', 300, { none: true })
  pair('202612', '001', 600, { memo: '验收货款' })
  pair('202612', '1', 100)
  pair('202613', '1', 50, { word: '' })
  pair('202699', '1', 30)
  pair('2026-AA', '9', 20)
  for (let i = 0; i < 50; i++) pair('202612', '100', 1, { memo: '长凭证' + i })
  for (let i = 0; i < 30; i++)
    pair('202602', String(i + 1), i % 2 ? 100 : -100, { memo: '专项抽查' })
  for (let y = 2023; y <= 2026; y++)
    for (let m = 1; m <= (y === 2024 ? 9 : 12); m++) {
      const raw = String(100 * y + m)
      pair(raw, '901', (y - 2020) * 1000 + m, {
        code: '1002',
        name: '银行存款',
        credit: '6001',
        creditName: '主营业务收入',
      })
      pair(raw, '902', 400 + m, {
        code: '6401',
        name: '主营业务成本',
        credit: '1002',
        creditName: '银行存款',
      })
      pair(raw, '903', y === 2026 && m === 8 ? 750000 : 100, {
        code: '6602',
        name: '管理费用',
        credit: '1002',
        creditName: '银行存款',
      })
    }
  pair('202601', '991', 100, { code: '1221', name: '其他应收款' })
  pair('202610', '992', -120, {
    code: '11220102',
    name: '预收工程款',
    credit: '1002',
    creditName: '银行存款',
  })
  pair('202612', '999', 72078, {
    code: '6001',
    name: '主营业务收入',
    credit: '4103',
    creditName: '本年利润',
    memo: '结转',
  })
  db.exec(
    "insert into closing(id,amt,why,manual) select id,dr,'人工确认',1 from entries where no='999' and code='6001'",
  )
  db.exec(
    "insert into issues(p,item,result,code,v,src,line,rawp,status,group_key,raw_period,dr_delta,cr_delta,evidence) values(202601,'账表发生核对','借差 20.0000 贷差 0.0000','11220101','',1,1,'202601','有差异','差异1','202601',200000,0,json_object('refDr',200001,'bookDr',1,'refCr',0,'bookCr',0))",
  )
  db.exec('INSERT INTO flows SELECT * FROM monthly;COMMIT')
  db.close()
}

try {
  const { Stage } = await server.ssrLoadModule('/src/Stage.tsx')
  for (const [name, initialTab] of [
    ['往来重分类'],
    ['月间分析'],
    ['财务报表', '科目映射'],
    ['财务报表', '资产负债表'],
    ['财务报表', '利润表'],
  ]) {
    const markup = renderToStaticMarkup(
      createElement(Stage, { name, initialTab, periods: [] }),
    )
    assert.match(markup, /当前账套尚无期间数据，请先导入原账/)
  }
  console.log('空账套五个入口通过')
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
      ([cmd, args]) => {
        const t = window.__TAURI_INTERNALS__
        if (cmd === 'save_table')
          args.progress = '__CHANNEL__:' + t.transformCallback(() => {})
        return t.invoke(cmd, args)
      },
      [cmd, args],
    )
  const call = (op, a = {}) => invoke('ledger', { op, a })
  edge = await chromium.launch({ channel: 'msedge', headless: true })
  console.log('启动', performance.now())
  for (const real of runs) {
    name = real ? '实账' : '合成'
    const book = await call('new', { dir, name })
    const batch = process.argv.includes('--batch')
    if (batch) {
      const files = [
        [
          '序时账',
          '公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额\n甲,主,202601,2026-01-02,记,1,00101,应收甲,测试,100.0001,0\n甲,主,202602,2026-02-02,记,2,00101,应收甲,测试,100,0',
        ],
        [
          '科目余额表',
          '公司,账簿,期间,科目编码,科目名称,年初余额,借方发生额,贷方发生额,期末余额\n甲,主,202602,001,应收账款,0,250.0001,0,250.0001\n甲,主,202602,00101,应收甲,0,220.0001,0,220.0001\n甲,主,202602,2202,应付账款,0,0,100,-100\n甲,主,202602,002,收入,0,0,150.0001,-150.0001',
        ],
      ].map(([kind, body]) => {
        const file = kind + '.csv',
          path = join(dir, file)
        writeFileSync(path, '\ufeff' + body)
        return { path, file }
      })
      const cards = await pickFiles(call, files, app.pid)
      for (const card of cards)
        if (card.file.includes('余额')) card.cumulative = true
      const trial = await call('preview', { cards, review: true })
      if (trial.error) throw Error(trial.error)
      await call('commit', { key: '补新', defer: true, auto: false })
    } else if (real) await importReal(call, dir, app.pid)
    else {
      synthetic(book.path)
      if (process.argv.includes('--cases')) {
        const db = new DatabaseSync(book.path)
        db.exec(`UPDATE entries SET dims='原文未拆分:甲' WHERE code='1002' AND p=202601;
        INSERT INTO issues(p,rawp,raw_period,item,status,result,code,group_key) VALUES(202699,'2026-AA','2026-AA','调整期核验','待核实','原始调整期','11220101','AA');
        INSERT INTO pending(kind,summary,reason,original_key,tag,note) VALUES('分录','原分录','签名改变','旧记录','待复核','合同编号三');`)
        db.close()
      }
    }
    const summary = await call('startup')
    console.log(name, summary.start, summary.end)
    if (real) {
      assert.equal(summary.start, 202601)
      assert.equal(summary.end, 202612)
    }
    p = await edge.newPage({
      viewport: process.argv.includes('--125')
        ? { width: 1536, height: 800 }
        : { width: 1280, height: 640 },
      deviceScaleFactor: process.argv.includes('--125') ? 1.25 : 1.5,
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
    await p.goto('http://localhost:' + portUI)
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
    const shots = async (title, split = false) => {
      await p.mouse.move(0, 0)
      if (process.argv.includes('--quick')) return
      for (const theme of ['浅色', '深色']) {
        if (theme === '深色') await btn('深色模式').evaluate((b) => b.click())
        await delay(160)
        assert.equal(
          await p.locator('.error:visible,.fault:visible').count(),
          0,
          title + ' 出现错误',
        )
        assert.equal(
          await p.locator('html').getAttribute('data-theme'),
          theme === '深色' ? '深色' : '经典蓝',
        )
        if (/报表|资产负债表|利润表|映射-|体检|结构分析/.test(title)) {
          const bad = await p
            .locator('main.front td:nth-child(2):visible')
            .evaluateAll(
              (cells) =>
                cells.filter((c) => {
                  const style = getComputedStyle(c)
                  return (
                    style.color === style.backgroundColor ||
                    style.color === 'rgba(0, 0, 0, 0)'
                  )
                }).length,
            )
          assert.equal(bad, 0, title + ' 第二列不可读')
        }
        if (!split && (await grid.count())) {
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
      await btn('浅色模式').evaluate((b) => b.click())
    }
    await ready()

    const py = join(
      homedir(),
      'AppData/Local/Programs/Python/Python314/python.exe',
    )
    const exportAndCheck = async (sheet, test) => {
      const path = join(dir, sheet + '.xlsx')
      await page.getByRole('button', { name: '导出 XLSX', exact: true }).click()
      await promisify(execFile)(
        py,
        ['-X', 'utf8', '-c', dialog, String(app.pid), path],
        { windowsHide: true },
      )
      await page.getByText('已导出 ' + path, { exact: false }).waitFor()
      await promisify(execFile)(
        py,
        [
          '-X',
          'utf8',
          '-c',
          'import openpyxl,sys\nw=openpyxl.load_workbook(sys.argv[1])\ns=w[sys.argv[2]]\n' +
            test,
          path,
          sheet,
        ],
        { windowsHide: true },
      )
    }
    const page = p.locator('.stage:visible').first()
    if (process.argv.includes('--cases')) {
      const { verify } = await import('./批次二反例.mjs')
      await verify({
        book,
        DatabaseSync,
        p,
        call,
        nav,
        btn,
        page,
        label,
        ready,
        dir,
        py,
        dialog,
        pid: app.pid,
      })
      await p.close()
      continue
    }
    if (batch) {
      const checks = []
      const test = async (id, fn) => {
        try {
          await fn()
          console.log(id, '通过')
        } catch (e) {
          console.log(id, String(e).slice(0, 300))
          checks.push(id)
        }
      }
      await test('R01', async () => {
        assert.equal(await grid.locator('.balanced').count(), 0)
        assert.match(
          await grid.innerText(),
          /上下级科目金额不一致/,
          await grid.innerText(),
        )
        assert.match(await grid.innerText(), /30.00/)
      })
      await test('R04/Y16', async () => {
        const dr = grid.locator('[data-row="0"] [data-field=dr]')
        await dr.click()
        await grid
          .locator('[data-row="2"] [data-field=cr]')
          .click({ modifiers: ['Control'] })
        await p.keyboard.press('Control+Shift+c')
        await delay(150)
        assert.deepEqual(
          (await p.evaluate(() => navigator.clipboard.readText())).split(
            /\r?\n/,
          ),
          ['借方发生\t贷方发生', '250.0001\t', '\t100.00'],
        )
        assert.match(
          await p.locator('main.front').innerText(),
          /最小.*100.*最大.*250|最大.*250.*最小.*100/,
        )
      })
      await test('Y15', async () => {
        await label('定位大类').selectOption({ label: '资产' })
        assert.doesNotMatch(
          await p.locator('main.front').innerText(),
          /无该类科目/,
        )
      })
      await test('R03', async () => {
        await btn('方向 + 余额').click()
        await ready()
        await grid.locator('[data-row="2"] [data-field=closing]').click()
        const path = join(dir, '贷方.xlsx')
        await p.evaluate(() => {
          const invoke = window.ledgerInvoke
          window.__TAURI_INTERNALS__.invoke = (cmd, args) => {
            if (cmd === 'save_table') window.net = args.a.net
            return invoke(cmd, args)
          }
        })
        await btn('导出 XLSX').click()
        await promisify(execFile)(
          py,
          ['-X', 'utf8', '-c', dialog, String(app.pid), path],
          { windowsHide: true },
        )
        await p.waitForFunction(() => window.net !== undefined, null, {
          timeout: 1500,
        })
        assert.equal(await p.evaluate(() => window.net), true)
        await p.waitForFunction(async () =>
          document.querySelector('main.front')?.innerText.includes('已导出'),
        )
        await promisify(execFile)(py, [
          '-c',
          'import sys,openpyxl; s=openpyxl.load_workbook(sys.argv[1],data_only=True).active; assert any(r[0]==-100 for r in s.values)',
          path,
        ])
      })
      await nav('勾稽体检')
      await test('R02', async () => {
        await page
          .getByRole('button', { name: '账表发生核对', exact: true })
          .click()
        const headers = await page.locator('thead th').allTextContents()
        assert.deepEqual(
          headers.slice(3, 9),
          '余额表借方 余额表贷方 序时账借方 序时账贷方 借方差额 贷方差额'.split(
            ' ',
          ),
        )

        await page
          .locator('tr')
          .filter({ hasText: '00101' })
          .filter({ hasText: '202602' })
          .first()
          .dblclick()
        const cmp = page.locator('.compare-check')
        assert.match(await cmp.innerText(), /200\.0001[\s\S]*220\.0001/)
        const sides = await cmp.locator('article').allTextContents()
        assert.match(sides[0], /序时账\.csv/)
        assert.match(sides[1], /科目余额表\.csv/)
        assert.match(await page.locator('dialog').innerText(), /202601.*202602/)
        await p.keyboard.press('Escape')
        await page
          .locator('tr')
          .filter({ hasText: '00101' })
          .getByRole('button', { name: '标为已核实' })
          .first()
          .click()
        await btn('已核对原账无误').click()
        await btn('确定').click()
        await btn('已核实').click()
        await page.getByText('已核对原账无误', { exact: true }).waitFor()
        await exportAndCheck(
          '勾稽体检',
          'assert any(r[3]==220.0001 and r[5]==200.0001 and r[7]==20 and r[-3]=="已核实" and r[-2]=="已核对原账无误" and len(r[-1])==19 for r in s.values)',
        )
      })
      await test('双模式试算', async () => {
        const path = join(dir, '增量序时账.csv')
        writeFileSync(
          path,
          '\ufeff公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额\n甲,主,202601,2026-01-02,记,1,00101,应收甲,更正,500,0\n甲,主,202603,2026-03-02,记,3,00101,应收甲,新增,100,0',
        )
        const cards = await pickFiles(
          call,
          [{ path, file: '增量序时账.csv' }],
          app.pid,
        )
        // 文件由原生选择框读取，复用该批卡片进入界面试算。
        await p.evaluate((cards) => {
          window.__TAURI_INTERNALS__.invoke = (cmd, args) => {
            if (args?.op === 'pick') return Promise.resolve(cards)
            if (args?.op === 'commit') window.submitted = args.a.key
            return window.ledgerInvoke(cmd, args)
          }
        }, cards)
        await btn('账套操作').click()
        await btn('导入前强制预览').click()
        const dialog = p.getByRole('dialog', { name: '识别确认卡' })
        await dialog.getByText(/更新试算.*拟写入 2 行/).waitFor()
        const update = await dialog.locator('.checks').innerText()
        await dialog.getByLabel('导入方式').selectOption('补新')
        await dialog.getByText(/补新试算.*拟写入 1 行/).waitFor()
        assert.notEqual(await dialog.locator('.checks').innerText(), update)
        const submit = btn('只补新月份')
        if (await submit.isDisabled())
          await dialog
            .getByText(/先导入查账/)
            .locator('input')
            .check()
        await submit.click()
        await p.getByRole('dialog', { name: '导入完成' }).waitFor()
        assert.equal(await p.evaluate(() => window.submitted), '补新')
      })
      assert.deepEqual(checks, [])
      await p.close()
      continue
    }
    if (!process.argv.includes('--field')) {
      if (!process.argv.includes('--topics')) {
        if (!process.argv.includes('--analysis')) {
          await nav('财务报表')
          await nav('资产负债表')
          const cell = (n, y) =>
            page.locator('[data-item="' + n + '"][data-year="' + y + '"]')
          await cell('资产合计', 2026).waitFor({ timeout: 2500 })
          assert.equal(
            await page.locator('[data-item="资产合计"]').count(),
            real ? 1 : 3,
          )
          if (!real) {
            await btn('全部年度').click()
            await cell('资产合计', 2023).waitFor()
            await btn('最近三年').click()
          }
          await cell('应收账款', 2026).click()
          await btn('标准报表').click()
          assert.equal(
            await cell('应收账款', 2026).getAttribute('aria-selected'),
            'true',
          )
          await shots('标准报表')
          await btn('多期比较').click()
          await shots('资产负债表')
          await nav('利润表')
          await cell('营业收入', 2026).dblclick()
          await page.locator('dialog summary').first().click()
          await shots('利润表取数')
          if (!real) {
            const before = await call('reportsMultiYear', {
              years: [2025, 2026],
            })
            await btn('改归属').click()
            await label('归入项目').selectOption('营业外收入')
            await page.getByText('净利润影响', { exact: true }).waitFor()
            await shots('归属预览')
            await btn('确认修改').click()
            await btn('撤销修改').waitFor()
            const after = await call('reportsMultiYear', {
              years: [2025, 2026],
            })
            assert.deepEqual(after.columns[0].income, before.columns[0].income)
            assert.notDeepEqual(
              after.columns[1].income,
              before.columns[1].income,
            )
            await assert.rejects(
              call('patchMapping', {
                year: 2026,
                version: before.columns[1].version,
                baseRev: before.columns[1].baseRev,
                patch: [{ code: '6001', item: '营业收入' }],
              }),
              /冲突|变化|更新|刷新|修改|改变/,
            )
            await btn('撤销修改').click()
            await btn('撤销修改').waitFor({ state: 'hidden' })
            assert.deepEqual(
              (await call('reportsMultiYear', { years: [2025, 2026] })).income,
              before.income,
            )
          }
          if (await page.locator('dialog').count())
            await btn('关闭抽屉').click()
          await shots('利润表')

          if (!real) {
            const versions = JSON.parse(
              readFileSync('src-tauri/src/reports/versions.json', 'utf8'),
            )
            assert.equal(Object.keys(versions).length, 13)
            for (const [version, [, max, , title]] of Object.entries(
              versions,
            )) {
              const x = await call('reports', {
                version,
                from: max * 100 + 1,
                to: max * 100 + 12,
                readOnly: true,
              })
              assert.equal(x.title, title)
              assert.ok(x.balance.length && x.income.length)
            }
            console.log('13 套制度通过')
            for (const title of ['导出单表', '两表合并导出']) {
              const path = join(dir, title + '.xlsx')
              await btn(title).click()
              await promisify(execFile)(
                py,
                ['-X', 'utf8', '-c', dialog, String(app.pid), path],
                { windowsHide: true },
              )
              await page.getByText('已导出 ' + path, { exact: false }).waitFor()
              await promisify(execFile)(
                py,
                [
                  '-X',
                  'utf8',
                  '-c',
                  `import openpyxl,sys
w=openpyxl.load_workbook(sys.argv[1])
v=openpyxl.load_workbook(sys.argv[1],data_only=True)
assert ('资产负债表' in w.sheetnames)==('两表' in sys.argv[1])
for title in ['利润表']+(['资产负债表'] if '资产负债表' in w.sheetnames else []):
 s=w[title]
 assert '2024年1–9月' in s['B2'].value or '2024年9月末' in s['B2'].value
 assert all(any(c.data_type=='f' and v[title][c.coordinate].value!=None for c in s[col][2:]) for col in ['G','H'])
 for i in range(3,s.max_row+1):
  a,b,x=[v[title].cell(i,j).value for j in (3,6,7)]
  if all(isinstance(t,(int,float)) for t in (a,b,x)):assert abs(b-a-x)<0.0001,(i,a,b,x)
import win32com.client as com,math
app=com.DispatchEx("Excel.Application")
try:
 app.Visible=False
 app.DisplayAlerts=False
 book=app.Workbooks.Open(sys.argv[1], UpdateLinks=0, ReadOnly=True)
 app.CalculateFullRebuild()
 for name in ('利润表','资产负债表'):
  if name not in w.sheetnames:continue
  grid=book.Worksheets(name).UsedRange.Value2
  for row in w[name]:
   for c in row:
    if c.data_type!='f':continue
    a=v[name][c.coordinate].value
    b=grid[c.row-1][c.column-1]
    assert math.isclose(a,b,rel_tol=1e-10,abs_tol=1e-6) if isinstance(a,(float,int)) else (a or '')==(b or ''),(name,c.coordinate,a,b)
 book.Close(False)
finally:app.Quit()`,
                  path,
                ],
                { windowsHide: true },
              )
            }
          }
          console.log(
            'Task 10 通过',
            real ? '实账' : '现场 7、8 与 Excel 重算通过',
          )
        }
        await nav('财务分析')
        const metrics =
          '报表结构分析 收入成本分析 期间费用分析 盈利能力分析 偿债能力分析 营运能力分析 成长能力分析 往来及集中度分析 趋势及异常波动分析 杜邦分析'.split(
            ' ',
          )
        for (const title of metrics) {
          await nav(title)
          await page.locator('.chart svg').first().waitFor({ timeout: 25000 })
          assert.ok(await page.locator('.sheet table').count())
          await shots(title)
          if (title === '收入成本分析') {
            await btn('展开 2026 年').click()
            assert.equal(await page.locator('[data-month]').count(), 12)
            assert.match(await page.innerText(), /毛利率变动（百分点）/)
            const january = page
              .locator('tr[data-month="202601"] td.num')
              .first()
            await january.dblclick()
            await page.locator('.trace').filter({ hasText: '202601' }).waitFor()
            assert.equal(await page.locator('[data-month]').count(), 12)
            await btn('关闭取数').click()
            await shots('收入成本展月')
          }
          if (title === '往来及集中度分析') {
            await page
              .locator('.concentration')
              .filter({ hasText: /CR5.*CR10/ })
              .waitFor()
            await label('排名口径').selectOption('per_year')
            await page.locator('.ranking').waitFor()
            assert.deepEqual(
              await page.locator('.ranking th').allTextContents(),
              [
                '各年独立排名',
                '往来对象',
                '余额',
                '占比',
                '累计占比',
                '借方发生额',
                '贷方发生额',
                '增减额',
                '变动率',
              ],
            )
            if (!real) {
              await btn('复制值').click()
              await p.waitForFunction(async () =>
                (await navigator.clipboard.readText()).startsWith(
                  '各年独立排名',
                ),
              )
              await exportAndCheck(
                '各年独立排名',
                "assert s['B2'].value=='往来对象' and s['C3'].data_type=='n' and s['D3'].data_type=='n' and s.max_column==9 and s['I2'].value=='变动率'",
              )
            }
            await shots('独立排名')
          }
          if (title === '杜邦分析') {
            for (const [i, n] of [1, 3, 6].entries())
              assert.equal(
                await page.locator('[data-depth="' + i + '"]').count(),
                n,
              )
            const drivers = await page
              .locator('[data-depth="1"]')
              .evaluateAll((nodes) => nodes.map((n) => Number(n.dataset.value)))
            const roe = await page
              .locator('[data-depth="0"]')
              .getAttribute('data-value')
            if (roe != null)
              assert.ok(
                Math.abs(Number(roe) - drivers.reduce((a, b) => a * b, 1)) <
                  1e-8,
              )
            else
              assert.match(
                await page.locator('[data-depth="0"]').textContent(),
                /无法计算|缺依据|—|无业务/,
              )
            await page.locator('[data-depth="2"]').last().click()
            await page.locator('tr.picked').first().waitFor()
          }
          await btn('仅看明细表').click()
          assert.equal(await page.locator('.chart').count(), 0)
          await btn('显示图表').click()
        }
        await nav('往来重分类')
        await btn('按转入方向汇总').waitFor()
        await page.locator('th').filter({ hasText: '增值税' }).first().waitFor()
        if (!real) {
          await page.locator('tr[data-point="202612"]').first().waitFor()
          await exportAndCheck(
            '重分类明细',
            "assert s.max_column==10 and s['H3'].value==120 and s['I2'].value=='增值税'",
          )
        }
        await shots('重分类方向')
        await btn('按报表影响汇总').click()
        await shots('重分类影响')
        if (!real) {
          await label('跨页全选').check()
          await btn('批量修改及预览').click()
          await label('纳入调整').uncheck()
          await btn('变更预览').click()
          await btn('确认应用').waitFor()
          await shots('重分类审核预览')
          await p.keyboard.press('Escape')
        }
        await btn('期初').click()
        assert.equal(await page.locator('[data-point="202612"]').count(), 0)
        await nav('月度分析')
        await page.locator('[data-period="202612"]').waitFor()
        if (!real)
          await exportAndCheck(
            '月间',
            "assert s['C14'].value==72078 and s['D14'].value==6012 and s['F14'].data_type=='f'",
          )
        await btn('添加对比项目').click()
        await page.locator('dialog button[data-code]').first().click()
        await page.locator('.chart [data-series="1"]').first().waitFor()
        await shots('月度柱状')
        await btn('折线图').click()
        await shots('月度折线')
        assert.equal(await page.locator('.zero').count(), 1)
        await label('时间模式').selectOption('continuous')
        if (!real) await page.locator('[data-period="202301"]').waitFor()
        if (!real) {
          await label('年度').selectOption('2024')
          await p.waitForFunction(
            () =>
              document.querySelectorAll('.monthly [data-period]').length === 36,
          )
        }
        await shots('多年连续')
        await label('时间模式').selectOption('same_month')
        if (!real)
          await p.waitForFunction(
            () =>
              document.querySelectorAll('.monthly [data-period]').length === 3,
          )
        await shots('历年同月')
        await btn('横排矩阵').click()
        await shots('横排矩阵')
        await btn('经营趋势').click()
        await p.locator('.monthly.trend tbody tr').first().waitFor()
        await shots('经营趋势')
        console.log('Task 11 通过')
      }
      await nav('勾稽体检')
      await page.getByText('需要你核实', { exact: true }).waitFor()
      await shots('体检总览')
      if (!real) {
        await page
          .getByRole('button', { name: '账表发生核对', exact: true })
          .click()
        for (const state of [
          '待核实',
          '未执行',
          '不适用',
          '已相符',
          '说明',
          '有差异',
        ]) {
          await page.getByLabel('按原核对结果筛选').selectOption(state)
          if (state !== '有差异') {
            await page.getByText('当前筛选下没有事项。').waitFor()
            assert.equal(await page.locator('tbody tr').count(), 0)
          }
        }
        await page.getByText('0.0001', { exact: true }).first().waitFor()
        await shots('勾稽体检')
        await page.locator('td[data-diff]').first().dblclick()
        await page.locator('dialog .compare-check').waitFor()
        assert.equal(
          await page.locator('dialog .compare-check article').count(),
          2,
        )
        await shots('差额对照')
        await p.keyboard.press('Escape')
      }
      await nav('对方科目分析')
      await page.getByText('按对方科目汇总', { exact: true }).waitFor()
      if (!(await page.locator('tbody tr').count())) {
        await btn('开始全量拆分').click()
        await page
          .getByText(/已完成/)
          .first()
          .waitFor({ timeout: 90000 })
      }
      await page.locator('tbody tr').first().waitFor()
      await shots('对方科目汇总')
      await page.locator('tbody tr').first().dblclick()
      await btn('返回去向汇总').waitFor()
      await shots('对方逐笔')
      await nav('序时账')
      await ready()
      const checkbox = label('勾选分录')
      if (!(await checkbox.isChecked())) {
        await checkbox.click()
        await p
          .locator('input[aria-label="勾选分录"]:checked')
          .first()
          .waitFor()
      }
      await nav('已勾选清单')
      await label('审计标签').selectOption('疑点')
      await label('审计备注').fill('核对原件')
      await label('审计备注').press('Tab')
      await page.getByText('已保存', { exact: true }).waitFor()
      if (!real)
        await exportAndCheck(
          '分录清单',
          "assert s['G3'].value=='疑点' and s['H3'].value=='核对原件'",
        )
      await shots('勾选分录')
      await btn('凭证清单').click()
      await page.getByText('已勾分录', { exact: true }).waitFor()
      await shots('勾选凭证')
      await page.getByRole('button', { name: '分录清单', exact: true }).click()
      await p.waitForFunction(
        () =>
          document.querySelector('input[aria-label=审计备注]')?.value ===
          '核对原件',
      )
      assert.equal(await label('审计标签').inputValue(), '疑点')
      await nav('映射与规则中心')
      for (const group of [
        '原账与导入',
        '财务报表',
        '辅助与往来',
        '跨年与分析',
      ]) {
        await page.getByRole('button', { name: group, exact: true }).click()
        await page.locator('[data-group="' + group + '"]').waitFor()
        await shots('映射-' + group)
      }
      console.log('Task 12 专题通过')
    }
    if (
      !process.argv.includes('--topics') &&
      !process.argv.includes('--analysis')
    ) {
      const field = (i, k) => row(i).locator('[data-field="' + k + '"]')
      const paper = p.locator('.voucher-paper:visible')
      const restart = async () => {
        await p.reload()
        await ready()
      }
      await restart()
      if (!real) {
        await btn('展开 1122').click()
        await btn('展开 112201').click()
        await btn('展开 11220101').click()
        await label('辅助维度').selectOption('客户')

        const cell = grid
          .locator('[data-row-kind=aux]')
          .filter({ hasText: '远航机电' })
          .first()
          .locator('[data-field=dr]')
        await cell.click()
        const pos = await grid.getAttribute('data-first')
        await cell.dblclick()
        await field(0, 'no').dblclick()
        await paper.locator('.source').waitFor()
        await btn('‹ 返回').click()
        await ready()
        await btn('‹ 返回').click()
        await ready()
        assert.equal(await cell.getAttribute('aria-selected'), 'true')
        assert.equal(await grid.getAttribute('data-first'), pos)
        await shots('任务1-原路返回')
        await nav('序时账')
        await ready()
        const count = () => grid.getAttribute('aria-rowcount')
        await btn('金额').click()
        await label('金额条件').selectOption('abs')
        await label('最低金额').fill('1000000')
        await btn('应用').click()
        await ready()
        assert.equal(await count(), '4')
        assert.match(await grid.innerText(), /-1,200,000.00/)

        await shots('任务2-红字')
        await btn('金额').click()
        await btn('清除金额').click()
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

      if (!real) {
        await nav('辅助账')
        await ready()
        await btn('跨科目汇总').click()
        await label('搜索辅助项').fill('远航机电')
        await label('辅助具体项').selectOption('远航机电')
        await grid.getByRole('columnheader', { name: '期末借方余额' }).waitFor()
        await ready()
        for (const code of ['11220101', '2202', '1221'])
          await grid
            .locator('[data-field=code][title="' + code + '"]')
            .first()
            .waitFor()
        for (const side of ['closingDr', 'closingCr'])
          assert.ok(
            parseFloat(
              await grid
                .locator('.totals [data-field=' + side + ']')
                .innerText(),
            ) > 0,
          )
        await shots('任务4-借贷分列')
        console.log('现场 1、2、3、4、6 通过')
        await nav('财务分析')
        await nav('期间费用分析')
        await btn('查看增加最多项目的月份').click()
        await btn('返回原比较').waitFor()
        await btn('联查 202608').click()
        assert.equal(
          await page.locator('.chart [data-series="0"] rect').count(),
          12,
        )
        await shots('任务5-异常月份')
        await page
          .locator('.trace button')
          .filter({ hasText: '联查明细' })
          .first()
          .click()
        await ready()
        await field(0, 'no').dblclick()
        await paper.locator('.source').waitFor()
        assert.match(await paper.innerText(), /750,000.00/)
        await shots('任务5-费用凭证')
        console.log('现场 5 通过')
        await nav('月度分析')
        const dec = p.locator('.monthly [data-period="202612"] [data-value]')
        await dec.nth(4).waitFor()
        const vals = () =>
          dec.evaluateAll((c) => c.map((x) => Number(x.dataset.value)))
        const [opening, dr, cr, close] = await vals()
        assert.equal(opening + dr - cr, close)
        assert.equal(dr, 72078)
        assert.equal(cr, 6012)
        await shots('任务9-原账')
        await btn('经营趋势').click()
        await p.waitForFunction(
          () =>
            document.querySelector(
              '.monthly [data-period="202612"] [data-value]',
            )?.dataset.value === '6012',
        )
        assert.equal((await vals())[3], 72078)
        await shots('任务9-排除结转')
        console.log('现场 9 通过')
      }
      await restart()
      await nav('序时账')
      await ready()
      await field(0, 'memo').click()
      await p.keyboard.press('Control+c')
      const expected = await field(0, 'memo').innerText()
      await p.waitForFunction(
        async (text) => (await navigator.clipboard.readText()).includes(text),
        expected,
      )
      await btn('并排对照').click()
      await p.locator('.grid:visible').nth(1).waitFor()
      await p.locator('.busy:visible').first().waitFor({ state: 'hidden' })
      assert.ok(
        await p
          .locator('.grid:visible .row .amount')
          .evaluateAll(
            (els) =>
              els.length &&
              els.every((el) => el.scrollWidth <= el.clientWidth + 1),
          ),
      )
      for (const pane of await p.locator('.grid:visible').all()) {
        for (const key of ['dr', 'cr']) {
          const el = pane.locator('[data-row="0"] [data-field="' + key + '"]')
          await el.waitFor()
          assert.ok(
            await el.evaluate((cell) => {
              const r = cell.getBoundingClientRect(),
                v = cell.closest('.grid').getBoundingClientRect()
              return (
                r.right <= v.right + 1 &&
                document.elementFromPoint(r.left + 3, r.top + 8) === cell
              )
            }),
            key + ' 在并排时被遮挡',
          )
        }
      }
      await shots('任务10-并排对照', true)
      console.log(name, '现场 10 复制与并排通过')
    }
    await p.close()
  }
  assert.deepEqual(errors, [])
  console.log('控制台错误', errors.length)
} catch (e) {
  if (p && !p.isClosed()) {
    if (name === '合成')
      console.log((await p.locator('body').innerText()).slice(0, 760))
    await p
      .screenshot({ path: join(dir, name + '-失败.png'), timeout: 3000 })
      .catch(() => {})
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
