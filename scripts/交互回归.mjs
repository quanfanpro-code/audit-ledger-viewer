import { test, before, after } from 'node:test'
import assert from 'node:assert/strict'
import { chromium } from 'playwright-core'
import { readFile } from 'node:fs/promises'
import { build } from 'esbuild'

// 用真实 React 组件和浏览器事件，只替代桌面进程与系统剪贴板。
let browser, page
before(async () => {
  const bundle = await build({
    loader: { '.css': 'empty' },
    plugins: [
      {
        name: '账簿组件',
        setup(api) {
          api.onLoad({ filter: /Workspace[.]tsx$/ }, async ({ path }) => ({
            contents:
              (await readFile(path, 'utf8')) +
              '\nexport {Pane,BookAccounts,blank,fresh,makeTab}',
            loader: 'tsx',
          }))
        },
      },
    ],
    stdin: {
      resolveDir: process.cwd(),
      loader: 'tsx',
      contents: `
      import { createRoot } from 'react-dom/client'
      import { useState } from 'react'
      import { Finance, types } from './src/Finance'
      import { writeTable } from './src/ledger'
      import { Chart, Dupont } from './src/components/Charts'
      import { PeriodPicker } from './src/components/PeriodPicker'
      import { VoucherPaper } from './src/views/凭证查阅'
      const root = createRoot(document.getElementById('app'))
      window.show = (view, props) => {
        const Component = {Finance, Chart, Dupont, PeriodPicker, VoucherPaper}[view]
        function View() {
          const [range,setRange] = useState(props.range)
          const [book,updateBook] = useState({})
          window.updateBook = updateBook
          return <Component visible active revision={1} initialTab={types[props.kind]} {...props} {...book} range={range} setRange={setRange}/>
        }
        if (props.accounts) {
          const h = format.buildAccountHierarchy(props.accounts.map(([code, name]) => ({code, name})))
          root.render(<format.AccountContext.Provider value={format.accountDisplay(h)}><View/></format.AccountContext.Provider>)
        } else root.render(<View/>)
      }
      window.years = (queries,book) => {
        function Pane({initial,i}) {
          const [q,set] = useState(initial)
          return <section><PeriodPicker {...book} from={q.from} to={q.to} rawPeriod={q.rawPeriod} adjustments={q.adjustments}
            change={patch=>{window.queries[i]={...q,...patch};set(window.queries[i])}}/></section>
        }
        window.queries=queries
        root.render(<>{queries.map((q,i)=><Pane key={i} i={i} initial={q}/>)}</>)
      }
      import {Pane as LedgerPane,BookAccounts,blank,fresh,makeTab} from './src/Workspace'
      import { Display, useDisplay } from './src/偏好'
      function Pane(props){
        const prefs = useDisplay()
        const content = <BookAccounts book={props.book}><LedgerPane {...props}/></BookAccounts>
        return window.selectionPrefs
          ? <Display.Provider value={{...prefs,...window.selectionPrefs}}>{content}</Display.Provider>
          : content
      }
      window.stageView=(name,periods,years)=>{
        window.calls=[]
        window.link=null
        const tab=makeTab(name)
        const book={periods,years,start:Object.values(years)[0].from,end:Object.values(years).at(-1).to,revision:1}
        window.refreshStage=(revision)=>root.render(<Pane key={tab.id} visible active tab={tab} book={{...book,revision}} updateTab={()=>{}} add={next=>window.link=next.view.q}
          openOriginal={(id,line)=>window.originalLocation=[id,line]} importPreview={()=>window.previewOpened=true}/>)
        refreshStage(1)
      }
      window.ledger=(patch={})=>{
        window.clip=null
        window.calls=[]
        window.saved=null
        const tab={id:'test',view:fresh({...blank,page:'辅助余额',code:'1122',...patch}),stack:[],zoom:1}
        const years=Object.fromEntries([2025,2026].map(y=>[y,{from:y*100+1,to:y*100+1,missing:[],adjustments:[],cumulative:[]}]))
        return new Promise(ready=>root.render(<Pane key={Math.random()} visible active tab={tab} book={{org:'示例单位',start:202501,end:202601,periods:['202501','202601'],years,revision:1}} updateTab={x=>{window.tabTitle=x.title;window.view=x.view;ready()}}/>))
      }
      import { ImportPanel, Templates } from './src/Import'
      import { Workspace } from './src/Workspace'
      import { useSettings } from './src/偏好'
      function TestHome(){return <Workspace demo={()=>{}} display={useSettings()}/>}
      window.home = () => root.render(<TestHome/>)
      window.endHome = () => root.render(null)
      import { BatchBooks } from './src/批量建账'
      window.showBatch = () => root.render(<BatchBooks key={Math.random()} source="资料" parent="保存位置" close={()=>{}} open={async i=>{window.openedIndex=i}}/>)
      window.showImport = (card) => root.render(<ImportPanel key={card.file} initial={[card]} run={fn=>fn()} finish={async (...args)=>{window.imported=args}} close={()=>{}}/>)
      window.showTemplate = data => root.render(<Templates data={data} run={fn=>fn()} refresh={()=>{}}/>)
      import * as format from './src/format'
      window.accountFormat = format
      window.writeTable = writeTable
      window.reloadLedger=(book,code)=>{
        const tab={id:'reload',view:fresh({...blank,page:'明细',code}),stack:[],zoom:1}
        root.render(<Pane visible active tab={tab} book={book} updateTab={x=>window.tabTitle=x.title}/>)
      }
    `,
    },
    jsx: 'automatic',
    bundle: true,
    write: false,
  })
  browser = await chromium.launch({ channel: 'msedge', headless: true })
  page = await browser.newPage()
  page.setDefaultTimeout(2200)
  // 报表需要按账套保存年度选择，给浏览器一个本地模拟来源。
  await page.route('https://ledger.test/', (route) =>
    route.fulfill({
      contentType: 'text/html',
      body: '<main class="front"><div id="app"></div></main>',
    }),
  )
  await page.goto('https://ledger.test/')
  await page.evaluate(() => {
    window.__TAURI_INTERNALS__ = {
      transformCallback: () => 1,
      invoke: async (cmd, { op, a }) => {
        if (cmd.startsWith('plugin:event|')) return 1
        if (cmd === 'save_table') window.saved = a
        if (window.calls) {
          window.calls.push({ op, a })
          if (op === 'pairs')
            return {
              rows: [['202601','记-1','1','2','1002','银行存款','收款','','应收账款','2','50','0','0','标准模板','v1','3','1122']],
              total: '1', debit: '50', credit: '0', auto: false,
            }
          if (op === 'split') return ''
          if (window.trendReport && op === 'reports') return window.trendReport
          if (window.trendReport && op === 'months')
            return { periods: [202601], rows: [[202601, '6001', '营业收入', '', '平', '0', '35', '100', '-65', '贷', '65', '', '']] }
          if (op === 'reports' && window.moveRow)
            return {
              settings: { enabled: false },
              warnings: [],
              detail: [window.moveRow],
              balance: [],
              points: [202601],
            }
          if (op === 'reportsMultiYear')
            return { columns: [], balance: [], income: [] }
          if (a.tabId?.endsWith('-list')) {
            if (window.subjects && op === 'page')
              return {
                rows: [subjects[0], subject].map((cells) => ({
                  cells,
                  rowId: JSON.stringify([cells[0], '']),
                })),
              }
            if (op === 'query')
              return {
                count: window.subjects || a.q.page === '辅助余额' ? 2 : 0,
                epoch: 1,
              }
            if (op === 'page')
              return {
                rows: (window.monthKeys ?? ['客户:甲', '客户:甲；项目:乙']).map(
                  (ds) => ({
                    rowId: JSON.stringify(['1122', ds]),
                    cells: ['1122', '应收账款'],
                  }),
                ),
              }
          }
          if (op === 'months' && window.monthKeys)
            return {
              periods: [202601, 202602],
              rows: window.monthKeys.map((key, i) => [
                202601 + i,
                '1122',
                '应收账款',
                '客户:甲；项目:乙',
                '平',
                '0',
                i ? '200' : '100',
                '0',
                '0',
                '借',
                '0',
                '',
                key,
                window.monthMembers?.[i],
              ]),
            }
          if (op === 'months')
            return {
              periods: [202601],
              rows: [
                [
                  202601,
                  '1122',
                  '应收账款',
                  '客户:甲',
                  '平',
                  '0',
                  '100',
                  '0',
                  '100',
                  '借',
                  '100',
                  '',
                  '客户:甲',
                ],
              ],
            }
          if (op === 'auxDirectory') {
            if (a.dim === '项目' && a.keyword === '翻页')
              return {
                dims: ['项目'],
                items: [a.offset ? '续页' : '首页'],
                total: 2,
              }
            if (a.q.from === 202501)
              await new Promise((resolve) => setTimeout(resolve, 250))
            const items =
              a.q.from === 202501
                ? []
                : a.dim === '部门'
                  ? ['研发']
                  : a.dim === '@party'
                    ? ['甲']
                    : ['P1', 'P10']
            return {
              dims: ['项目', '项目#2', '部门', '客户'],
              items,
              total: items.length,
            }
          }
          if (op === 'stats') {
            const [[, col, , end]] = a.rects
            if (col !== 5) return { count: end - col + 1, numbers: 0, amount4: null }
            return {
              count: 1, numbers: 1,
              amount4: { sum: '600000', min: '600000', max: '600000', numbers: 1 },
            }
          }
          if (op === 'partyCrossSummary')
            return {
              rows: [
                {
                  code: '1122',
                  name: '应收',
                  dims: '客户:甲',
                  openingDr: '100000000000000.0003',
                  openingCr: '-0.0002',
                  dr: '20.00',
                  cr: '-20.00',
                  closingDr: '100.00',
                  closingCr: '0.00',
                },
              ],
              totalDr: '100.00',
              totalCr: '0.00',
              complete: false,
            }
          if (op === 'balanceAuxChildren' && window.branchRows)
            return {
              dims: ['客户', '项目'],
              dimBy: a.dimBy || '客户',
              rows: a.dimBy === '原始组合' ? window.branchRows : [],
              unassigned: window.blankAccount ?? { pending: false },
              diff: {},
            }
          if (op === 'accountNames') return window.directory ?? window.subjects ?? []
          if (op === 'voucherCatalog')
            return {
              years: [2026],
              periods: ['202601'],
              words: ['记'],
              count: 1,
              numbers: [{ v: '["202601","记","1"]', no: '1' }],
            }
          if (op === 'query') {
            const colKeys = [
              'code',
              'name',
              'dims',
              'openDir',
              'opening',
              'dr',
              'cr',
              'dir',
              'closing',
              'day',
              'no',
              'memo',
              'running',
              'entryMark',
              'level',
              'source',
            ]
            return {
              count: a.q.from === 202501 ? 0 : 1,
              epoch: window.calls.length,
              colKeys,
              cols: colKeys,
              note: '',
              debit: 60,
              credit: 0,
              lines: a.q.page === '辅助明细',
              balanceRanges: window.rangesForTest,
              balanceRange: window.rangesForTest?.find((r) => r.key === a.q.balanceRangeKey) ?? window.rangesForTest?.[0],
              fullTotals: window.balanceCheck,
              filteredTotals: window.balanceCheck,
            }
          }
          if (op === 'page' && window.subjects) {
            const list = a.tabId.endsWith('-accounts')
              ? window.subjects
              : [window.subject]
            return {
              rows: list.map(([code, name]) => ({
                rowId: JSON.stringify([code, '']),
                cells: [
                  code,
                  name,
                  '',
                  '借',
                  '0',
                  '60',
                  '0',
                  '借',
                  '60',
                  '2026-01-01',
                  '1',
                  '摘要',
                  '',
                  '',
                  '2',
                  '原表',
                ],
              })),
            }
          }
          if (op === 'page')
            return {
              rows: [
                {
                  rowId: JSON.stringify([
                    '1122',
                    window.testDims ?? '客户:甲；项目:P1',
                  ]),
                  auxiliary: window.testDims,
                  hasAux: !!window.branchRows,
                  ...window.periodMembers,
                  cells: [
                    '1122',
                    '应收',
                    window.testDims ?? '客户:甲；项目:P1',
                    '借',
                    '40',
                    '60',
                    window.testCredit ?? '0',
                    '借',
                    '100',
                    '',
                    '',
                    '',
                    '',
                    '',
                  ],
                },
              ],
            }
          if (op === 'copyStart') return 1
          if (op === 'copyChunk') return '60.00\r\n'
        }
        if (op === 'analysisPrefs') return { baseRev: 1 }
        if (op === 'finance') {
          window.request = a
          return window.data
        }
        if (op === 'explain')
          return { forms: ['计算节点' + a.index], sources: window.sources ?? [] }
      },
    }
    window.ClipboardItem = class {
      constructor(data) {
        this.data = data
      }
    }
    Object.defineProperty(navigator, 'clipboard', {
      value: {
        write: async ([x]) => {
          window.clip = await x.data['text/plain'].text()
          window.html = await x.data['text/html'].text()
        },
      },
    })
  })
  await page.addScriptTag({ content: bundle.outputFiles[0].text })
})
after(async () => browser?.close())

test('文件夹选账与操作分离，已打开不可重复，右键不切换', async () => {
  await page.evaluate(() => {
    const api=window.__TAURI_INTERNALS__,old=api.invoke
    window.endFolder=()=>{endHome();api.invoke=old}
    window.folderOps=[]
    api.invoke=async (_, {op,a})=>{
      folderOps.push([op,a.file])
      if(op==='chooseFolder')return '账套目录'
      if(op==='folderList')return ['当前窗口','其他窗口已打开',''].map((status,i)=>({file:'100'+i+'公司.auditbook',status}))
      return null
    }
    home()
  })
  try {
    const btn=name=>page.getByRole('button',{name,exact:true})
    await btn('打开文件夹').click()
    const search=page.getByPlaceholder('搜索公司编码或名称')
    await search.fill('1001')
    const busy=page.locator('.book-list button').first()
    assert.match(await busy.innerText(),/其他窗口已打开/)
    assert.ok(await busy.isDisabled())
    await search.fill('')
    assert.equal(await page.locator('.book-list button').count(), 3)
    await search.fill('1002')
    await page.locator('.book-list button').first().click({button:'right'})
    await btn('在新窗口打开').click()
    await page.waitForFunction(()=>folderOps.some(([op])=>op==='newWindow'))
    assert.equal(await page.evaluate(()=>folderOps.some(([op])=>op==='folderOpen')),false)
    await btn('账套操作').click()
    await btn('更换文件夹').waitFor()
    await page.keyboard.press('Escape')
    await btn('账套菜单').click()
    await search.fill('1002')
    await page.locator('.book-list button').click()
    await page.waitForFunction(()=>folderOps.some(([op,f])=>op==='folderOpen'&&f==='1002公司.auditbook'))
  }finally{await page.evaluate(()=>endFolder())}
})
test('批量建账停止时完成当前主体，部分导入单列且可打开', async () => {
  await page.evaluate(() => {
    window.oldInvoke = window.__TAURI_INTERNALS__.invoke
    window.calls = []
    window.__TAURI_INTERNALS__.invoke = async (_, { op, a }) => {
      window.calls.push(op)
      if (op === 'bulkBegin') return { names: ['甲','乙'],output:'新一批' }
      if (op === 'bulkNext') return new Promise(resolve => {window.finishSubject=()=>resolve(
        {ok:true,files:1,years:[2026],count:0,note:'来源冲突，未计入统计'}
      )})
    }
    window.showBatch()
  })
  try {
    const modal=page.getByRole('dialog',{name:'批量生成账套'})
    await modal.getByText('开始生成',{exact:true}).click()
    await page.waitForFunction(()=>window.calls.includes('bulkNext'))
    await modal.getByText('当前主体完成后停止').click()
    await page.evaluate(()=>window.finishSubject())
    await modal.getByText('打开结果目录',{exact:true}).waitFor()
    const text=await modal.innerText()
    assert.match(text,/已停止/)
    assert.match(text,/部分导入 1/)
    assert.doesNotMatch(text,/0 条分录/)
    assert.equal(await modal.getByRole('button',{name:'打开账套'}).count(),1)
    assert.deepEqual(await page.evaluate(()=>window.calls),['bulkBegin','bulkNext'])
  }finally{
    await page.evaluate(()=>{window.__TAURI_INTERNALS__.invoke=window.oldInvoke})
  }
})

test('批量建账只生成新批次，失败继续，结果能打开', async () => {
  await page.evaluate(() => {
    window.oldInvoke = window.__TAURI_INTERNALS__.invoke
    window.calls = []
    window.__TAURI_INTERNALS__.invoke = async (_, { op, a }) => {
      window.calls.push(op)
      if (op === 'bulkBegin') return { names: ['甲','乙','丙'],output:'新批次' }
      if (op === 'bulkNext') return [
        {error:'坏表无法读取'},
        {skipped:true,note:'没有业务账表'},
        {ok:true,files:3,years:[2025,2026],count:41},
      ][a.index]
    }
    window.showBatch()
  })
  try {
    const modal=page.getByRole('dialog',{name:'批量生成账套'})
    assert.equal(await modal.getByRole('combobox').count(),0)
    await modal.getByText('开始生成',{exact:true}).click()
    await modal.getByText('打开结果目录',{exact:true}).waitFor()
    assert.match(await modal.innerText(), /坏表无法读取/)
    assert.match(await modal.innerText(), /2025、2026/)
    assert.deepEqual(await page.evaluate(()=>window.calls),['bulkBegin','bulkNext','bulkNext','bulkNext'])
    await modal.getByRole('button',{name:'打开账套'}).click()
    assert.equal(await page.evaluate(()=>window.openedIndex),2)
  } finally {
    await page.evaluate(()=>{window.__TAURI_INTERNALS__.invoke=window.oldInvoke})
  }
})

for (const [periods, year, hi, adjustments] of [
  [['202609'], 2026, 9, []],
  [['202501', '2025-A1'], 2025, 12, ['2025-A1']],
]) {
  test('波A05 年度报表取数范围 ' + periods.join('、'), async () => {
    const years = {
      [year]: { from: year * 100 + 1, to: year * 100 + hi, adjustments },
    }
    await page.evaluate(
      ([ps, ys]) => stageView('利润表', ps, ys),
      [periods, years],
    )
    await page.waitForFunction(() =>
      calls.some((c) => c.op === 'reportsMultiYear'),
    )
    const req = await page.evaluate(
      () => calls.find((c) => c.op === 'reportsMultiYear').a,
    )
    assert.deepEqual([req.years, req.fromMonth, req.toMonth], [[year], 1, hi])
  })
}

test('波A06 月间分析双击甲的借方只联查甲', async () => {
  await page.evaluate(() =>
    stageView('月间分析', ['202601'], {
      2026: { from: 202601, to: 202601, adjustments: [] },
    }),
  )
  await page.getByRole('button', { name: '添加对比项目' }).click()
  await page.getByLabel('辅助对象').check()
  await page.locator('button[data-code="1122"]').waitFor()
  await page.keyboard.press('Escape')
  const cell = page.locator('.monthly tbody td').nth(2)
  assert.equal(await cell.getAttribute('data-value'), '100')
  await cell.dblclick()
  const q = await page.evaluate(() => link)
  assert.deepEqual(
    [q.page, q.from, q.to, q.code, q.side],
    ['辅助明细', 202601, 202601, '1122', '借'],
  )
  assert.equal(q.exactAux, true)
  assert.equal(q.aux, '客户:甲')
  assert.deepEqual(q.dimFilters ?? [], [])
  const req = await page.evaluate(() => calls.find((c) => c.op === 'months').a)
  assert.deepEqual([req.aux, req.exactAux], ['客户:甲', true])
  await page.getByRole('button', { name: '横排矩阵' }).click()
  await page.evaluate(() => {
    window.link = null
  })
  await page.locator('.monthly td[data-value="100"]').first().press('Enter')
  assert.deepEqual(await page.evaluate(() => link), q)
})

async function finance(
  kind,
  names = ['营业收入', '营业成本'],
  extra = {},
  range = [202601, 202606],
  book = {},
) {
  const periods = [202506, 202606].map((to, i) => ({
    from: to - 5,
    to,
    label: to + '期',
    prior: i ? 0 : null,
    ok: true,
  }))
  const data = {
    ticket: 1,
    names,
    periods,
    columns: [0, 1, 1, 1],
    headers: ['上期', '本期', '增减额', '变动率'],
    roles: ['value', 'value', 'delta', 'rate'],
    ratioCols: [],
    changeCols: [null, 2],
    detailRows: [],
    hits: {},
    note: '',
    options: { notices: [], expenseBases: [] },
    rows: names.map((n, i) =>
      (n === '毛利率'
        ? [0.2, 0.5, 30, null]
        : [100 + i, 70 + i, -30, -0.3]
      ).map((v, j) => [
        10 * i + j + 1,
        v,
        n === '毛利率' ? j < 2 : j === 3,
        '',
        '',
        '有数',
      ]),
    ),
    ...extra,
  }
  await page.evaluate(
    ({ data, kind, range, book }) => {
      window.request = null
      window.saved = null
      window.data = data
      show('Finance', { drill: q => window.link = q, kind, range, start: 202501, end: 202612, ...book })
    },
    { data, kind, range, book },
  )
  await page.waitForFunction(
    () =>
      document.querySelector('.finance .band') &&
      window.request?.kind ===
        +document.querySelector('[aria-label="分析类别"]').selectedIndex,
  )
}
test('分析切回保留原表，刷新强制重算，修订后重新取偏好和数据', async () => {
  await page.evaluate(() => { window.calls = [] })
  await finance(3)
  const counts = () => page.evaluate(() => [
    calls.filter(({ op }) => op === 'analysisPrefs').length,
    calls.filter(({ op }) => op === 'finance').map(({ a }) => !!a.force),
  ])
  const toggle = (visible) => page.evaluate((visible) => new Promise((done) => {
    updateBook({ visible })
    requestAnimationFrame(() => requestAnimationFrame(() => done()))
  }), visible)
  const row = await page.locator('.finance tbody tr').first().elementHandle()
  await toggle(false)
  await toggle(true)
  await page.waitForTimeout(220)
  assert.ok(await row.evaluate((el) => el.isConnected))
  assert.deepEqual(await counts(), [1, [false]])
  await page.getByRole('button', { name: '刷新', exact: true }).click()
  assert.deepEqual(await counts(), [1, [false, true]])
  await page.evaluate(() => updateBook({ revision: 2 }))
  await page.waitForFunction(() => calls.filter(({ op }) => op === 'finance').length === 3)
  assert.deepEqual(await counts(), [2, [false, true, false]])
})

const yearSelect = (label) => page.getByLabel(label, { exact: true })
async function checkYears(first, last) {
  await page.waitForFunction(
    ([a, b]) => window.request?.first === a && window.request?.last === b,
    [first, last],
    { timeout: 4000 },
  )
  assert.equal(await yearSelect('起始年度').inputValue(), String(first))
  assert.equal(await yearSelect('截止年度').inputValue(), String(last))
}

test('年度下拉单年隐藏，空期间仅回退至首尾年度', async () => {
  await finance(1, undefined, {}, undefined, { periods: ['202601', '2026-AA'] })
  assert.equal(
    await page
      .locator(
        '.finance > .line:first-child input[type=number], .finance > .line:first-child details',
      )
      .count(),
    0,
  )
  assert.equal(await yearSelect('起始年度').count(), 0)
  assert.equal(await yearSelect('截止年度').count(), 0)
  await finance(3, undefined, {}, undefined, { periods: [], start: 202301 })
  assert.deepEqual(
    await yearSelect('起始年度').locator('option').allTextContents(),
    ['全部年度', '2023年', '2026年'],
  )
})

test('年度下拉仅取实际年份、双向防倒挂、恢复全部并随重导更新', async () => {
  await finance(1, undefined, {}, undefined, {
    start: 202401,
    periods: ['202606', '2024-AA', '202601', '202412'],
  })
  assert.equal(
    await page
      .locator(
        '.finance > .line:first-child input[type=number], .finance > .line:first-child details',
      )
      .count(),
    0,
  )
  const start = yearSelect('起始年度'),
    end = yearSelect('截止年度')
  for (const select of [start, end]) {
    assert.deepEqual(await select.locator('option').allTextContents(), [
      '全部年度',
      '2024年',
      '2026年',
    ])
  }
  await checkYears(0, 9999)
  await end.selectOption('2024')
  await checkYears(0, 2024)
  await start.selectOption('2026')
  await checkYears(2026, 2026)
  await end.selectOption('2024')
  await checkYears(2024, 2024)
  await start.selectOption('0')
  await checkYears(0, 2024)
  await end.selectOption('9999')
  await checkYears(0, 9999)
  await start.selectOption('2024')
  await end.selectOption('2026')
  await checkYears(2024, 2026)
  await page.evaluate(() =>
    updateBook({ revision: 2, periods: ['202501', '202601'] }),
  )
  await checkYears(0, 2026)
  await page.evaluate(() =>
    updateBook({ revision: 3, periods: ['202501', '202401'] }),
  )
  await checkYears(0, 9999)
})

test('年度下拉在常用窗口宽度下与刷新按钮同排', async () => {
  const viewport = page.viewportSize()
  const styles = []
  try {
    for (const name of ['style', 'stage', 'workspace'])
      styles.push(await page.addStyleTag({ path: 'src/' + name + '.css' }))
    await page.setViewportSize({ width: 1200, height: 768 })
    await finance(8)
    const bar = page.locator('.finance > .line:first-child')
    assert.ok(
      await bar.evaluate((el) => {
        const y = el.querySelector('select').getBoundingClientRect().top
        const bottom = el.lastElementChild.getBoundingClientRect().bottom
        return el.scrollWidth <= el.clientWidth && bottom - y <= 36
      }),
    )
  } finally {
    for (const style of styles) await style.evaluate((el) => el.remove())
    await page.setViewportSize(viewport)
  }
})

test('年度下拉只在适用的比较方式显示', async () => {
  await finance(1, undefined, {}, [202501, 202612])
  const mode = page.getByLabel('比较方式')
  const start = yearSelect('起始年度')
  assert.equal(await start.count(), 0)
  await mode.selectOption('多年度比较')
  assert.equal(await start.count(), 1)
  await mode.selectOption('自定义期间')
  assert.equal(await start.count(), 0)
  await mode.selectOption('分月分季度')
  assert.equal(await start.count(), 0)
  await page.getByText('同月 / 季度并排').click()
  assert.equal(await start.count(), 1)
})

test('增长折线联查增长率，柱子查本期', async () => {
  await finance(6)
  await page.locator('.sheet tbody tr td').first().click()
  await page.locator('[data-series="1"] g circle').first().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点4/)
  await page.locator('[data-series="0"] rect').last().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点2/)
})
test('费用增量柱查两期变动节点', async () => {
  await finance(2, ['管理费用'])
  await page.getByText('变动额图').click()
  await page.locator('.chart rect').first().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点3/)
})
test('上半年毛利率变动取正式百分点', async () => {
  await finance(1, ['营业收入', '营业成本', '毛利', '毛利率'])
  assert.match(
    await page
      .locator('.sheet table')
      .first()
      .locator('tbody tr')
      .last()
      .innerText(),
    /30.00 个百分点/,
  )
})
test('不适用毛利时不自行相减', async () => {
  await finance(1)
  assert.doesNotMatch(
    await page.locator('.sheet table').first().locator('tbody').innerText(),
    /%/,
  )
})
test('全选导出仍为整表', async () => {
  await finance(6)
  await page.keyboard.press('Control+a')
  await page.getByText('导出 XLSX', { exact: true }).click()
  assert.equal(await page.evaluate(() => saved.exportScope), '整表')
})
test('多块选择只复制与导出对角格', async () => {
  await finance(6)
  const rows = page.locator('.sheet tbody tr')
  await rows.first().locator('td.num').first().click()
  await rows
    .last()
    .locator('td.num')
    .nth(1)
    .click({ modifiers: ['Control'] })
  await page.getByText('复制值', { exact: true }).click()
  await page.waitForFunction(() => window.clip)
  assert.equal(
    await page.evaluate(() => clip),
    '项目\t上期\t本期\r\n营业收入\t100\t\r\n营业成本\t\t71',
  )
  await page.getByText('导出 XLSX', { exact: true }).click()
  assert.deepEqual(await page.evaluate(() => saved.rects), [
    [0, 0, 0, 0],
    [1, 1, 1, 1],
  ])
})
test('负百分比保留数值，公式仍转义', async () => {
  const [plain, html] = await page.evaluate(async () => {
    await writeTable([['-20%', '-12.34%', '-1+2', '=2', '-1%+1']])
    return [clip, window.html]
  })
  assert.equal(plain, "-20%	-12.34%	'-1+2	'=2	'-1%+1")
  assert.ok(html.includes('<td>-20%</td><td>-12.34%</td>'))
})
test('客商归并说明实际作用范围', async () => {
  await finance(7, ['甲'], {
    options: {
      notices: [],
      objects: [{ key: 'a', name: '甲' }],
      candidates: ['a'],
    },
  })
  const text = await page.locator('.finance').textContent()
  for (const effect of ['不会改原始凭证', '往来重分类', '辅助账跨年衔接核对'])
    assert.ok(text.includes(effect), effect)
})

const book = {
  start: 202401,
  end: 202609,
  periods: ['202609', '202412', '2024-AA'],
  years: {
    2024: {
      from: 202401,
      to: 202412,
      missing: [],
      cumulative: [],
      adjustments: ['2024-AA'],
    },
    2026: {
      from: 202601,
      to: 202609,
      missing: [],
      cumulative: [[202601, 202609]],
      adjustments: [],
    },
  },
}
const query = {
  from: 0,
  to: 0,
  rawPeriod: '2026-AA',
  adjustments: [],
  start: '2026-01-01',
  end: '2026-01-02',
  code: '1002',
  aux: '项目:P1',
  sort: [[1, true]],
  include: '收',
  level: 2,
  optional: ['memo'],
}
const changed = {
  ...query,
  start: '',
  end: '',
  rawPeriod: undefined,
  adjustments: undefined,
}
async function panes() {
  await page.evaluate(
    ({ query, book }) =>
      years([query, { ...query, code: '1001', sort: [[2, false]] }], book),
    { query, book },
  )
  await page.waitForSelector('[aria-label="选择期间"]')
  return page.locator('#app > section')
}
test('Y03 单期锁不高亮全部，切年解除日期和调整限制', async () => {
  const pane = (await panes()).first()
  assert.equal(
    await pane
      .getByRole('button', { name: '全部', exact: true, pressed: true })
      .count(),
    0,
  )
  assert.equal(await pane.getByText('2025年').count(), 0)
  assert.equal(await pane.getByText('2026年', { exact: true }).count(), 1)
  await pane.getByText('2026年', { exact: true }).click()
  assert.deepEqual(await page.evaluate(() => queries[0]), {
    ...changed,
    from: 202601,
    to: 202609,
  })
  await pane.getByText('全部', { exact: true }).click()
  assert.deepEqual(await page.evaluate(() => queries[0]), changed)
})
test('Y04 并排窗口各选一年保留各自筛选排序', async () => {
  const p = await panes()
  assert.equal(await p.count(), 2)
  assert.equal(await p.getByText('2024年', { exact: true }).count(), 2)
  await p.first().getByText('2024年', { exact: true }).click()
  await p.last().getByText('2026年', { exact: true }).click()
  assert.deepEqual(await page.evaluate(() => queries), [
    { ...changed, from: 202401, to: 202412 },
    { ...changed, from: 202601, to: 202609, code: '1001', sort: [[2, false]] },
  ])
})

test('跨年日期保持且连续月份可转区间合计', async () => {
  await finance(6, undefined, {}, [202503, 202606])
  const mode = page.getByLabel('比较方式')
  await mode.selectOption('分月分季度')
  await mode.selectOption('同比分析')
  assert.equal(await page.getByLabel('起始月份').inputValue(), '2025-03')
  assert.match(
    await page.locator('.finance').innerText(),
    /已按连续\s*16\s*个月展示/,
  )
  await page.getByText('切换为区间合计').click()
  assert.equal(await page.getByLabel('期间1始').inputValue(), '2025-03')
  assert.equal(await page.getByLabel('期间1终').inputValue(), '2026-06')
  assert.equal(await page.getByText('移除', { exact: true }).count(), 1)
})
test('年化只对使用系数的完整短期启用', async () => {
  const annual = page.getByLabel('开启年化')
  await finance(1)
  assert.ok(await annual.isDisabled())
  await finance(3)
  assert.ok(await annual.isEnabled())
  await finance(5, undefined, {
    periods: [
      { from: 202501, to: 202512, label: '2025年', ok: true },
      { from: 202601, to: 202606, label: '2026年1–6月 缺月', ok: false },
    ],
  })
  assert.ok(await annual.isDisabled())
})
test('零线按符号移动且两轴共线', async () => {
  for (const [left, right, y] of [
    [5, 0.2, 188],
    [-5, -0.2, 34],
    [5, -0.2, 111],
    [0, 0, 188],
  ]) {
    await page.evaluate(
      ([v, r]) =>
        show('Chart', {
          labels: ['一月'],
          series: [
            { name: '金额', values: [v] },
            { name: '占比', values: [r], line: true, right: true },
          ],
        }),
      [left, right],
    )
    await page.waitForSelector('svg[aria-label="金额、占比"]')
    await page.evaluate(
      () =>
        new Promise((r) =>
          requestAnimationFrame(() => requestAnimationFrame(r)),
        ),
    )
    assert.equal(
      await page
        .locator('.zero')
        .evaluate((x) => x.parentNode.getAttribute('transform')),
      'translate(0 ' + y + ')',
    )
  }
})
test('筛选同步绘图行、单位和联查，空集不画旧项目', async () => {
  await finance(5, ['应收账款周转率', '存货周转天数'])
  await page.getByPlaceholder('筛选项目').fill('存货')
  assert.equal(
    await page.locator('.chart svg').getAttribute('aria-label'),
    '存货周转天数',
  )
  assert.match(await page.locator('.band').innerText(), /图表.*天/)
  assert.match(await page.locator('.band').innerText(), /复制及导出金额按元/)
  assert.equal(await page.locator('.sheet tr[aria-current="true"]').count(), 1)
  await page.locator('.chart rect').last().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点12/)
  await page.getByPlaceholder('筛选项目').fill('空集')
  assert.equal(await page.locator('.chart rect').count(), 0)
})

test('结构摘要采用所选主分母，单选禁用', async () => {
  for (const [category, base] of [
    ['资本结构', '负债和权益合计'],
    ['损益结构', '利息净收入'],
    ['业务活动结构', '收入合计'],
  ]) {
    await finance(0, ['项目', base], {
      options: {
        notices: [],
        structure: { category, base, categories: { [category]: [base] } },
      },
    })
    assert.match(
      await page.locator('.band b').innerText(),
      new RegExp(base + '.*71.00'),
    )
    assert.ok(await page.getByLabel('主分母').isDisabled())
  }
})
test('能力表在原表展开和收起计算基础', async () => {
  for (const kind of [3, 4, 5]) {
    await finance(kind, ['指标', '基础金额'], { baseStart: 1 })
    assert.equal(await page.locator('.sheet table').count(), 1)
    assert.equal(await page.getByText('核心分析指标').count(), 1)
    const toggle = page.getByRole('button', { name: /计算基础数据/ })
    await toggle.click()
    assert.equal(await page.getByText('基础金额', { exact: true }).count(), 1)
    await toggle.click()
    assert.equal(await page.getByText('基础金额', { exact: true }).count(), 0)
  }
})
test('趋势不隐藏核实零，命中原因留在唯一主表', async () => {
  const row = (v, state) =>
    [1, 2, 3, 4].map((id) => [id, v, false, '', '', state])
  await finance(8, ['核实零', '空行', '负债合计'], {
    categories: ['资产', '资产', '负债'],
    hits: { '0:1': '归零' },
    rows: [row(0, '有效数值'), row(null, '无业务'), row(5, '有效数值')],
  })
  assert.equal(await page.locator('.sheet table').count(), 1)
  assert.equal(await page.locator('.sheet tbody tr').count(), 2)
  await page.getByLabel('趋势大类').selectOption('资产')
  assert.equal(await page.locator('.sheet tbody tr').count(), 1)
  await page.getByLabel('显示无业务项目').check()
  assert.equal(await page.locator('.sheet tbody tr').count(), 2)
  await page.getByText('仅看命中').click()
  await page.locator('.sheet .hit').first().dblclick()
  assert.match(await page.locator('.trace').innerText(), /核实零.*归零/)
})
test('杜邦直接显示缺数原因，按钮切换期间，有差异才提示', async () => {
  const node = {
    name: '净资产收益率',
    id: 1,
    value: null,
    children: [],
    state: '缺依据',
    reason: '净利润缺依据',
  }
  await finance(9, ['净资产收益率'], {
    options: {
      notices: [],
      dupont: [node, { ...node, reason: '平均权益缺依据' }],
      dupontWarnings: ['杜邦勾稽差异，请复核', ''],
    },
  })
  assert.match(
    await page
      .locator('.chart svg text')
      .allTextContents()
      .then((x) => x.join('')),
    /平均权益缺依据/,
  )
  assert.equal(await page.getByRole('alert').count(), 0)
  await page.getByRole('button', { name: '202506期' }).click()
  assert.match(await page.getByRole('alert').innerText(), /勾稽差异/)
})

test('折叠基础数据不冻结整表，全选同时展开基础行', async () => {
  await finance(3, ['指标', '基础金额'], { baseStart: 1 })
  for (const all of [false, true]) {
    if (all) await page.keyboard.press('Control+a')
    await page.getByText('导出 XLSX', { exact: true }).click()
    assert.equal(await page.evaluate(() => saved.exportScope), '整表')
    assert.deepEqual(await page.evaluate(() => saved.rowsSelected), [0, 1])
  }
  assert.equal(await page.getByText('基础金额', { exact: true }).count(), 1)
})
test('不适用毛利在展开月份仍省略', async () => {
  await finance(
    1,
    ['营业收入', '营业成本'],
    {
      options: {
        notices: [],
        annual: [
          {
            period: 202600,
            months: [
              {
                period: 202601,
                revenue: 10,
                cost: 3,
                gross: 7,
                margin: 0.7,
                marginPp: 10,
              },
            ],
            coverage: { ok: true },
          },
        ],
      },
    },
    [202601, 202612],
  )
  await page.getByLabel('展开 2026 年').click()
  assert.doesNotMatch(
    await page.locator('tr[data-month="202601"]').innerText(),
    /%|个百分点/,
  )
})
test('连续月度趋势不标为同比', async () => {
  await finance(6, undefined, {}, [202507, 202606])
  assert.match(
    await page.getByLabel('比较方式').locator('option:checked').innerText(),
    /连续月度趋势/,
  )
})

test('增长率和费用增量的公式旁标明两期数值', async () => {
  for (const kind of [6, 2]) {
    await finance(kind, ['管理费用'])
    if (kind === 2) await page.getByText('变动额图').click()
    await page
      .locator(kind === 6 ? '[data-series="1"] g circle' : '.chart rect')
      .first()
      .click()
    assert.match(
      await page.locator('.trace').innerText(),
      /本期.*202606.*70.*上期.*202506.*100/,
    )
  }
})
test('全选后可取消某一行或某一列，不带出被排除格', async () => {
  await finance(6)
  await page.keyboard.press('Control+a')
  await page.locator('.sheet tbody input[type="checkbox"]').first().click()
  await page.locator('.sheet thead th').last().click()
  await page.getByText('导出 XLSX', { exact: true }).click()
  const out = await page.evaluate(() => saved)
  assert.deepEqual(out.rowsSelected, [1])
  assert.deepEqual(out.colsSelected, [0, 1, 2])
  assert.equal(out.exportScope, '选区')
})

test('窄栏收起年份后仍能从期间抽屉选年', async () => {
  const sheet = await page.addStyleTag({ path: 'src/workspace.css' })
  try {
    const pane = (await panes()).first()
    await pane.evaluate((el) => {
      el.parentElement.classList.add('real')
      el.classList.add('filters')
      el.style.width = '480px'
    })
    assert.ok(await pane.locator('.year-buttons').isHidden())
    await pane.getByLabel('选择期间').click()
    const drawer = pane.getByRole('dialog')
    await drawer.getByText('2024年', { exact: true }).click()
    assert.deepEqual(await page.evaluate(() => queries[0]), {
      ...changed,
      from: 202401,
      to: 202412,
    })
  } finally {
    await sheet.evaluate((el) => (el.disabled = true))
    await page.locator('#app').evaluate((el) => el.classList.remove('real'))
  }
})
test('月度单轴图的正负和混合零线', async () => {
  for (const [values, y] of [
    [[0, 10], 188],
    [[-10, 0], 34],
    [[-10, 10], 111],
  ]) {
    await page.evaluate(
      (v) =>
        show('Chart', {
          labels: ['一月', '二月'],
          series: [{ name: '月度发生', values: v }],
        }),
      values,
    )
    await page.waitForSelector(
      'svg[aria-label="月度发生"] g[transform="translate(0 ' + y + ')"] .zero',
      { state: 'attached' },
    )
  }
})

const auxDim = () => page.getByLabel('辅助维度', { exact: true })
const auxItem = () => page.getByLabel('辅助具体项')
test('F11 多维交集、替换、切年保留和过期响应', async () => {
  await page.evaluate(() => ledger())
  await auxDim().selectOption('项目')
  await auxItem().selectOption('P10')
  await auxItem().selectOption('P1')
  await auxDim().selectOption('部门')
  await auxItem().selectOption('研发')
  await page.waitForFunction(() => view.q.dimFilters?.length === 2)
  assert.deepEqual(await page.evaluate(() => view.q.dimFilters), [
    ['项目', 'P1'],
    ['部门', '研发'],
  ])
  await page.getByText('2025年', { exact: true }).click()
  await page.getByText('该年度无匹配记录', { exact: true }).waitFor()
  await page.getByText('2026年', { exact: true }).click()
  await page.waitForTimeout(350)
  assert.match(await auxItem().innerText(), /研发/)
  assert.equal(await page.evaluate(() => view.q.dimFilters.length), 2)
})
test('F11 多维联查、返回、选区复制和整表导出', async () => {
  await page.evaluate(() => ledger({ dimFilters: [['项目', 'P1']] }))
  const cell = page.locator('[data-row="0"] [data-field="dr"]')
  await cell.dblclick()
  await page.waitForFunction(() => view.q.page === '辅助明细')
  assert.deepEqual(
    await page.evaluate(() => Object.fromEntries(view.q.dimFilters)),
    { 项目: 'P1', 客户: '甲' },
  )
  await page.getByText('‹ 返回', { exact: true }).click()
  await cell.click()
  await page.getByText('复制', { exact: true }).click()
  await page.waitForFunction(() => window.clip === '60.00')
  await page.locator('.export-mode').selectOption('整表')
  await page.getByText('导出 XLSX', { exact: true }).click()
  await page.waitForFunction(() => window.saved)
  const [copy, save, queries] = await page.evaluate(() => [
    calls.find((x) => x.op === 'copyStart').a,
    saved,
    calls.filter((x) => x.op === 'query'),
  ])
  assert.equal(copy.mode, '选区')
  assert.equal(copy.epoch, save.epoch)
  assert.equal(save.mode, '整表')
  assert.deepEqual(queries.at(-1).a.q.dimFilters, [['项目', 'P1']])
})
test('F11 旧精确条件可见可解除', async () => {
  await page.evaluate(() => ledger({ exactAux: true, aux: '项目#2:P1' }))
  await page.getByRole('button', { name: /项目（第2列）.*P1.*×/ }).click()
  await page.waitForFunction(
    () => !view.q.exactAux && !view.q.aux && !view.q.dimFilters?.length,
  )
})

async function ledgerStyles(t) {
  const styles = []
  t.after(async () => {
    await page.locator('#app').evaluate((el) => el.classList.remove('real'))
    for (const style of styles) await style.evaluate((el) => el.remove())
  })
  await page.locator('#app').evaluate((el) => el.classList.add('real'))
  for (const file of ['style', 'workspace', 'views/账簿'])
    styles.push(await page.addStyleTag({ path: 'src/' + file + '.css' }))
  styles.push(await page.addStyleTag({ content: '#app {display:flex;height:680px;width:1180px}' }))
}

test('选中求和 余额表拖选、重叠加选、文本和原合计', async (t) => {
  await ledgerStyles(t)
  try {
    await page.evaluate(() => {
      window.balanceCheck = { dr: '60', cr: '-60' }
      window.testCredit = '-60'
      return ledger({ page: '余额', from: 202601 })
    })
    const cell = (key) => page.locator('[data-row="0"] [data-field="' + key + '"]')
    const bar = page.locator('.selection-bar')
    await cell('dr').waitFor()
    assert.equal(await bar.count(), 0)
    await cell('dr').hover()
    await page.mouse.down()
    const credit = await cell('cr').boundingBox()
    await page.mouse.move(credit.x + credit.width / 2, credit.y + credit.height / 2)
    await bar.locator('button').getByText('0.00', { exact: true }).waitFor()
    await page.mouse.up()
    await cell('opening').click({ modifiers: ['Control'] })
    await cell('dr').click({ modifiers: ['Control'] })
    assert.equal(await bar.count(), 1)
    const text = await bar.innerText()
    assert.match(text, /数值计数\s*3/)
    assert.match(text, /最小\s*-60.00/)
    assert.match(text, /最大\s*60.00/)
    assert.match(text, /平均\s*13.33/)
    assert.match(text, /求和\s*40.00/)
    assert.deepEqual(await page.locator('.total-label').allInnerTexts(), ['全账套合计', '当前筛选合计'])
    const totals = await page.locator('.totals').boundingBox()
    assert.ok(totals.y + totals.height <= (await bar.boundingBox()).y + 1)
    await cell('name').click()
    assert.match(await bar.innerText(), /计数\s*1\s*无数值/)
    assert.doesNotMatch(await bar.innerText(), /求和|平均|最大|最小|数值计数/)
    await page.keyboard.press('Escape')
    await bar.waitFor({ state: 'detached' })
  } finally {
    await page.mouse.up()
    await page.evaluate(() => { window.balanceCheck = window.testCredit = undefined })
  }
})

test('选中求和 分页账簿使用原金额列，凭证查阅不显示', async (t) => {
  await ledgerStyles(t)
  const bar = page.locator('.selection-bar')
  for (const name of ['序时账', '明细', '辅助余额', '辅助明细']) {
    await page.evaluate((page) => ledger({ page, from: 202601 }), name)
    await page.locator('[data-row="0"] [data-field="dr"]').click()
    await bar.locator('button').waitFor()
    assert.match(await bar.innerText(), /求和\s*60.00/, name)
    assert.doesNotMatch(await page.locator('.totals').innerText(), /求和/)
    await bar.locator('button').click()
    await bar.getByText('已复制').waitFor()
    assert.equal(await page.evaluate(() => window.clip), '60.0000')
    const field = name === '序时账' ? 'account' : 'dims'
    await page.locator('[data-row="0"] [data-field="' + field + '"]').click()
    await bar.getByText('无数值').waitFor()
    assert.match(await bar.innerText(), /计数\s*1\s*无数值/)
    assert.equal(await bar.locator('button').count(), 0)
  }
  await page.evaluate(() => ledger({ page: '凭证', voucher: '["202601","记","1"]' }))
  await page.locator('.voucher-account').first().waitFor()
  assert.equal(await bar.count(), 0)
})

test('选中求和 跨科目六列、Shift 连选、万元复制精确元值与深色窄窗', async (t) => {
  await ledgerStyles(t)
  try {
    await page.evaluate(() => {
      window.selectionPrefs = { 金额单位: '万元', 小数位: '4' }
      return ledger({ page: '跨科目汇总', crossDim: '@party', dimFilters: [['@party', '甲']] })
    })
    const cell = (key) => page.locator('[data-row="0"] [data-field="' + key + '"]')
    await cell('openingDr').click()
    await cell('closingCr').click({ modifiers: ['Shift'] })
    const bar = page.locator('.selection-bar')
    assert.match(await bar.innerText(), /数值计数\s*6/)
    assert.match(await bar.innerText(), /求和\s*10,000,000,000.0100\s*万元/)
    assert.match(await page.locator('.total-label').innerText(), /已知余额合计/)
    await page.evaluate(() => {
      document.documentElement.dataset.theme = '深色'
      document.getElementById('app').style.width = '360px'
    })
    assert.ok(await bar.evaluate((el) => {
      const button = el.querySelector('button')
      return el.scrollWidth <= el.clientWidth && button.scrollWidth <= button.clientWidth &&
        button.getBoundingClientRect().right <= el.getBoundingClientRect().right
    }))
    await bar.locator('button').click()
    await bar.getByText('已复制').waitFor()
    assert.equal(await page.evaluate(() => window.clip), '100000000000100.0001')
    await page.evaluate(() => {
      window.originalWrite = navigator.clipboard.write
      navigator.clipboard.write = async () => { throw Error('禁止写入') }
    })
    await bar.locator('button').click()
    await bar.getByText('复制失败').waitFor()
  } finally {
    await page.evaluate(() => {
      window.selectionPrefs = undefined
      delete document.documentElement.dataset.theme
      document.getElementById('app').style.width = ''
      if (window.originalWrite) navigator.clipboard.write = window.originalWrite
    })
  }
})

test('窄工具栏和长辅助项都保留 200 像素搜索框', async () => {
  await page.evaluate(() => ledger())
  await page.getByRole('button', { name: '跨科目汇总', exact: true }).click()
  const css = await Promise.all(
    ['style', 'views/账簿', 'workspace'].map((f) => readFile('src/' + f + '.css', 'utf8')),
  )
  const sheet = await page.addStyleTag({ content: css.join(' ') })
  const bar = page.locator('.filters.core')
  try {
    await bar.evaluate((el) => {
      el.parentElement.classList.add('real')
      el.style.width = '720px'
    })
    await auxItem().evaluate((el) => el.add(new Option('长名称'.repeat(20))))
    assert.equal(await page.getByLabel('搜索辅助项').evaluate((el) => el.offsetWidth), 200)
    assert.ok(await auxItem().evaluate((el) => el.offsetWidth <= 320))
    assert.ok(await bar.evaluate((el) => el.scrollWidth > el.clientWidth))
  } finally {
    await bar.evaluate((el) => {
      el.style.width = ''
      el.parentElement.classList.remove('real')
    })
    await sheet.evaluate((el) => el.remove())
  }
})

test('F10 跨科目汇总借贷分列、切回恢复科目、下钻原始组合', async () => {
  await page.evaluate(() => ledger())
  await page.getByRole('button', { name: '跨科目汇总', exact: true }).click()
  assert.equal(await auxDim().inputValue(), '@party')
  await auxItem().selectOption('甲')
  await page
    .getByText(/已知余额合计/)
    .first()
    .waitFor()
  await page.locator('[data-row="0"] [data-field="closingDr"]').dblclick()
  await page.waitForFunction(
    () => view.q.page === '辅助余额' && view.q.exactCode,
  )
  assert.deepEqual(await page.evaluate(() => view.q.dimFilters), [
    ['@party', '甲'],
  ])
  await page.getByText('‹ 返回', { exact: true }).click()
  await auxDim().selectOption('项目')
  await auxItem().selectOption('P1')
  await page.getByRole('button', { name: '辅助明细', exact: true }).click()
  assert.equal(await page.getByLabel('辅助科目').inputValue(), '1122')
})

test('F11 加载下一页后切年丢弃旧目录', async () => {
  await page.evaluate(() => ledger())
  await auxDim().selectOption('项目')
  await page.getByLabel('搜索辅助项').fill('翻页')
  await page.getByText('继续加载', { exact: true }).click()
  await page.waitForFunction(() =>
    document
      .querySelector('[aria-label="辅助具体项"]')
      .innerText.includes('续页'),
  )
  await page.getByText('2025年', { exact: true }).click()
  await page.waitForFunction(() => view.q.from === 202501)
  await page.waitForTimeout(350)
  const req = await page.evaluate(
    () => calls.filter((x) => x.op === 'auxDirectory').at(-1).a,
  )
  assert.equal(req.offset, 0)
})

test('波B10 专栏项目名内分号不新增联查维度', async () => {
  for (const value of ['一期；部门:研发', '一期；二期', '原文\uE0001；二期']) {
    await page.evaluate((v) => {
      window.testDims =
        '项目:' + v.replaceAll('\uE000', '\uE0000').replaceAll('；', '\uE0001')
      ledger({ page: '序时账' })
    }, value)
    await page.locator('[data-row="0"] [data-field="dims"]').dblclick()
    await page.waitForFunction(() => view.q.page === '辅助明细')
    assert.deepEqual(await page.evaluate(() => view.q.dimFilters), [
      ['项目', value],
    ])
  }
  await page.evaluate(() => {
    window.testDims = undefined
  })
})

test('F11 原始多专栏联查保留同笔条件并可单独移除', async () => {
  await page.evaluate(() => ledger({ page: '序时账' }))
  await page.locator('[data-row="0"] [data-field="dims"]').dblclick()
  await page.waitForFunction(() => view.q.page === '辅助明细')
  assert.deepEqual(await page.evaluate(() => view.q.dimFilters), [
    ['客户', '甲'],
    ['项目', 'P1'],
  ])
  await page.getByRole('button', { name: /项目（第1列）.*P1.*×/ }).click()
  assert.deepEqual(await page.evaluate(() => view.q.dimFilters), [
    ['客户', '甲'],
  ])
})

test('三波费用树、收入基准、高级分母、下降和返回比较', async () => {
  const names = [
    '销售费用',
    '销售费用 · 运输',
    '管理费用',
    '期间费用合计',
    '营业收入',
  ]
  const rows = [
    [90, 80, -10],
    [90, 80, -10],
    [50, 30, -20],
    [140, 110, -30],
    [500, 600, 100],
  ].map(([a, b, v], i) =>
    [a, a / 500, b, v, b / 600].map((n, j) => [
      10 * i + j + 1,
      n,
      j === 1 || j === 4,
      '',
      '',
      '有效数值',
    ]),
  )
  await finance(2, names, {
    rows,
    columns: [0, 0, 1, 1, 1],
    roles: ['value', 'ratio', 'value', 'delta', 'ratio'],
    headers: ['上期', '上期 占营业收入', '本期', '增减额', '本期 占营业收入'],
    changeCols: [null, 3],
    ratioCols: [1, 4],
    options: { notices: [], expenseBases: ['资产合计'] },
  })
  const table = page.locator('.sheet table')
  assert.equal(await table.locator('tbody tr').count(), 3)
  assert.equal(await table.locator('th').count(), 6)
  assert.doesNotMatch(await table.innerText(), /运输|贡献|营业收入\s+500/)
  const band = await page.locator('.band').first().innerText()
  assert.match(band, /营业收入.*600/)
  assert.match(band, /减少最多.*管理费用.*20/)
  assert.doesNotMatch(band, /增量最大|增加最多|贡献/)
  await page.getByLabel('展开销售费用').click()
  assert.match(await table.innerText(), /运输/)
  await page.getByLabel('收起销售费用').click()
  await page.getByText('全部展开', { exact: true }).click()
  assert.equal(await table.locator('tbody tr').count(), 4)
  await page.getByText('全部收起', { exact: true }).click()
  await page.getByText('导出 XLSX', { exact: true }).click()
  assert.equal(await page.evaluate(() => saved.exportScope), '整表')
  await page.locator('[data-series="0"] rect').last().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点3/)
  await page.locator('[data-series="2"] g circle').last().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点35/)
  assert.ok(await page.getByLabel('资产合计').isHidden())
  await page.getByText('高级分母', { exact: true }).click()
  await page.getByLabel('资产合计').check()
  await page.waitForFunction(() => request.expenseBases.includes('资产合计'))
  await page.getByText('查看减少最多项目的月份').click()
  await page.waitForFunction(() => request.mode === '分月分季度')
  assert.match(await page.locator('.band').first().innerText(), /单月金额最高/)
  await page.getByText('返回原比较').click()
  await page.waitForFunction(() => request.mode === '同比分析')
  assert.deepEqual(
    await page.evaluate(() => [request.from, request.to, request.expenseBases]),
    [202601, 202606, ['资产合计']],
  )
})
test('三波费用一增一减按金额说明', async () => {
  const rows = [
    [20, 1000020, 1000000],
    [990010, 10, -990000],
    [990030, 1000030, 10000],
  ].map((r, i) => r.map((n, j) => [10 * i + j, n, false, '', '', '有效数值']))
  await finance(2, ['销售费用', '管理费用', '期间费用合计'], {
    rows,
    columns: [0, 1, 1],
    headers: ['上期', '本期', '变化'],
    roles: ['value', 'value', 'delta'],
  })
  const band = await page.locator('.band').first().innerText()
  assert.match(
    band,
    /增加.*10,000.*增加最多.*销售费用.*1,000,000.*减少最多.*管理费用.*990,000/,
  )
  assert.doesNotMatch(band, /贡献|10000%/)
})

test('三波收入主表年度月度查节点且无空细分表', async () => {
  const names = ['营业收入', '营业成本', '毛利', '毛利率']
  await finance(
    1,
    names,
    {
      options: {
        notices: [],
        annual: [
          {
            period: 202600,
            months: [
              {
                period: 202601,
                revenue: 80,
                cost: 50,
                gross: 30,
                margin: 0.375,
                marginPp: 5,
                nodes: [51, 52, 53, 54, 55],
              },
            ],
          },
        ],
      },
    },
    [202601, 202612],
  )
  assert.equal(await page.locator('.sheet table').count(), 1)
  await page.locator('tr.summary .num').first().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点2/)
  await page.getByLabel('展开 2026 年').click()
  await page.locator('tr[data-month="202601"] td.num').last().dblclick()
  assert.match(await page.locator('.trace').innerText(), /计算节点55/)
  assert.equal(await page.evaluate(() => request.mode), '同比分析')
  await page.locator('[data-series="0"] rect').last().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点51/)
  await page.getByText('复制值', { exact: true }).click()
  await page.waitForFunction(() => window.clip?.includes('毛利率'))
  assert.match(await page.evaluate(() => clip), /毛利率\t20%\t50%/)
})
test('三波收入细分按维度展示且保留整表导出', async () => {
  await finance(
    1,
    [
      '营业收入',
      '营业成本',
      '毛利',
      '毛利率',
      '产品：甲·收入',
      '科目：主营·收入',
      '项目：乙·成本',
    ],
    { categories: ['总览', '总览', '总览', '总览', '产品', '科目', '项目'] },
  )
  const detail = page.locator('.sheet table').last()
  assert.doesNotMatch(await detail.innerText(), /营业收入|营业成本|毛利率/)
  assert.equal(await detail.locator('tr.summary').count(), 3)
  await page.getByText('导出 XLSX', { exact: true }).click()
  assert.equal(await page.evaluate(() => saved.rowsSelected.length), 7)
})
test('三波往来固定与独立集中度、去重、复制及快照', async () => {
  const headers = [
    '余额',
    '占比',
    '累计占比',
    '借方发生额',
    '贷方发生额',
    '增减额',
    '变动率',
  ]
  const options = {
    notices: [],
    concentration: [
      [0.2, 0.3],
      [0.7, 0.9],
    ],
  }
  await finance(7, ['甲'], { options })
  assert.match(
    await page.locator('.band').innerText(),
    /末期前五.*历史.*CR5.*20.00%.*CR10.*30.00%/,
  )
  await page.evaluate((headers) => {
    data.options.rankings = data.periods.map((period, i) => ({
      period,
      headers,
      concentration: i ? [0.7, 0.9] : [0.6, 0.8],
      names: ['甲'],
      rows: [
        [
          [1, 50],
          [2, 0.5],
          [3, 0.5],
          [4, 70],
          [5, 20],
          [6, 25],
          [7, 1],
        ],
      ],
    }))
  }, headers)
  await page.getByLabel('排名口径').selectOption('per_year')
  await page.locator('.ranking').waitFor()
  assert.match(
    await page.locator('.band').innerText(),
    /独立.*CR5.*60.00%.*CR10.*80.00%/,
  )
  assert.deepEqual(await page.locator('.ranking th').allTextContents(), [
    '各年独立排名',
    '往来对象',
    ...headers,
  ])
  await page.getByText('复制值', { exact: true }).click()
  await page.waitForFunction(() => window.clip?.startsWith('各年独立排名'))
  const clipText = await page.evaluate(() => clip)
  assert.match(clipText, /50%\t50%\t70\t20\t25\t100%/)
  await page.getByText('导出 XLSX', { exact: true }).click()
  const snap = await page.evaluate(() => saved.snapshot)
  assert.equal(snap.headers.join('\t'), clipText.split('\r\n')[0])
  assert.equal(snap.rows[0].length, snap.headers.length)
})
test('三波客商归并自动避开原编码、带入最新名称、允许修改', async () => {
  const objects = [
    { key: 'a', year: 2026, name: '新称', raw: '新称', code: '合并1' },
    { key: 'b', year: 2025, name: '旧称', raw: '旧称', code: '002' },
  ]
  await page.evaluate(() => {
    window.calls = []
  })
  await finance(7, ['甲'], {
    options: { notices: [], objects, candidates: ['a', 'b'] },
  })
  assert.equal(await page.getByText('客商名称归并', { exact: true }).count(), 1)
  await page.getByText('客商名称归并', { exact: true }).click()
  await page.getByLabel('2026 新称').check()
  const ok = page.getByText('确认归并', { exact: true })
  assert.ok(await ok.isDisabled())
  await page.getByLabel('2025 旧称').check()
  const label = page.getByPlaceholder('统一名称')
  assert.equal(await label.inputValue(), '新称')
  await label.fill('修订名称')
  await ok.click()
  await page.waitForFunction(() => request.aliases.length === 2)
  const result = await page.evaluate(() => request.aliases)
  assert.ok(result[0].id && !objects.some((o) => o.code === result[0].id))
  assert.equal(result[0].id, result[1].id)
  assert.ok(result.every((o) => o.label === '修订名称'))
})

test('三波费用框选全部可见行时整表包括基准且没有残留选框', async () => {
  await finance(2, ['管理费用', '期间费用合计', '营业收入'])
  const cells = page.locator('.sheet tbody td.num')
  await cells.first().click()
  await cells.last().click({ modifiers: ['Shift'] })
  await page.getByText('导出 XLSX', { exact: true }).click()
  const out = await page.evaluate(() => saved)
  assert.equal(out.exportScope, '整表')
  assert.deepEqual(out.rowsSelected, [0, 1, 2])
  assert.deepEqual(out.rects, [])
})

test('三波再次选择当前分析表仍保留已加载结果', async () => {
  await finance(1)
  await page.getByLabel('分析类别').selectOption({ index: 1 })
  assert.equal(await page.locator('.sheet tbody tr').count(), 2)
})

test('二轮09 重分类双击带转义键并可解除精确条件', async () => {
  const key = '客户:甲\uE0001项目:乙'
  await page.evaluate((key) => {
    window.moveRow = {
      point: 202601,
      code: '1122',
      object: '客户:甲；项目:乙',
      aux: '客户:甲；项目:乙',
      auxKey: key,
      auxKeys: [key],
      id: [202601, '1122', key],
      source: '应收账款',
      item: '预收账款',
      available: '100.00',
      amount: '100.00',
      dir: -1,
      include: true,
    }
    stageView('往来重分类', ['202601'], {
      2026: { from: 202601, to: 202601, adjustments: [] },
    })
  }, key)
  await page
    .locator('tr[data-point="202601"]')
    .getByText('客户:甲；项目:乙')
    .dblclick()
  const q = await page.evaluate(() => link)
  assert.deepEqual([q.page, q.aux, q.exactAux], ['辅助明细', key, true])
  await page.evaluate((q) => ledger(q), q)
  await page.getByRole('button', { name: /精确.*客户:甲；项目:乙.*×/ }).click()
  await page.waitForFunction(
    () => !view.q.aux && !view.q.exactAux && !view.q.auxKeys?.length,
  )
})

test('二轮05 月间同文专栏与组合分开选择和联查', async () => {
  const keys = ['客户:甲；项目:乙', '客户:甲\uE0001项目:乙']
  await page.evaluate((keys) => {
    window.monthKeys = keys
    stageView('月间分析', ['202601', '202602'], {
      2026: { from: 202601, to: 202602, adjustments: [] },
    })
  }, keys)
  await page.getByRole('button', { name: '添加对比项目' }).click()
  await page.getByLabel('辅助对象').check()
  const other = page.locator('button[data-code="1122"]')
  await other.waitFor()
  await page.keyboard.press('Escape')
  await page.locator('.monthly td[data-value="100"]').first().dblclick()
  assert.equal(await page.locator('.monthly td[data-value="200"]').count(), 0)
  assert.deepEqual(await page.evaluate(() => [link.aux, link.exactAux]), [
    keys[0],
    true,
  ])
})

test('原账两行合计不显示平衡评价或悬浮差额', async () => {
  try {
    for (const ok of [false, true]) {
      await page.evaluate(async (ok) => {
        window.balanceCheck = {
          complete: true, balanced: ok, openingBalanced: ok,
          movementBalanced: true, closingBalanced: ok,
          balanceReason: ok ? '' : '末级科目借贷不平',
        }
        await ledger({ page: '余额', from: 202601, to: 202601 })
      }, ok)
      for (const name of ['全账套合计', '当前筛选合计']) {
        const label = page.getByText(name, { exact: true }).first()
        await label.waitFor()
        assert.doesNotMatch(await label.evaluate(el=>el.closest('[title]')?.title ?? ''), /差额|平衡|核对/)
      }
      assert.doesNotMatch(await page.locator('body').innerText(), /期初平衡|发生平衡|存在差额/)
    }
  } finally {
    await page.evaluate(() => { window.balanceCheck = undefined })
  }
})

test('五轮04 科目余额展开1122按原始组合双击贷方只查对应年度', async () => {
  const key = '客户:甲；项目:A'
  try {
    for (const [i, year, amount] of [[1, 2025, 100], [2, 2026, 200]]) {
      await page.evaluate(async (key) => {
        window.branchRows = [2025, 2026].map((y, i) => ({
          name: i ? key : '客户:甲',
          opening: '0', closing: null, dr: '0', cr: i ? '200.00' : '100.00',
          auxKeys: [key], auxPeriodKeys: [[y, key]],
        }))
        await ledger({ page: '余额', from: 202512, to: 202601 })
      }, key)
      await page.getByLabel('展开 1122').click()
      await page.getByLabel('辅助维度').selectOption('原始组合')
      const cell = page.locator(`[data-row="${i}"] [data-field="cr"]`)
      await cell.filter({ hasText: String(amount) }).waitFor()
      await cell.dblclick()
      await page.waitForFunction(() => view.q.page === '辅助明细')
      const q = await page.evaluate(() => view.q)
      assert.deepEqual([q.code, q.side, q.exactAux, q.auxKeys, q.auxPeriodKeys],
        ['1122', '贷', true, [key], [[year, key]]])
    }
  } finally {
    await page.evaluate(() => { window.branchRows = undefined })
  }
})

test('七轮07 项目筛选后双击按二月原凭证联查并可返回和清除', async () => {
  try {
    await page.evaluate(async () => {
      window.testDims = '客户:甲；项目:A'
      window.testCredit = '200.00'
      window.periodMembers = {
        auxiliary: '客户:甲', auxKeys: ['客户:甲'], auxPeriodKeys: [[202502, '客户:甲']],
      }
      await ledger({ from: 202502, to: 202502, dimFilters: [['项目', 'A']] })
    })
    const cell = page.locator('[data-row="0"] [data-field="cr"]').filter({ hasText: '200' })
    await cell.dblclick()
    await page.waitForFunction(() => view.q.page === '辅助明细')
    const q = await page.evaluate(() => calls.findLast(x => x.op === 'query' && x.a.q.page === '辅助明细').a.q)
    assert.deepEqual([q.dimFilters ?? [], q.auxPeriodKeys, q.side], [[['项目', 'A']], [[202502, '客户:甲']], '贷'])
    await page.getByText('‹ 返回', { exact: true }).click()
    await cell.waitFor()
    assert.deepEqual(await page.evaluate(() => view.q.dimFilters), [['项目', 'A']])
    await cell.dblclick()
    await page.getByRole('button', { name: /精确.*2025年第2期.*客户:甲.*×/ }).click()
    await page.waitForFunction(() => !view.q.aux && !view.q.auxPeriodKeys?.length && !view.q.auxKeys?.length)
  } finally {
    await page.evaluate(() => { window.testDims = window.testCredit = window.periodMembers = undefined })
  }
})

test('七轮展示 原始组合名称保留项目而联查使用客户键', async () => {
  try {
    await page.evaluate(async () => {
      window.branchRows = ['客户:甲', '客户:甲；项目:A'].map((name, i) => ({
        name, displayAux: name, auxiliary: '客户:甲',
        opening: '0', closing: null, dr: '0', cr: i ? '200.00' : '100.00',
        auxKeys: ['客户:甲'], auxPeriodKeys: [[202501 + i, '客户:甲']],
      }))
      await ledger({ page: '余额', from: 202502, to: 202502 })
    })
    await page.getByLabel('展开 1122').click()
    await page.getByLabel('辅助维度').selectOption('原始组合')
    const names = page.locator('[data-row="2"] [data-field="name"]')
    await names.filter({ hasText: '客户' }).waitFor()
    assert.match(await names.innerText(), /客户:甲；项目:A/)
    await page.locator('[data-row="2"] [data-field="cr"]').dblclick()
    await page.waitForFunction(() => view.q.page === '辅助明细')
    assert.deepEqual(await page.evaluate(() => view.q.auxPeriodKeys), [[202502, '客户:甲']])
  } finally {
    await page.evaluate(() => { window.branchRows = undefined })
  }
})

test('四轮06 跨年辅助余额双击保留成员年度且清除后不再限制', async () => {
  const key = '客户:甲；项目:P1'
  await page.evaluate(async (key) => {
    window.periodMembers = { auxKeys: [key], auxPeriodKeys: [[2025, key]] }
    await ledger()
  }, key)
  await page.locator('[data-row="0"] [data-field="dr"]').dblclick()
  await page.waitForFunction(() => view.q.page === '辅助明细')
  assert.deepEqual(await page.evaluate(() => view.q.auxPeriodKeys), [[2025, key]])
  await page.getByRole('button', { name: /精确.*客户.*甲.*×/ }).click()
  await page.waitForFunction(() => !view.q.aux && !view.q.auxPeriodKeys?.length)
  await page.evaluate(() => { window.periodMembers = undefined })
})

test('三轮05 月间按当前月的两个组合键联查', async () => {
  const keys = ['客户:甲；项目:A', '客户:甲；项目:B']
  await page.evaluate((keys) => {
    window.monthKeys = ['客户:甲', '客户:甲乙']
    window.monthMembers = [keys]
    stageView('月间分析', ['202601'], {
      2026: { from: 202601, to: 202601, adjustments: [] },
    })
  }, keys)
  await page.getByRole('button', { name: '添加对比项目' }).click()
  await page.getByLabel('辅助对象').check()
  await page.locator('button[data-code="1122"]').waitFor()
  await page.keyboard.press('Escape')
  await page.locator('.monthly td[data-value="100"]').first().dblclick()
  const q = await page.evaluate(() => link)
  assert.deepEqual([q.page, q.exactCode, q.exactAux, q.auxKeys], ['辅助明细', true, true, keys])
})

test('三轮09和10 财务分析取数联查保留全部精确条件', async () => {
  await finance(6)
  const sources = [
    { auxKey: '客户:甲\uE0001项目:乙', aux: '客户:甲；项目:乙' },
    { auxKey: '项目:一期', dimFilters: [['项目', '一期']], businessOnly: true },
  ].map(s => ({ ...s, auxKeys: [s.auxKey], exactAux: true, code: '1122', amount: '100.00' }))
  await page.evaluate(s => { window.sources = s }, sources)
  await page.locator('[data-series="0"] rect').last().click()
  for (const [i, source] of sources.entries()) {
    await page.getByRole('button', { name: /联查明细/ }).nth(i).click()
    const q = await page.evaluate(() => link)
    assert.equal(q.exactCode, true)
    assert.equal(q.businessOnly, source.businessOnly)
    assert.deepEqual([q.aux, q.auxKeys, q.exactAux, q.dimFilters],
      [source.auxKey, source.auxKeys, true, source.dimFilters])
  }
})

const chartRows = (rows) =>
  rows.map((values, i) =>
    values.map((n, j) => [
      10 * i + j + 1,
      n,
      false,
      '',
      '',
      n == null ? '无法计算' : '有效数值',
    ]),
  )
const press = (name) => page.getByRole('button', { name, exact: true }).click()
test('升级 结构主分母、合并、排除减项、比较与损益', async () => {
  const amounts = [19, 18, 17, 16, 15, 14, 13, 12, 11, 10, -5]
  const names = [...amounts.map((_, i) => '项目' + i), '资产合计']
  await finance(0, names, {
    columns: [0, 0, 1, 1, 1],
    headers: ['上期', '占比', '本期', '占比', '百分点'],
    roles: ['value', 'ratio', 'value', 'ratio', 'pp'],
    ratioCols: [1, 3],
    changeCols: [null, 4],
    rows: chartRows(
      [...amounts, 140].map((n) => [n * 2, n / 140, n, n / 140, 0]),
    ),
    detailRows: amounts.map((_, i) => i),
    options: {
      notices: [],
      structure: {
        category: '资产结构',
        base: '资产合计',
        categories: { 资产结构: ['资产合计'], 损益结构: ['营业收入'] },
      },
    },
  })
  assert.match(
    await page.locator('.donut-center').innerText(),
    /资产合计[\s\S]*140/,
  )
  const legend = page.locator('.donut-legend')
  assert.match(await legend.innerText(), /其他（2 项）/)
  const slices = [19, 18, 17, 16, 15, 14, 13, 12, 21]
  const shares = await legend.locator('button b').allTextContents()
  assert.deepEqual(shares, slices.map((n) => ((n / 140) * 100).toFixed(2) + '%'))
  const total = shares.reduce((s, x) => s + parseFloat(x), 0)
  assert.ok(Math.abs(total - (145 / 140) * 100) < 0.05)
  // 从实际扇区周长扣除两条径向边，按内外半径之和还原圆心角。
  const angles = await page.locator('.donut path').evaluateAll((paths) =>
    paths.map((p) => ((p.getTotalLength() - 2 * (96 - 70)) / (96 + 70)) * 180 / Math.PI),
  )
  assert.equal(angles.length, slices.length)
  angles.forEach((angle, i) =>
    assert.ok(Math.abs(angle - (360 * slices[i]) / 145) < 0.1, String(angle)),
  )
  assert.ok(Math.abs(angles.reduce((a, b) => a + b) - 360) < 0.2)
  assert.doesNotMatch(await legend.innerText(), /项目10/)
  assert.match(await page.locator('.donut').innerText(), /1 项负值/)
  await legend.locator('button').first().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点4/)
  await page.getByLabel('结构图期间').selectOption('0')
  assert.match(await page.locator('.donut-center').innerText(), /280/)
  await press('两期双饼对比')
  assert.equal(await page.locator('.donut-center').count(), 2)
  await press('占比变动图（百分点）')
  assert.match(
    await page.locator('.chart svg').getAttribute('aria-label'),
    /百分点/,
  )
  await press('占比条形图')
  assert.equal(await page.locator('.chart rect').count(), 22)
  await page.evaluate(() =>
    Object.assign(data.options.structure, {
      category: '损益结构',
      base: '营业收入',
    }),
  )
  await page.getByLabel('结构类别').selectOption({ label: '损益结构' })
  await page.locator('.chart rect').first().waitFor()
  assert.match(
    await page.locator('.finance').innerText(),
    /损益各项目含正负抵消/,
  )
})
test('对方分级按一级归集、保留展开链、逐级联查和跨页输出', async () => {
  await page.evaluate(() => {
    const api = window.__TAURI_INTERNALS__
    const invoke = api.invoke
    window.restorePairs = () => (api.invoke = invoke)
    const accounts = [
      ['1002', '银行存款'],
      ['1002.01', '甲户'],
      ['1002.02', '乙户'],
      ['2221', '应交税费'],
      ['4103', '本年利润'],
    ]
    const group = (peerCode, peer, parents, hasChildren, debit, credit, count) => ({
      code: '1002', name: '银行存款', peerCode, peer, parents, hasChildren,
      level: parents.length + 1, debit, credit, count, voucherCount: count,
      types: [peerCode ? '直接对应' : '尚未确定'],
    })
    const groups = [
      group('', '', [], false, '0', '10', 1),
      group('1122', '应收账款', [], true, '501', '0', 501),
      group('1122.01', '甲类', ['1122'], true, '500', '0', 500),
      group('1122.01.01', '甲项', ['1122', '1122.01'], false, '500', '0', 500),
      group('1221', '其他应收款', [], true, '99', '30', 2),
      group('122101', '个人', ['1221'], false, '99', '30', 2),
    ]
    const detail = (i, peer, memo, dr, cr) => [
      '202601', '记-' + i, String(i), '2', ...accounts[i % 2 + 1], memo, '',
      peer.peer, peer.peerCode ? '2' : '', dr, cr, '0', peer.peerCode ? '直接' : '待核',
      'v' + i, '3', peer.peerCode,
    ]
    const items = Array.from({ length: 500 }, (_, i) => detail(i, groups[3], '收款' + i, '1', '0'))
    const details = {
      '1122': [...items, detail(500, groups[1], '一级直记', '1', '0')],
      '1122.01': items, '1122.01.01': items,
      '': [detail(501, groups[0], '待核付款', '0', '10')],
    }
    api.invoke = async (cmd, args) => {
      const { op, a } = args
      if (op === 'accountNames') return [...accounts, ...groups.slice(1).filter(g => g.peerCode !== '1221').map(g => [g.peerCode, g.peer])]
      if (a?.tabId?.endsWith('-list')) {
        if (op === 'query') window.listQuery = a.q
        return op === 'query' ? { count: accounts.length, epoch: 1 } : accounts
      }
      if (op === 'pairGroups') {
        if (a.accountScope === '2221') return {
          accountDirection: '贷',
          groups: [{ ...group('1002', '银行存款', [], false, '20', '5', 1), code: '2221', name: '应交税费' }],
        }
        if (a.accountScope === '4103') return {
          accountDirection: '',
          groups: [{ ...group('6001', '主营业务收入', [], false, '0', '100', 1), code: '4103', name: '本年利润' }],
        }
        if (a.accountScope === '1002.02') return {
          accountDirection: '借',
          groups: ['50004999999999.9999', '49995000000000.0001'].map((v, i) => ({
            ...group(String(4000 + i), '大额' + i, [], false, v, '0', 1),
            code: '1002.02', name: '乙户',
          })),
        }
        if (a.accountScope === '1002.01') return {
          accountDirection: '借',
          groups: Array.from({ length: 201 }, (_, i) => ({
            ...group(String(3000 + i), '科目' + i, [], false, '1', '0', 1),
            code: '1002.01', name: '甲户',
          })),
        }
        return { accountDirection: '借', groups: a.accountScope === '1002' ? groups : [] }
      }
      if (op === 'pairs') {
        const all = a.accountScope === '1002' ? details[a.peerScope] ?? [] : []
        const rows = window.shortPage && a.offset === 500 ? [] : all.slice(a.offset, a.offset + 500)
        return { total: String(all.length), rows, auto: false }
      }
      return invoke(cmd, args)
    }
    stageView('对方科目分析', ['202601'], { 2026: { from: 202601, to: 202601 } })
  })
  const levels = page.getByLabel('对方科目级次')
  const rows = page.locator('.stage tbody tr')
  const row = code => rows.filter({ has: page.locator('td:nth-child(2)', { hasText: code }) })
  const button = name => page.getByRole('button', { name, exact: true })
  async function output() {
    await page.evaluate(() => { window.clip = window.saved = null })
    await button('复制').click()
    await page.waitForFunction(() => window.clip)
    await button('导出 XLSX').click()
    await page.waitForFunction(() => window.saved?.snapshot)
    const { headers, rows } = await page.evaluate(() => saved.snapshot)
    assert.equal(await page.evaluate(() => clip), [headers, ...rows].map(r => r.join('\t')).join('\r\n'))
    return rows
  }
  try {
    const selectAccount=async (code, sub = false)=>{
      await button('本方科目').click()
      const toggle = page.getByLabel('显示明细科目')
      if (sub !== (await toggle.isChecked())) await toggle.click()
      const search=page.getByPlaceholder('搜索科目编码或名称')
      await search.fill(code)
      await search.press('Enter')
    }
    await page.waitForFunction(() => window.listQuery)
    assert.deepEqual(
      await page.evaluate(() => ({
        idle: window.listQuery?.idle,
        from: window.listQuery?.from,
        to: window.listQuery?.to,
      })),
      { idle: true, from: 202601, to: 202601 },
    )
    await button('本方科目').click()
    const search=page.getByPlaceholder('搜索科目编码或名称')
    const showSub = page.getByLabel('显示明细科目')
    const candidates = page.locator('.subject-picker [role=option]')
    assert.equal(await showSub.isChecked(), false)
    const topOptions = await candidates.allTextContents()
    assert.equal(topOptions.length, 3)
    assert.ok(!topOptions.some((t) => /1002\.01/.test(t)))
    await showSub.click()
    const allOptions = await candidates.allTextContents()
    assert.equal(allOptions.length, 5)
    await search.fill('甲户')
    assert.match(await page.getByRole('option',{name:/甲户/}).first().innerText(),/1002.01/)
    await search.fill('找不到的科目')
    assert.equal(await candidates.count(), 0)
    await search.fill('')
    assert.deepEqual(await candidates.allTextContents(), allOptions)
    await showSub.click()
    assert.deepEqual(await candidates.allTextContents(), topOptions)
    await search.press('Escape')
    assert.match(await button('本方科目').innerText(),/银行存款/)
    assert.equal(await levels.inputValue(), '1')
    await button('展开 1122').waitFor()
    assert.equal(await rows.count(), 3)
    assert.equal(await row('1122').locator('td').nth(3).innerText(), '83.50%')
    await button('展开 1122').click()
    assert.equal(await levels.inputValue(), 'custom')
    await button('展开 1122.01').click()
    assert.equal(await row('1122.01.01').locator('td span').first().evaluate(n => n.style.paddingLeft), '28px')
    const summary = await output()
    assert.equal(summary.length, 5)
    assert.equal(summary.find(r => r[1].startsWith('1122 '))[3], '83.50%')
    assert.equal(summary.find(r => r[1].startsWith('1221 '))[5], '75.00%')
    assert.ok(!summary.some(r => r[1].startsWith('122101')))
    await levels.selectOption('2')
    await button('展开 1122.01').click()
    assert.equal(await rows.count(), 6)
    await button('收起 1122').click()
    assert.equal(await rows.count(), 4)
    await levels.selectOption('leaf')
    assert.equal(await rows.count(), 3)
    assert.match(await row('1122.01.01').innerText(), /应收账款 \/ 甲项/)
    assert.match(await row('122101').innerText(), /其他应收款 \/ 个人/)
    await levels.selectOption('exact2')
    assert.equal(await rows.count(), 2)
    assert.match(await row('1122.01').innerText(), /应收账款 \/ 甲类/)
    await levels.selectOption('99')
    assert.equal(await rows.count(), 6)
    await button('收起 1122.01').dblclick()
    assert.equal(await button('返回去向汇总').count(), 0)
    await levels.selectOption('reset')
    await row('1122').dblclick()
    await page.getByText('收款0', { exact: true }).waitFor()
    assert.equal(await rows.count(), 500)
    assert.equal(await page.locator('th').nth(3).innerText(), '本方科目')
    assert.match(await rows.first().innerText(), /银行存款 \/ 甲户.*应收账款 \/ 甲项/)
    await button('下一页').click()
    await page.getByText('一级直记').waitFor()
    const all = await output()
    assert.equal(all.length, 501)
    assert.equal(all[500][2], '一级直记')
    assert.equal(all[1][3], '1002.02 银行存款 / 乙户')
    await rows.first().dblclick()
    assert.equal(await page.evaluate(() => link.voucher), 'v500')
    await page.evaluate(() => { window.shortPage = true; window.saved = null })
    await button('导出 XLSX').click()
    await page.getByText(/拆分结果变化/).waitFor()
    assert.equal(await page.evaluate(() => saved), null)
    await page.evaluate(() => { window.shortPage = false })
    await button('返回去向汇总').click()
    await levels.selectOption('3')
    for (const peer of ['1122.01 甲类', '1122.01.01 甲项']) {
      await row(peer).dblclick()
      await page.getByText('收款499').waitFor()
      assert.equal(await button('下一页').count(), 0)
      await button('返回去向汇总').click()
    }
    await row('尚未确定').dblclick()
    await page.getByText('待核付款').waitFor()
    assert.equal((await output())[0][4], '尚未确定')
    await button('返回去向汇总').click()
    await levels.selectOption('exact3')
    await selectAccount('1002.01', true)
    await button('下一页').click()
    assert.equal(await levels.inputValue(), '1')
    assert.equal(await rows.count(), 1)
    const across = await output()
    assert.equal(across.length, 201)
    assert.equal(across[200][0], '1002.01 银行存款 / 甲户')
    assert.equal(across[200][5], '无法计算')
    await selectAccount('1002.02', true)
    await row('4000').waitFor()
    assert.equal(await row('4000').locator('td').nth(3).innerText(), '50.00%')
    assert.equal(await page.locator('th').nth(2).innerText(), '借方流入')
    assert.equal(await page.locator('th').nth(4).innerText(), '贷方流出')
    await selectAccount('2221')
    await row('1002').waitFor()
    assert.equal(await page.locator('th').nth(2).innerText(), '借方流出')
    assert.equal(await page.locator('th').nth(4).innerText(), '贷方流入')
    await output()
    assert.deepEqual(
      await page.evaluate(() => [saved.snapshot.headers[2], saved.snapshot.headers[4]]),
      ['借方流出', '贷方流入'],
    )
    await selectAccount('4103')
    await row('6001').waitFor()
    assert.equal(await page.locator('th').nth(2).innerText(), '借方发生')
    assert.equal(await page.locator('th').nth(4).innerText(), '贷方发生')
    await output()
    assert.deepEqual(
      await page.evaluate(() => [
        saved.snapshot.headers[2],
        saved.snapshot.headers[4],
        saved.snapshot.colMeta[2].role,
        saved.snapshot.colMeta[4].role,
      ]),
      ['借方发生', '贷方发生', 'amount', 'amount'],
    )
  } finally {
    await page.evaluate(() => { window.shortPage = false; restorePairs() })
  }
})

test('全量与单张拆分无需设置时限', async () => {
  await page.evaluate(() =>
    stageView('分配明细', ['202601'], { 2026: { from: 202601, to: 202601 } }),
  )
  await page.getByRole('button', { name: '分配明细', exact: true }).click()
  await page.getByRole('radio').check()
  await page.getByRole('button', { name: '人工拆分' }).waitFor()
  assert.equal(await page.getByText(/毫秒/).count(), 0)
  assert.equal(await page.getByLabel(/拆分计算时限/).count(), 0)
  await page.getByText('开始全量拆分', { exact: true }).click()
  await page.getByText('重新拆分', { exact: true }).click()
  assert.deepEqual(
    await page.evaluate(() => calls.filter(x => x.op === 'split' && x.a.start).map(x => x.a)),
    [{ start: true }, { start: true, key: 'v1' }],
  )
})

test('复核 农村集体收益及收益分配结构只按基准绘制条形图', async () => {
  const category = '收益及收益分配结构'
  await finance(0, ['经营收入', '经营支出'], {
    columns: [0, 0, 1, 1],
    roles: ['value', 'ratio', 'value', 'ratio'],
    ratioCols: [1, 3],
    rows: chartRows([[80, 1, 100, 1], [20, 0.25, 40, 0.4]]),
    detailRows: [0, 1],
    options: {
      notices: [],
      structure: { category, base: '经营收入', categories: { [category]: ['经营收入'] } },
    },
  })
  assert.equal(await page.locator('.donut, button:text-is("饼图"), button:text-is("两期双饼对比")').count(), 0)
  assert.equal(await page.locator('.chart rect').count(), 4)
  assert.match(await page.locator('.chart svg').getAttribute('aria-label'), /占经营收入/)
  assert.match(await page.locator('.finance').innerText(), /正负抵消.*占经营收入/)
})
test('升级 集中度尾部补足、负余额、切片追溯和无分母', async () => {
  const names = Array.from({ length: 13 }, (_, i) => '客商' + i)
  const rows = chartRows(
    names.map((_, i) =>
      i === 12 ? [0, null, -20, null] : [10, 1 / 12, 10, 1 / 12],
    ),
  )
  const config = {
    columns: [0, 0, 1, 1],
    roles: ['value', 'ratio', 'value', 'ratio'],
    rows,
    options: {
      notices: [],
      concentration: [
        [5 / 12, 10 / 12],
        [5 / 12, 10 / 12],
      ],
    },
  }
  await finance(7, names, config)
  assert.match(
    await page.locator('.donut-center').innerText(),
    /CR5[\s\S]*CR10/,
  )
  assert.match(
    await page.locator('.donut').innerText(),
    /其余客商（4 家）[\s\S]*33.33%[\s\S]*40.00[\s\S]*剔除 1 家负余额/,
  )
  await page.locator('.donut svg path').first().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点3/)
  assert.match(await page.locator('.sheet tr.picked').innerText(), /客商0/)
  await page.locator('select:has(option:text-is("前十名"))').selectOption('10')
  assert.match(
    await page.locator('.donut-center').innerText(),
    /CR10[\s\S]*CR5/,
  )
  await page.locator('.donut-legend button').last().click()
  await page.locator('.donut-member').first().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点103/)
  await page.locator('select:has(option:text-is("前十名"))').selectOption('10')
  await press('金额排行条形图')
  assert.equal(await page.locator('.chart rect').count(), 10)
  await page.locator('select:has(option:text-is("全部排名"))').selectOption('0')
  assert.equal(await page.locator('.chart rect').count(), 13)
  assert.match(await page.locator('.chart g').last().textContent(), /客商12.*-20/)
  await page.locator('.chart rect').last().click()
  assert.match(await page.locator('.trace').innerText(), /计算节点123/)
  await finance(7, ['空'], { ...config, rows: chartRows([[0, null, 0, null]]) })
  assert.match(await page.locator('.finance').innerText(), /无可用占比/)
})
test('复核 历史集中度先筛正数，固定前五前十可全部落入其余客商', async () => {
  const names = Array.from({ length: 11 }, (_, i) => '客户' + (i + 1))
  await finance(7, names, {
    columns: [0, 0, 1, 1],
    roles: ['value', 'ratio', 'value', 'ratio'],
    rows: chartRows(names.map((_, i) => [i === 10 ? 100 : 0, i === 10 ? 1 : null, 10, 1 / 11])),
  })
  await page.getByLabel('分析期间').selectOption('0')
  const donut = page.locator('.donut')
  assert.match(await donut.innerText(), /客户11[\s\S]*100\.00%/)
  for (const k of ['5', '10']) {
    await page.locator('select:has(option:text-is("前十名"))').selectOption(k)
    assert.equal(await donut.locator('path').count(), 1)
    assert.match(await donut.innerText(), /其余客商（1 家）[\s\S]*100\.00%/)
  }
  await donut.locator('.donut-legend button').click()
  await donut.locator('.donut-member').click()
  assert.match(await page.locator('.trace').innerText(), /计算节点101/)
  assert.match(await page.locator('.sheet tr.picked').innerText(), /客户11/)
})
test('升级 年度展开只绘月度并能收起', async () => {
  await finance(
    1,
    ['营业收入', '营业成本', '毛利', '毛利率'],
    {
      options: {
        notices: [],
        annual: [
          {
            period: 202600,
            months: [
              { period: 202601, revenue: 1, cost: 1, gross: 0, margin: 0 },
            ],
          },
        ],
      },
    },
    [202601, 202612],
  )
  await page.getByLabel('展开 2026 年').click()
  assert.equal(await page.locator('.chart rect').count(), 3)
  assert.doesNotMatch(
    await page.locator('.chart svg').textContent(),
    /202[56]年/,
  )
  await press('收起至年度')
  assert.equal(await page.locator('.chart rect').count(), 6)
})
test('复核 费用缺依据或无法计算时列出缺项，无业务不阻止绘图', async () => {
  const names = ['销售费用', '管理费用', '研发费用', '财务费用', '期间费用合计']
  const rows = chartRows(names.map((_, i) => [10, i ? null : 100, null, null]))
  rows[1][1][5] = '缺依据'
  rows[3][1][5] = '无业务'
  await finance(2, names, { rows })
  await press('费用结构饼图')
  assert.equal(await page.locator('.donut path').count(), 0)
  const note = await page.locator('.finance [role=alert]').innerText()
  assert.match(note, /管理费用.*缺依据.*研发费用.*无法计算/)
  assert.doesNotMatch(note, /财务费用/)
  await page.getByLabel('分析期间').selectOption('0')
  assert.equal(await page.locator('.donut path').count(), 4)
  rows[1][1][5] = rows[2][1][5] = '无业务'
  await finance(2, names, { rows })
  await press('费用结构饼图')
  assert.equal(await page.locator('.donut path').count(), 1)
})
test('复核 仅末级同名费用保留分组，费用对照名保留内部中点', async () => {
  const names = ['销售费用 · 招待费', '管理费用 · 招待费', '财务费用 · 华东 · 上海']
  const accounts = [['660101', '招待费'], ['660201', '招待费'], ['660301', '上海'], ['6603', '财务费用']]
  const detailCodes = Object.fromEntries(names.map((name, i) => [name, [accounts[i][0]]]))
  await finance(2, [...names, '销售费用', '管理费用', '财务费用'], {
    options: { notices: [], expenseBases: [], detailCodes },
  }, undefined, { accounts })
  await page.getByPlaceholder('筛选项目').fill('招待费')
  const rows = page.locator('.sheet tbody tr')
  const labels = await rows.locator('td:first-child').allInnerTexts()
  assert.deepEqual(labels.map((s) => s.trim()), names.slice(0, 2))
  await rows.nth(1).locator('td.num').first().dblclick()
  assert.match(await page.locator('.trace strong').innerText(), /管理费用 · 招待费/)
  await page.getByPlaceholder('筛选项目').fill('上海')
  assert.match(await rows.innerText(), /财务费用 \/ 华东 · 上海/)
})
test('复核 收入成本对照名取末尾指标，兼容带空格和紧邻中点', async () => {
  const names = ['科目：华东 · 上海·收入', '科目：华东 · 杭州 · 成本']
  const accounts = [['6001', '主营业务收入'], ['600101', '上海'], ['6401', '主营业务成本'], ['640101', '杭州']]
  const detailCodes = { [names[0]]: ['600101'], [names[1]]: ['640101'] }
  await finance(1, names, {
    categories: ['科目', '科目'], options: { notices: [], detailCodes },
  }, undefined, { accounts })
  const rows = page.locator('.sheet tr:not(.summary):has(td[data-state])')
  assert.match(await rows.first().innerText(), /主营业务收入 \/ 华东 · 上海·收入/)
  await rows.last().locator('td.num').first().dblclick()
  assert.match(await page.locator('.trace strong').innerText(), /主营业务成本 \/ 华东 · 杭州 · 成本/)
})
test('升级 费用堆叠、分组、饼图、负数自动回退', async () => {
  const names = ['销售费用', '管理费用', '期间费用合计']
  await finance(2, names)
  const xs = () =>
    page
      .locator('.chart [data-series] rect:first-of-type')
      .evaluateAll((ns) => ns.map((n) => n.getAttribute('x')))
  let x = await xs()
  assert.equal(x[0], x[2])
  await press('分组柱')
  x = await xs()
  assert.notEqual(x[0], x[2])
  await press('费用结构饼图')
  assert.equal(await page.locator('.donut svg path').count(), 2)
  await finance(2, names, {
    rows: chartRows([
      [10, 20, 10, 1],
      [5, -5, -10, -2],
      [15, 15, 0, 0],
    ]),
  })
  x = await xs()
  assert.notEqual(x[0], x[2])
  await press('费用结构饼图')
  assert.match(await page.locator('.donut').innerText(), /1 项负值/)
})
for (const [kind, overview, names] of [
  [3, '核心指标', ['毛利率', '销售净利率', '净资产收益率']],
  [4, '短期偿债', ['资产负债率', '流动比率', '速动比率']],
  [5, '周转天数', ['存货周转天数', '应收账款周转天数', '应付账款周转天数']],
  [6, '增长率', ['营业收入', '净利润', '资产合计']],
])
  test('升级 ' + overview + '总览、选行及返回', async () => {
    await finance(kind, names, {
      options: {
        notices: [],
        chartMetric: [
          [81, 0.3],
          [82, 0.4],
        ],
      },
    })
    const count = kind === 3 ? 4 : kind === 6 ? 4 : 3
    const legend = page.locator('.chart-legend > span')
    assert.equal(await legend.count(), count)
    if (kind === 4) assert.equal(await page.locator('.chart-guide').count(), 2)
    if (kind === 3) assert.equal(await page.locator('.chart rect').count(), 0)
    await page.locator('.sheet tbody tr td').first().click()
    assert.equal(await legend.count(), kind === 6 ? 2 : 1)
    if (kind === 4)
      assert.match(
        await page.locator('.chart').textContent(),
        /70%.*经验参考线/,
      )
    await press('返回' + overview + '总览')
    assert.equal(await legend.count(), count)
  })
test('升级 首条预警及两期红柱、三期红点', async () => {
  const names = ['正常', '预警']
  const hits = { '1:1': '超出' }
  await finance(8, names, { hits, categories: ['资产', '资产'] })
  assert.match(await page.locator('tr[aria-current=true]').innerText(), /预警/)
  assert.equal(
    await page.locator('.chart rect[fill="var(--danger)"]').count(),
    1,
  )
  await finance(8, names, {
    hits,
    categories: ['资产', '资产'],
    columns: [0, 1, 2, 2],
    periods: [202401, 202501, 202601].map((to) => ({
      from: to,
      to,
      label: String(to),
    })),
  })
  assert.equal(
    await page.locator('.chart circle[fill="var(--danger)"]').count(),
    1,
  )
})
test('升级 实际样式窄窗图例换行、大额刻度不越界', async () => {
  const css = await page.addStyleTag({ path: 'src/stage.css' })
  try {
    await page.evaluate(() => {
      document.querySelector('#app').className = 'stage'
      document.querySelector('#app').style.width = '630px'
      show('Chart', {
        labels: ['本期'],
        series: Array.from({ length: 6 }, (_, i) => ({
          name: '管理费用 / 很长的科目名称' + i,
          values: [i === 5 ? 0.5 : 200000000],
          right: i === 5,
          line: i === 5,
        })),
      })
    })
    await page.locator('.chart-legend').waitFor()
    assert.ok(
      await page.evaluate(() => {
        const el = document.querySelector('.chart-legend')
        const boxes = Array.from(el.children, (n) => n.getBoundingClientRect())
        const svg = document.querySelector('.chart svg')
        return (
          el.scrollWidth <= el.clientWidth &&
          boxes.at(-1).top > boxes[0].top &&
          boxes.every((b, i) =>
            boxes
              .slice(i + 1)
              .every((c) => b.right <= c.left || b.bottom <= c.top),
          ) &&
          [...svg.querySelectorAll('text.num')].every((n) => n.getBBox().x >= 0)
        )
      }),
    )
    const ticks = page.locator('.chart svg text[x="122"]')
    assert.deepEqual(await ticks.allTextContents(), ['亿元', '0', '0.5', '1', '1.5', '2'])
    assert.equal(await page.locator('.chart svg text[x="963"]').last().textContent(), '50%')
    assert.match(await page.locator('.chart-legend').innerText(), /右轴/)
    for (const [unit, top] of [['万元', '20,000'], ['百万元', '200']]) {
      await page.evaluate((unit) => show('Chart', {
        unit, labels: ['本期'], series: [{ name: '金额', values: [200000000] }],
      }), unit)
      await page.locator('.chart svg > text').filter({ hasText: unit }).waitFor()
      assert.equal(await ticks.first().textContent(), unit)
      assert.equal(await ticks.last().textContent(), top)
    }
  } finally {
    await css.evaluate((el) => (el.disabled = true))
    await page.locator('#app').evaluate((el) => {
      el.className = ''
      el.style.width = ''
    })
  }
})

test('纵轴金额按千分位分组，极值保留科学计数法', async () => {
  for (const [value, ticks] of [
    [200000, ['0', '50,000', '100,000', '150,000', '200,000']],
    [2e16, ['0', '5.00e+7', '1.00e+8', '1.50e+8', '2.00e+8']],
  ]) {
    await page.evaluate((value) => show('Chart', {
      labels: ['本期'], series: [{ name: '刻度' + value, values: [value] }],
    }), value)
    await page.locator('.chart-legend').filter({ hasText: '刻度' + value }).waitFor()
    const axis = page.locator('.chart svg text.num[x="122"]')
    assert.deepEqual(await axis.allTextContents(), ticks)
    assert.ok(await axis.evaluateAll(nodes => nodes.every(n => n.getBBox().x >= 0)))
  }
})

test('复核 表内元与图表纵轴自动缩放分别说明', async () => {
  await finance(2, ['管理费用'], { rows: chartRows([[100, 200000000, 0, 0]]) })
  assert.equal(await page.locator('.chart svg > text').first().textContent(), '亿元')
  assert.match(await page.locator('.band').innerText(), /表内元.*图表金额自动缩放，单位见纵轴/)
})
test('升级 账簿一级名、页签、凭证、余额树及编码保持原样', async () => {
  const subjects = [
    ['2221', '应交税费'],
    ['2221.17', '待认证进项税'],
    ['2241', '其他应付款'],
    ['2241.04', '其他'],
    ['2241.05', '借款'],
  ]
  await page.evaluate((rows) => (window.subjects = rows), subjects)
  const showLedger = async (name, i, extra = {}) => {
    await page.evaluate(
      ([name, i, extra]) => {
        window.subject = subjects[i]
        return ledger({ page: name, code: subjects[i][0], ...extra })
      },
      [name, i, extra],
    )
    if (name !== '凭证' && name !== '明细')
      await page.waitForFunction(() =>
        [...document.querySelectorAll('.row [role=gridcell]')].some((el) =>
          el.textContent.includes(subject[1]),
        ),
      )
  }
  const field = (k) =>
    page.locator('.row [role=gridcell][data-field="' + k + '"]').first()
  try {
    await showLedger('序时账', 1)
    assert.equal(
      await field('account').innerText(),
      '2221.17 应交税费 / 待认证进项税',
    )
    assert.equal(
      await field('account').getAttribute('title'),
      '应交税费 / 待认证进项税',
    )
    await showLedger('辅助余额', 3)
    assert.equal(await field('name').innerText(), '其他应付款 / 其他')
    assert.match(
      await page.locator('option[value="2241.04"]').first().textContent(),
      /2241.04 其他应付款 \/ 其他/,
    )
    await showLedger('明细', 4)
    await page.waitForFunction(
      () => tabTitle === '其他应付款 / 借款 · 科目明细账',
    )
    assert.equal(await page.evaluate(() => view.q.code), '2241.05')
    const quick = page.getByLabel('科目速切')
    await quick.focus()
    await quick.pressSequentially('2221.17')
    await quick.press('Enter')
    assert.equal(await page.evaluate(() => view.q.code), '2221.17')
    assert.equal(await quick.inputValue(), '2221.17 应交税费 / 待认证进项税')
    await showLedger('凭证', 1, { voucher: '["202601","记","1"]' })
    assert.match(
      await page.locator('.voucher-account').first().innerText(),
      /应交税费 \/ 待认证进项税/,
    )
    for (const [i, extra, expected] of [
      [1, { levelMode: 'leaf' }, '应交税费 / 待认证进项税'],
      [1, { search: '待认证' }, '应交税费 / 待认证进项税'],
      [1, { level: 2 }, '待认证进项税'],
      [0, { search: '应交' }, '应交税费'],
    ]) {
      await showLedger('余额', i, { code: '', ...extra })
      assert.equal((await field('name').innerText()).trim(), expected)
    }
  } finally {
    await page.evaluate(() => (window.subjects = undefined))
  }
})
test('复核 同码异名速切回车保留编码，旧标签也不能作为编码查询', async () => {
  try {
    await page.evaluate(() => {
      window.directory = [['1122', '应收账款']]
      window.subject = ['1122', '科目名称冲突待核']
      window.subjects = [subject]
      return ledger({ page: '明细', code: '1122' })
    })
    const quick = page.getByLabel('科目速切')
    await page.locator('datalist option[value="1122 科目名称冲突待核"]').waitFor({ state: 'attached' })
    assert.equal(await quick.inputValue(), '1122 应收账款')
    await quick.press('Enter')
    assert.equal(await page.evaluate(() => view.q.code), '1122')
    await quick.fill('1122 原应收款')
    await quick.press('Enter')
    assert.equal(await page.evaluate(() => view.q.code), '1122')
    await quick.fill('1122 科目名称冲突待核')
    await quick.press('Enter')
    assert.equal(await page.evaluate(() => view.q.code), '1122')
  } finally {
    await page.evaluate(() => { window.subjects = window.directory = undefined })
  }
})
test('升级 多级路径、无上级和已带前缀不重复', async () => {
  const result = await page.evaluate(() => {
    const { buildAccountHierarchy, formatAccountName } = accountFormat
    const h = buildAccountHierarchy(
      [
        ['6602', '管理费用'],
        ['6602.19', '业务管理费'],
        ['6602.19.01', '职工薪酬'],
        ['660201', '差旅费'],
      ].map(([code, name]) => ({ code, name })),
    )
    return [
      h.get('6602.19.01').fullPath,
      accountFormat.accountDisplay(h).path('6602.19.01', '历史工资'),
      accountFormat.accountDisplay(h).path('6602', '原管理费用'),
      formatAccountName('660201', '差旅费', h),
      formatAccountName('1122.01', '其他', h),
      ...[
        '管理费用',
        '管理费用/工资',
        '管理费用-工资',
        '管理费用 / 工资',
        '管理费用 · 工资',
      ].map((n) => formatAccountName('6602.19', n, h)),
    ]
  })
  assert.deepEqual(result, [
    '管理费用 / 业务管理费 / 职工薪酬',
    '管理费用 / 业务管理费 / 历史工资',
    '原管理费用',
    '管理费用 / 差旅费',
    '其他',
    '管理费用',
    '管理费用/工资',
    '管理费用-工资',
    '管理费用 / 工资',
    '管理费用 · 工资',
  ])
})

test('升级 重导目录刷新和月度明细按一级名称搜索', async () => {
  try {
    await page.evaluate(() => {
      window.calls = []
      window.subject = ['6602.01', '差旅费']
      window.subjects = [['6602', '管理费用'], subject]
      window.sampleBook = {
        org: '示例单位',
        path: '示例',
        revision: 1,
        start: 202601,
        end: 202601,
        periods: ['202601'],
        years: {
          2026: {
            from: 202601,
            to: 202601,
            missing: [],
            adjustments: [],
            cumulative: [],
          },
        },
      }
      reloadLedger(sampleBook, subject[0])
    })
    await page.waitForFunction(() => tabTitle.includes('管理费用 / 差旅费'))
    await page.evaluate(() => {
      subjects[0][1] = '销售费用'
      reloadLedger({ ...sampleBook, revision: 2 }, subject[0])
    })
    await page.waitForFunction(() => tabTitle.includes('销售费用 / 差旅费'))
    await page.evaluate(() =>
      stageView('月间分析', sampleBook.periods, sampleBook.years),
    )
    await press('添加对比项目')
    await page.getByPlaceholder('搜索科目或辅助').fill('销售费用')
    assert.match(
      await page.locator('button[data-code="6602.01"]').innerText(),
      /销售费用 \/ 差旅费/,
    )
    await page.locator('button[data-code="6602.01"]').click()
    assert.match(
      await page.locator('.monthly th').last().innerText(),
      /销售费用 \/ 差旅费/,
    )
    assert.match(
      await page.locator('.chart-legend').innerText(),
      /销售费用 \/ 差旅费/,
    )
  } finally {
    await page.evaluate(() => (window.subjects = undefined))
  }
})
test('升级 客商独立排名按当期节点联动，区分相同名称', async () => {
  const row = (id, v) => [
    [id, v],
    [id + 1, v / 100],
    [id + 2, v / 100],
  ]
  const names = ['同名', '同名']
  await finance(7, ['甲公司', '乙公司'], {
    options: {
      notices: [],
      rankings: [0, 1].map((k) => ({
        period: { to: k ? 202606 : 202506 },
        headers: ['余额', '占比', '累计占比'],
        names: k ? ['甲公司', '乙公司'] : names,
        concentration: [1, 1],
        rows: [row(101 + k, 60), row(201 + k, 40)],
      })),
    },
  })
  await page.getByLabel('分析期间').selectOption('0')
  await page.locator('.donut-legend button').nth(1).click()
  assert.match(await page.locator('.trace').innerText(), /计算节点201/)
  assert.match(
    await page.locator('.ranking tr.picked').innerText(),
    /202506.*2/,
  )
  const summary = page.locator('.band > b.num')
  assert.equal(await summary.innerText(), '同名 · 40.00')
  await page.getByLabel('分析期间').selectOption('1')
  assert.equal(await page.locator('.ranking tr.picked').count(), 0)
  assert.equal(await summary.innerText(), '甲公司 · 60.00')
  await page.locator('.donut-legend button').nth(1).click()
  assert.equal(await summary.innerText(), '乙公司 · 40.00')
  assert.match(await page.locator('.trace').innerText(), /计算节点202/)
})

test('升级 首条预警在第二页也能定位', async () => {
  const names = Array.from({ length: 83 }, (_, i) => '项目' + i)
  await finance(8, names, {
    categories: names.map(() => '资产'),
    hits: { '81:1': '异常' },
  })
  await page.locator('.sheet tr[aria-current=true]').waitFor()
  assert.match(
    await page.locator('.sheet tr[aria-current=true]').innerText(),
    /项目81/,
  )
})

test('升级 勾稽体检的明细、核对依据和核实窗口使用同一科目名', async () => {
  await page.evaluate(() => {
    const api = window.__TAURI_INTERNALS__
    const invoke = api.invoke
    window.restoreAudit = () => (api.invoke = invoke)
    api.invoke = async (cmd, args) => {
      const item = '科目余额变动'
      if (args.op === 'accountNames')
        return [
          ['2241', '其他应付款'],
          ['2241.04', '其他'],
        ]
      if (args.op === 'auditOverview')
        return {
          revision: 1,
          coverage: [],
          pending: 1,
          acked: 0,
          groups: [
            {
              item,
              status: '有差异',
              pending: 1,
              acked: 0,
              count: 1,
              rowCount: 1,
            },
          ],
        }
      if (args.op === 'auditPage')
        return {
          revision: 1,
          rows: [
            {
              cells: ['202601', item, '有差异', '2241.04', '', '', '', '', ''],
              groupKey: '1',
              ackStatus: '待核实',
              rowCount: 1,
            },
          ],
        }
      return invoke(cmd, args)
    }
    stageView('体检', ['202601'], { 2026: { from: 202601, to: 202601 } })
  })
  try {
    const label = '2241.04 其他应付款 / 其他'
    await page.locator('.audit-list').getByText(label, { exact: true }).waitFor()
    await page.locator('.audit-proof').getByText(label, { exact: true }).waitFor()
    const dialog = page.locator('dialog[open]')
    await page.getByText('标为已核实', { exact: true }).click()
    assert.ok((await dialog.innerText()).includes(label))
    await page.keyboard.press('Escape')
  } finally {
    await page.evaluate(() => restoreAudit())
  }
})

async function showVoucherRows(extra = 0) {
  await page.evaluate((extra) => {
    window.drilled = []
    const colKeys = ['memo', 'code', 'name', 'dims', 'dr', 'cr', 'day', 'voucherMark']
    const makeRow = (id, memo, code, name, dims, dr, cr) =>
      Object.assign([memo, code, name, dims, dr, cr, '2025-02-10', ''], {
        rowId: id,
        markKey: 'm-' + id,
      })
    const rows = [
      makeRow('r1', '甲业务借方', '1122', '应收账款', '客户:甲公司', '366775.00', ''),
      makeRow('r2', '乙业务贷方', '2205', '合同负债', '客户:乙公司', '', '23694.69'),
      makeRow('r3', '甲业务销项', '2221.01.02', '销项税额', '', '', '42171.58'),
      makeRow('r4', '乙业务借方', '1122', '应收账款', '客户:乙公司', '26775.00', ''),
    ]
    for (let i = 0; i < extra; i++) {
      rows.push(makeRow('x' + i, '业务', '1122', '应收账款', '客户:丙公司', '', ''))
    }
    const info = {
      epoch: 1,
      count: rows.length,
      cols: ['摘要', '科目编码', '科目名称', '辅助核算', '借方金额', '贷方金额', '日期', '勾选'],
      colKeys,
      rows,
      directory: {
        years: [2025],
        periods: ['202502'],
        words: ['记'],
        path: { year: 2025, rawp: '202502', word: '记' },
        current: { v: '["202502","记","10"]', no: '10' },
        index: 0,
        count: 1,
        numbers: [{ v: '["202502","记","10"]', no: '10' }],
      },
    }
    show('VoucherPaper', {
      info,
      hit: { v: '["202502","记","10"]', source: 'm-r3', count: 1 },
      org: '示例账套',
      position: { top: 0, left: 0 },
      accounts: [
        ['1122', '应收账款'],
        ['2205', '合同负债'],
        ['2221', '应交税费'],
        ['2221.01.02', '销项税额'],
      ],
      drill: (code, name, aux) => window.drilled.push([code, name, aux ?? '']),
      save: () => {},
      actions: () => ({}),
      error: () => {},
    })
  }, extra)
  await page.locator('.voucher-paper tbody tr').first().waitFor()
}

test('长凭证默认展开所有辅助并保留逐行和全部收起', async () => {
  await showVoucherRows(36)
  const details = page.locator('.voucher-paper .voucher-dims')
  assert.equal(await details.count(), 39)
  await page.getByLabel('切换本行辅助').first().click()
  assert.equal(await details.count(), 38)
  await page.getByText('收起全部辅助', { exact: true }).click()
  assert.equal(await details.count(), 0)
  await page.getByText('展开全部辅助', { exact: true }).click()
  assert.equal(await details.count(), 39)
})

test('升级 凭证查阅支持整行拖拽重排分录与恢复原序', async () => {
  await showVoucherRows()
  const order = () =>
    page
      .locator('.voucher-paper tbody tr')
      .evaluateAll((trs) => trs.map((tr) => tr.dataset.rowId))
  assert.deepEqual(await order(), ['r1', 'r2', 'r3', 'r4'])
  assert.equal(await page.getByRole('button', { name: '恢复原序' }).count(), 0)

  // 横向划选文字不触发整行拖拽
  const r1Memo = await page.locator('.voucher-paper tbody tr[data-row-id="r1"] td[data-key="memo"]').boundingBox()
  await page.mouse.move(r1Memo.x + 25, r1Memo.y + r1Memo.height / 2)
  await page.mouse.down()
  await page.mouse.move(r1Memo.x + 95, r1Memo.y + r1Memo.height / 2 + 1)
  await page.mouse.up()
  assert.deepEqual(await order(), ['r1', 'r2', 'r3', 'r4'])

  // 纵向拖拽第 4 行到第 2 行之前（与乙业务贷方紧邻）
  const r4Box = await page.locator('.voucher-paper tbody tr[data-row-id="r4"]').boundingBox()
  const r2Box = await page.locator('.voucher-paper tbody tr[data-row-id="r2"]').boundingBox()
  await page.mouse.move(r4Box.x + 120, r4Box.y + r4Box.height / 2)
  await page.mouse.down()
  await page.mouse.move(r2Box.x + 120, r2Box.y + 4, { steps: 6 })
  await page.mouse.up()
  assert.deepEqual(await order(), ['r1', 'r4', 'r2', 'r3'])
  assert.equal(await page.getByRole('button', { name: '恢复原序' }).count(), 1)
  // 命中行高亮随分录移动，借贷合计不变
  assert.equal(
    await page.locator('.voucher-paper tbody tr.source').getAttribute('data-row-id'),
    'r3',
  )
  // 双击科目下钻与点击辅助折叠按钮仍正常
  await page.locator('.voucher-paper tbody tr[data-row-id="r4"] td.voucher-account').dblclick()
  assert.deepEqual(await page.evaluate(() => window.drilled), [['1122', '应收账款', '']])
  await page.locator('.voucher-paper tbody tr[data-row-id="r4"] .branch-toggle').click()
  assert.match(
    await page.locator('.voucher-paper tbody tr[data-row-id="r4"] td[data-key="dims"]').innerText(),
    /1 项辅助/,
  )
  // 把手键盘上下移动
  await page.locator('.voucher-paper tbody tr[data-row-id="r3"] .drag-grip').focus()
  await page.keyboard.press('ArrowUp')
  assert.deepEqual(await order(), ['r1', 'r4', 'r3', 'r2'])
  // 一键恢复原序
  await page.getByRole('button', { name: '恢复原序' }).click()
  assert.deepEqual(await order(), ['r1', 'r2', 'r3', 'r4'])
  assert.equal(await page.getByRole('button', { name: '恢复原序' }).count(), 0)
})

async function stageFixture(t, name, setup) {
  const viewport = page.viewportSize()
  const styles = []
  t.after(async () => {
    await page.evaluate(() => {
      window.__TAURI_INTERNALS__.invoke = window.originalInvoke
      window.removeEventListener('ledger-revision', window.refreshFixture)
    })
    for (const style of styles) await style.evaluate((el) => el.remove())
    await page.setViewportSize(viewport)
  })
  for (const file of ['style', 'stage', 'workspace'])
    styles.push(await page.addStyleTag({ path: 'src/' + file + '.css' }))
  await page.evaluate(() => {
    window.originalInvoke = window.__TAURI_INTERNALS__.invoke
    window.writes = []
    window.refreshFixture = () => refreshStage(1 + writes.length)
    window.addEventListener('ledger-revision', refreshFixture)
  })
  await page.evaluate(setup)
  await page.evaluate((tab) => {
    stageView(tab, ['202601', '202611'], { 2026: { from: 202601, to: 202611 } })
  }, name)
}

const action = (name) => page.getByRole('button', { name, exact: true })
const mappingRow = (code) =>
  page.locator('.center tbody tr').filter({
    has: page.getByText(code, { exact: true }),
  })
async function mappingFixture(t) {
  await stageFixture(t, '科目映射', () => {
    const leaves = Array.from({ length: 24 }, (_, i) => [
      '5501.' + String(i + 1).padStart(2, '0'),
      '工序' + (i + 1),
    ])
    const names = Object.fromEntries([...leaves, ['1002', '银行存款'], ['6999', '零发生']])
    const catalog = Object.fromEntries(
      Object.entries({
        资产: ['无形资产', '存货', '货币资金', '商誉'],
        负债: ['应付账款'], 权益: ['实收资本'], 收入: ['营业收入'], 费用: ['管理费用', '营业成本'],
      }).flatMap(([kind, items]) => items.map((item) => [item, { kind, item, side: 1, show: 1, add: 1 }])),
    )
    const maps = {}
    window.__TAURI_INTERNALS__.invoke = async (cmd, { op, a }) => {
      calls.push({ op, a })
      if (op === 'accountNames') return [['5501', '服务成本'], ...Object.entries(names)]
      if (op === 'history') return { templates: [], batches: [] }
      if (op === 'analysisPrefs') return { baseRev: 1 }
      if (op === 'reportsMultiYear') {
        const coverage = { from: 202600 + (a.fromMonth ?? 1), to: 202600 + (a.toMonth ?? 12) }
        return {
          columns: [
            {
              year: 2026,
              coverage,
              names,
              catalog,
              baseRev: String(writes.length),
              accounts: { 1002: { item: '货币资金' }, 5501.03: { item: '存货' }, ...maps },
              pending: leaves
                .slice(0, 2)
                .filter(([code]) => !maps[code])
                .map(([code], i) => ({
                  code,
                  opening: '0',
                  dr: '1',
                  cr: '0',
                  closing: i ? '0.01' : '90071992547409.91',
                })),
              settings: { maps: { ...maps }, forms: {}, groups: [] },
              version: '一般企业',
              versions: { 一般企业: [2000, 2099] },
              income: [['营业收入'], ['营业成本'], ['管理费用']],
              balance: [['货币资金'], ['存货'], ['资产合计'], ['无形资产'], ['应付账款'], ['实收资本']],
              trace: [],
            },
          ],
        }
      }
      if (op === 'query')
        return { count: 2, epoch: 1, colKeys: ['code', 'opening', 'dr', 'cr', 'dir', 'closing'] }
      if (op === 'page')
        return [
          ['1002', '2', '3', '1', '借', '4.00'],
          ['5501.03', '0', '0', '1', '贷', '1.00'],
        ]
      if (op === 'patchMapping') {
        writes.push(a.patch)
        for (const { code, item } of a.patch) {
          if (item) maps[code] = item
          else delete maps[code]
        }
      }
      if (op === 'patchMapping') return { baseRev: String(writes.length) }
      if (op === 'previewMapping')
        return {
          baseRev: String(writes.length),
          changes: [{ item: '存货', before: '12.34', after: '56.78', formula: false }],
          profitDelta: '0.00',
        }
      if (op === 'reports' && a.from === 202501)
        return { names, accounts: { 1002: { item: '存货' } } }
      return originalInvoke(cmd, { op, a })
    }
  })
  await mappingRow('1002').waitFor()
}

test('映射表按年中实际区间读取报表和期末余额', async (t) => {
  await mappingFixture(t)
  await mappingRow('1002').getByText('4.00').waitFor()
  assert.deepEqual(
    await page.evaluate(() =>
      calls.filter(({ op }) => op === 'query').map(({ a }) => [a.q.from, a.q.to]),
    ),
    [[202601, 202611]],
  )
})

test('映射表一级默认折叠、定点汇总、全选和半选', async (t) => {
  await mappingFixture(t)
  const parent = mappingRow('5501')
  assert.equal(await page.locator('.center tbody tr').count(), 3)
  assert.match(await page.locator('.center tbody tr').first().innerText(), /待映射 2 \/ 24 项/)
  assert.match(await parent.innerText(), /90,071,992,547,408\.92/)
  await page.locator('.center thead input').check()
  await action('批量改归属 26').waitFor()
  await parent.getByRole('checkbox').uncheck()
  await action('批量改归属 2').waitFor()
  await action('全部展开').click()
  await mappingRow('5501.01').getByRole('checkbox').check()
  assert.ok(await parent.getByRole('checkbox').evaluate((el) => el.indeterminate))
  await action('全部收起').click()
  assert.equal(await mappingRow('5501.01').count(), 0)
})

test('映射表免映射、只看待映射和搜索仅选择命中明细', async (t) => {
  await mappingFixture(t)
  assert.match(await mappingRow('6999').innerText(), /余额为零 · 免映射/)
  await page.getByLabel('只看待映射').check()
  assert.equal(await mappingRow('6999').count(), 0)
  await page.locator('.center thead input').check()
  await action('批量改归属 2').waitFor()
  await page.getByPlaceholder('搜索科目').fill('工序2')
  await mappingRow('5501.02').waitFor()
  assert.equal(await mappingRow('5501.01').count(), 0)
  await page.locator('.center thead input').check()
  await action('批量改归属 1').waitFor()
})

test('映射表整类归属、明细覆盖和撤销均保留预览', async (t) => {
  await mappingFixture(t)
  const parent = mappingRow('5501')
  async function change(row, item) {
    await row.getByText('改归属').click()
    await page.getByLabel('归入项目').selectOption(item)
    await action('预览影响').click()
    await page.getByText('净利润影响').waitFor()
    await action('确认修改').click()
  }
  await change(parent, '存货')
  await parent.getByText('存货', { exact: true }).waitFor()
  await parent.locator('button[aria-expanded]').click()
  await change(mappingRow('5501.02'), '营业成本')
  await parent.getByText('多项归属（2 项）').waitFor()
  assert.match(await mappingRow('5501.01').innerText(), /存货/)
  assert.match(await mappingRow('5501.02').innerText(), /营业成本/)
  assert.deepEqual(await page.evaluate(() => writes.map((x) => x.length)), [24, 1])
  assert.ok(
    await page.evaluate(() =>
      calls
        .filter(({ op }) => op === 'previewMapping' || op === 'patchMapping')
        .every(({ a }) => a.from === 202601 && a.to === 202611),
    ),
  )
  await action('撤销修改').click()
  await parent.getByText('存货', { exact: true }).waitFor()
})

test('选择归属后直接快速保存，无自动预览', async (t) => {
  await mappingFixture(t)
  await mappingRow('5501').getByText('改归属').click()
  await page.getByLabel('归入项目').selectOption('存货')
  assert.ok(await action('确认修改').isEnabled())
  await action('确认修改').click()
  await mappingRow('5501').getByText('存货', { exact: true }).waitFor()
  assert.deepEqual(
    await page.evaluate(() => calls.filter(({ op }) => op.endsWith('Mapping'))
      .map(({ op, a }) => [op, a.fast, a.baseRev])),
    [['patchMapping', true, '0']],
  )
})

test('归属手动预览后改选或修改方向清空旧结果', async (t) => {
  await mappingFixture(t)
  await mappingRow('1002').getByText('改归属').click()
  const select = page.getByLabel('归入项目')
  await select.selectOption('存货')
  for (const next of ['无形资产', '方向']) {
    await action('预览影响').click()
    await page.getByText('改前 → 改后', { exact: false }).waitFor()
    await page.getByText('12.34', { exact: true }).waitFor()
    await page.getByText('56.78', { exact: true }).waitFor()
    await page.getByText('净利润影响').waitFor()
    if (next === '方向') {
      await page.getByText('高级设置').click()
      await page.getByLabel('取数方向').selectOption('-1')
    } else await select.selectOption(next)
    assert.equal(await page.getByText('净利润影响').count(), 0)
  }
  assert.equal(await page.evaluate(() => calls.filter(({ op }) => op === 'previewMapping').length), 2)
  await page.keyboard.press('Escape')
})

test('沿用上年、恢复默认和取消映射都能直接确认，迟到的预览丢弃', async (t) => {
  await mappingFixture(t)
  await mappingRow('1002').getByText('改归属').click()
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke
    window.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (args.op === 'previewMapping')
        await new Promise((resolve) => { window.releasePreview = resolve })
      return invoke(cmd, args)
    }
  })
  await action('沿用上年').click()
  await action('确认修改').waitFor()
  assert.equal(await page.getByLabel('归入项目').inputValue(), '存货')
  await action('预览影响').click()
  assert.ok(await action('确认修改').isEnabled())
  for (const name of ['恢复默认', '取消映射']) {
    await action(name).click()
    assert.equal(await page.getByLabel('归入项目').inputValue(), name)
    assert.ok(await action('确认修改').isEnabled())
  }
  await page.evaluate(() => releasePreview())
  await page.waitForFunction(() => calls.some(({ op }) => op === 'previewMapping'))
  assert.equal(await page.getByText('净利润影响').count(), 0)
  await page.keyboard.press('Escape')
})

test('归属项目推荐置顶、按报表分组排序，筛选保留选择', async (t) => {
  await mappingFixture(t)
  await mappingRow('1002').getByText('改归属').click()
  const select = page.getByLabel('归入项目')
  const groups = () => select.locator('optgroup').evaluateAll((els) =>
    els.map((g) => [g.label, ...Array.from(g.children, (o) => o.value)]))
  const all = [
    ['推荐', '货币资金'], ['资产', '货币资金', '存货', '无形资产', '商誉'],
    ['负债', '应付账款'], ['权益', '实收资本'], ['收入', '营业收入'], ['费用', '营业成本', '管理费用'],
  ]
  assert.deepEqual(await groups(), all)
  await select.selectOption('存货')
  const filter = page.getByLabel('筛选报表项目')
  await filter.fill('无形')
  assert.deepEqual(await groups(), [['资产', '无形资产']])
  assert.equal(await select.inputValue(), '存货')
  await filter.fill('')
  assert.deepEqual(await groups(), all)
  await page.keyboard.press('Escape')
})

test('映射表大批量清单可滚动且无需滚屏就能确认', async (t) => {
  await mappingFixture(t)
  await page.setViewportSize({ width: 1024, height: 650 })
  await mappingRow('5501').getByText('改归属').click()
  await page.getByLabel('归入项目').selectOption('存货')
  await action('确认修改').waitFor()
  assert.ok(
    await page
      .locator('dialog')
      .evaluate(
        (el) =>
          el.scrollTop === 0 &&
          el.querySelector('.primary').getBoundingClientRect().bottom <= innerHeight &&
          [...el.querySelectorAll('div')].some(
            (d) => d.scrollHeight > d.clientHeight && getComputedStyle(d).overflowY === 'auto',
          ),
      ),
  )
  await page.keyboard.press('Escape')
})

async function auditFixture(t) {
  const css = await page.addStyleTag({
    content: (await readFile('src/views/勾稽体检.css', 'utf8')).replace(/^\uFEFF/, ''),
  })
  t.after(() => css.evaluate((el) => el.remove()))
  await stageFixture(t, '体检', () => {
    const item = '科目余额变动'
    const acked = new Set()
    const keys = Array.from({ length: 501 }, (_, i) => '组' + i)
    window.__TAURI_INTERNALS__.invoke = async (cmd, { op, a }) => {
      const revision = 1 + writes.length
      if (op === 'accountNames') return []
      if (op === 'auditOverview') {
        const pending = keys.length - acked.size
        return {
          revision,
          coverage: [],
          pending,
          acked: acked.size,
          groups: [
            {
              item,
              status: '有差异',
              pending,
              acked: acked.size,
              count: keys.length,
              rowCount: 502,
            },
          ],
        }
      }
      if (op === 'auditPage') {
        calls.push({ op, a })
        const groups = [...keys, keys[0]].filter((k) =>
          a.auditStatus === '已核实' ? acked.has(k) : a.auditStatus !== '待处理' || !acked.has(k),
        )
        if (a.auditStatus === '') groups.push('说明')
        return {
          revision,
          hasMore: a.offset + a.limit < groups.length,
          rows: groups.slice(a.offset, a.offset + a.limit).map((groupKey, i) => ({
            cells: [
              '202601',
              item,
              '发生额与期末不一致',
              groupKey === '组1' ? '乙' : '甲',
              '',
              '',
              '',
              '',
              '',
            ],
            status: '有差异',
            bookAmount: '130.00',
            refAmount: '100.00',
            ackNote: acked.has(groupKey) ? writes[0].a.note : '',
            history: writes
              .filter(
                ({ a }) =>
                  a.items?.some((x) => x.groupKey === groupKey) || a.groupKeys?.includes(groupKey),
              )
              .map(({ op, a }) => ({
                action: op === 'auditAck' ? '已核实' : '撤销核实',
                at: '2026-12-30',
                note: a.note,
              })),
            groupKey,
            issueId: a.offset + i,
            rowCount: 1,
            fingerprint: '证据' + groupKey,
            acked: acked.has(groupKey),
            ackStatus: groupKey === '说明' ? '无需核实' : acked.has(groupKey) ? '已核实' : '待核实',
          })),
        }
      }
      if (op === 'auditAck' || op === 'auditUnack') {
        writes.push({ op, a })
        for (const { groupKey } of a.items ?? []) acked.add(groupKey)
        for (const key of a.groupKeys ?? []) acked.delete(key)
        return { revision: revision + 1, pending: keys.length - acked.size }
      }
      return originalInvoke(cmd, { op, a })
    }
  })
  await page.locator('.audit-proof').getByText('130.00', { exact: true }).first().waitFor()
}

async function confirmAudit(count) {
  const dialog = page.locator('dialog.audit-ack[open]')
  assert.ok((await dialog.innerText()).includes(count + ' 项'))
  await dialog.getByText('确定', { exact: true }).click()
  await dialog.waitFor({ state: 'hidden' })
}

test('体检全部核实和全部撤销按当前筛选跨页去重', async (t) => {
  await auditFixture(t)
  await action('全部').click()
  await action('全部标为已核实').click()
  await page.getByLabel('统一备注（选填）').fill('统一核对过原件')
  await confirmAudit(501)
  await action('已处理').click()
  await page
    .locator('.audit-proof')
    .getByText(/统一核对过原件/)
    .first()
    .waitFor()
  assert.ok((await page.locator('.audit-proof').innerText()).includes('130.00'))
  await action('全部撤销').click()
  await confirmAudit(501)
  const [add, undo] = await page.evaluate(() => writes)
  assert.equal(add.op, 'auditAck')
  assert.equal(add.a.note, '统一核对过原件')
  assert.equal(undo.op, 'auditUnack')
  const keys = Array.from({ length: 501 }, (_, i) => '组' + i)
  assert.deepEqual(
    add.a.items,
    keys.map((groupKey) => ({ groupKey, fingerprint: '证据' + groupKey })),
  )
  assert.deepEqual(undo.a.groupKeys, keys)
  await action('待复核').click()
  await page
    .locator('.audit-record')
    .getByText(/2026-12-30.*撤销核实/)
    .waitFor()
  assert.match(await page.locator('.audit-proof').innerText(), /统一核对过原件/)
  assert.ok(
    await page.evaluate(() =>
      calls.some(({ a }) => a.offset === 500 && a.auditItem === '科目余额变动'),
    ),
  )
})

test('体检全选当前筛选全部页后批量核实和撤销遵守搜索范围', async (t) => {
  await auditFixture(t)
  await page.getByPlaceholder('搜科目、凭证号、事项').fill('甲')
  for (const undo of [false, true]) {
    if (undo) await action('已处理').click()
    await page.getByLabel('全选本页').check()
    await action('全选当前筛选全部页').click()
    await page.getByText('已选全部页共 500 项').waitFor()
    await action(undo ? '批量撤销' : '批量标为已核实').click()
    assert.match(await page.locator('dialog[open]').innerText(), /全部页.*甲/s)
    await confirmAudit(500)
  }
  const submitted = await page.evaluate(() =>
    writes.map(({ a }) => a.groupKeys ?? a.items.map((x) => x.groupKey)),
  )
  assert.equal(submitted.length, 2)
  assert.deepEqual(submitted[0], submitted[1])
  assert.equal(new Set(submitted[0]).size, 500)
  assert.ok(!submitted[0].includes('组1'))
})

test('体检逐页勾选保留前页，整页勾选和取消只影响本页', async (t) => {
  await auditFixture(t)
  const boxes = page.locator('.audit-list input[type=checkbox]')
  await boxes.first().check()
  await action('下一页').click()
  await page.getByLabel('全选本页').check()
  await page.getByText('已选 101 项', { exact: true }).waitFor()
  await page.getByLabel('全选本页').uncheck()
  await boxes.nth(5).check()
  await action('上一页').click()
  assert.ok(await boxes.first().isChecked())
  await action('批量标为已核实').click()
  await confirmAudit(2)
  assert.deepEqual(await page.evaluate(() => writes[0].a.items.map((x) => x.groupKey)), [
    '组0',
    '组105',
  ])
})

test('体检全选保留跨页，切筛、搜索和刷新清除选区', async (t) => {
  await auditFixture(t)
  for (const change of [
    () => action('全部').click(),
    () => page.getByPlaceholder('搜科目、凭证号、事项').fill('甲'),
    () => action('刷新体检').click(),
  ]) {
    await page.getByLabel('全选本页').check()
    await action('全选当前筛选全部页').click()
    await action('下一页').click()
    await page.getByText(/已选全部页共/).waitFor()
    assert.ok(await page.getByLabel('全选本页').isChecked())
    await change()
    await page.getByText(/已选全部页共/).waitFor({ state: 'hidden' })
    assert.ok(await action('批量标为已核实').isDisabled())
  }
})

test('体检宽屏左选右查，窄窗工具栏不溢出', async (t) => {
  await auditFixture(t)
  const list = await page.locator('.audit-list').boundingBox()
  const detail = await page.locator('.audit-proof').boundingBox()
  assert.ok(list.x + list.width <= detail.x)
  for (const width of [1100, 800, 640]) {
    await page.setViewportSize({ width, height: 680 })
    const bar = page.locator('.audit-view')
    assert.ok(await bar.evaluate((el) => el.scrollWidth <= el.clientWidth))
    for (const name of ['批量标为已核实', '全部标为已核实', '导出 XLSX']) {
      const box = await action(name).boundingBox()
      assert.ok(box && box.x >= 0 && box.x + box.width <= width && box.y + box.height <= 680, name)
    }
  }
})

test('体检切换筛选后迟到的全部页结果不能弹出旧确认框', async (t) => {
  await auditFixture(t)
  await page.evaluate(() => {
    const api = window.__TAURI_INTERNALS__
    const read = api.invoke
    api.invoke = async (cmd, args) => {
      if (args.op === 'auditPage' && args.a.limit === 500)
        await new Promise((resolve) => {
          window.releasePage = resolve
        })
      return read(cmd, args)
    }
  })
  await action('全部').click()
  await page.waitForFunction(() => window.releasePage !== undefined)
  await action('已处理').click()
  await page.evaluate(() => releasePage())
  await page.getByText('当前条件下没有事项').first().waitFor()
  assert.equal(await page.locator('dialog[open]').count(), 0)
  assert.equal(await page.evaluate(() => writes.length), 0)
})

test('体检连续核实定位下一项，导出保留全部原行，失败时禁用过时批次', async (t) => {
  await auditFixture(t)
  await action('标为已核实').click()
  await page.getByLabel('核实备注（选填）').fill('已核对原表')
  await confirmAudit(1)
  await page.locator('.audit-proof h2').filter({ hasText: '乙' }).waitFor()
  await action('查看记录或撤销').click()
  await page
    .locator('.audit-proof')
    .getByText(/已核对原表/)
    .first()
    .waitFor()
  await action('导出 XLSX').click()
  const snapshot = await page.evaluate(() => window.saved.snapshot)
  assert.equal(snapshot.rows.length, 2)
  for (const row of snapshot.rows) {
    assert.equal(row[snapshot.headers.indexOf('核实备注')], '已核对原表')
    assert.ok(row.includes('130.00'))
  }
  await page.getByLabel('全选本页').check()
  await action('批量撤销').click()
  await page.evaluate(() => {
    const api = window.__TAURI_INTERNALS__,
      read = api.invoke
    api.invoke = (cmd, args) => {
      if (args.op === 'auditOverview') throw Error('本次体检读取失败')
      return read(cmd, args)
    }
    refreshStage(3)
  })
  await page.locator('dialog[open]').waitFor({ state: 'hidden' })
  await page.getByText(/本次体检读取失败/).waitFor()
  assert.ok(await action('全部撤销').isDisabled())
  assert.equal(await page.evaluate(() => writes.length), 1)
})

test('体检首次刷新失败保留上次结果和原表，只有手动刷新才重试', async (t) => {
  await stageFixture(t, '体检', () => {
    const item = '科目余额变动'
    window.overviewArgs = []
    window.originalLocation = null
    window.__TAURI_INTERNALS__.invoke = async (cmd, { op, a }) => {
      if (op === 'accountNames') return []
      if (op === 'auditOverview') {
        overviewArgs.push(a)
        return {
          revision: overviewArgs.length === 4 ? 2 : 1,
          retryMessage: [null, '上次计算中断', '本次重试失败'][overviewArgs.length],
          coverage: [],
          groups: [{ item, status: '有差异', count: 1, pending: 1, acked: 0, rowCount: 1 }],
          sources: [
            {
              id: 8,
              file: '原件.xlsx',
              sheet: '附表',
              period: '2026',
              dates: [],
              states: [],
              skipped: [18],
              warning: '金额列未识别，原表已保留',
            },
          ],
        }
      }
      if (op === 'auditPage')
        return {
          revision: a.revision,
          hasMore: false,
          rows: [
            {
              cells: ['202601', item, '期末有差额', '1201', '', '8', '18', '原件.xlsx', '附表'],
              groupKey: '留存',
              status: '有差异',
              ackStatus: '待核实',
              bookAmount: '150',
              refAmount: '120',
            },
          ],
        }
      return originalInvoke(cmd, { op, a })
    }
  })
  const detail = page.locator('.audit-proof')
  await detail.getByText('150.00', { exact: true }).waitFor()
  assert.match(await page.locator('.audit-message').innerText(), /上次.*结果[\s\S]*上次计算中断/)
  assert.ok(await action('标为已核实').isDisabled())
  assert.ok(await action('全部标为已核实').isDisabled())
  await action('导出 XLSX').click()
  await page.waitForFunction(() => window.saved?.snapshot?.headers?.[0] === '体检刷新状态')
  assert.match(await page.evaluate(() => saved.snapshot.rows[0][0]), /上次.*结果.*上次计算中断/)
  await action('资料说明').click()
  await detail.getByText(/金额列未识别/).waitFor()
  await action('查原表').click()
  assert.deepEqual(await page.evaluate(() => originalLocation[0]), 8)
  await action('刷新体检').click()
  await page.getByText(/本次重试失败/).waitFor()
  await action('待复核').click()
  await detail.getByText('120.00', { exact: true }).waitFor()
  await action('刷新体检').click()
  await page.getByText(/本次重试失败/).waitFor({ state: 'hidden' })
  await action('标为已核实').waitFor()
  assert.ok(await action('标为已核实').isEnabled())
  await page.evaluate(() => refreshStage(2))
  await page.waitForFunction(() => overviewArgs.length === 4)
  assert.deepEqual(await page.evaluate(() => overviewArgs), [
    {},
    { retry: true },
    { retry: true },
    {},
  ])
})

test('体检账表和跨年可同时查看，资料说明列冲突行且不参与核实', async (t) => {
  await stageFixture(t, '体检', () => {
    const flow = '账表发生核对',
      year = '跨年衔接'
    const entries = [
      {
        cells: [
          '202603',
          flow,
          '借差 1200.00',
          '1003',
          '',
          '1',
          '8',
          '余额.xlsx',
          '主表',
          '86200',
          '0',
          '85000',
          '0',
          '1200',
          '0',
        ],
        groupKey: '流',
        status: '有差异',
        refDr: '86200',
        bookDr: '85000',
        refCr: '0',
        bookCr: '0',
        bookSource: { src: 2, line: 59, label: '序时账' },
        refSource: { src: 1, line: 8, label: '余额表' },
      },
      {
        cells: ['202601', year, '金额变化 -500.00', '1122', '', '3', '16', '本年.xlsx', '主表'],
        groupKey: '年',
        from: 202512,
        to: 202601,
        status: '有差异',
        prior: '旧名称',
        current: '新名称',
        bookAmount: '46500',
        refAmount: '46000',
        delta: '-500',
      },
      {
        cells: ['202602', flow, '相符', '1002', '', '', '', '', ''],
        groupKey: '合',
        status: '已相符',
      },
      {
        cells: [
          '2026',
          flow,
          '区间不同',
          '1403',
          '',
          '',
          '',
          '',
          '',
          '400',
          '0',
          '370',
          '0',
          '30',
          '0',
        ],
        groupKey: '范围',
        status: '说明',
        from: 202601,
        to: 202612,
        bookDr: '370',
        refDr: '400',
        bookCr: '0',
        refCr: '0',
      },
    ]
    window.originalLocation = null
    window.previewOpened = false
    window.__TAURI_INTERNALS__.invoke = async (cmd, { op, a }) => {
      if (op === 'accountNames') return []
      if (op === 'auditOverview')
        return {
          revision: 1,
          coverage: [],
          pending: 2,
          acked: 0,
          sources: [
            {
              id: 8,
              file: '原件.xlsx',
              sheet: '原表',
              period: '2026',
              dates: [31],
              states: [41],
              skipped: [45, 46],
              warning: '',
            },
          ],
          groups: entries.map(({ cells, status }) => ({
            item: cells[1],
            status,
            count: 1,
            pending: Number(status === '有差异'),
            acked: 0,
            rowCount: 1,
          })),
        }
      if (op === 'auditPage')
        return {
          revision: 1,
          hasMore: false,
          rows: entries
            .filter(
              (r) =>
                r.cells[1] === a.auditItem &&
                (!a.auditStatus ||
                  (a.auditStatus === '待处理' ? '有差异' : a.auditStatus) === r.status),
            )
            .map((r) => ({
              ...r,
              acked: false,
              ackStatus: r.status === '有差异' ? '待核实' : '—',
              fingerprint: r.groupKey,
            })),
        }
      return originalInvoke(cmd, { op, a })
    }
  })
  const detail = page.locator('.audit-proof')
  await detail.getByText('1,200.00', { exact: true }).waitFor()
  await action('序时账第 59 行').click()
  assert.deepEqual(await page.evaluate(() => originalLocation), [2, 59])
  await action('补充导入').click()
  assert.equal(await page.evaluate(() => previewOpened), true)
  await action('下一项').click()
  assert.match(
    await detail.innerText(),
    /旧名称[\s\S]*46,500.00[\s\S]*新名称[\s\S]*46,000.00[\s\S]*-500.00/,
  )
  await action('资料说明').click()
  await detail.getByText('400.00', { exact: true }).waitFor()
  assert.doesNotMatch(await detail.innerText(), /30\.00|2026年12月/)
  await action('下一项').click()
  await detail
    .getByText(/未解析.*2 行/)
    .last()
    .click()
  await action('第 46 行').click()
  assert.deepEqual(await page.evaluate(() => originalLocation), [8, 46])
  assert.equal(await action('标为已核实').count(), 0)
  await action('全部').click()
  await action('全部标为已核实').click()
  assert.match(await page.locator('dialog[open]').innerText(), /共 2 项/)
  await action('取消').click()
  assert.equal(await page.evaluate(() => writes.length), 0)
})

test('导入识别允许仅年度，试算失败可原样重试，未映射和体检结果不打断确认', async (t) => {
  t.after(() =>
    page.evaluate(() => {
      window.__TAURI_INTERNALS__.invoke = window.originalInvoke
    }),
  )
  await page.evaluate(() => {
    const api = window.__TAURI_INTERNALS__
    window.originalInvoke = api.invoke
    window.imported = null
    let times = 0
    api.invoke = async (cmd, { op, a }) => {
      if (op === 'splitOption') return false
      if (op !== 'preview') return originalInvoke(cmd, { op, a })
      if (!times++) return { cards: a.cards, error: '原始来源需核对' }
      return {
        cards: a.cards,
        trial: {
          org: '测试单位',
          book: '账簿',
          failed: 1,
          checks: [['凭证借贷', '差额']],
          pending: 1,
          overlap: [],
          cumulative: [],
          excluded: [],
          totals: [['B', '2026', '1', '30.00', '30.00']],
          unmapped: 1,
          mapping: [
            {
              year: 2026,
              version: '企业会计准则',
              items: ['应收账款'],
              rows: [
                {
                  code: '1122',
                  name: '应收账款',
                  reason: '未指定',
                  item: '',
                  options: ['应收账款'],
                },
              ],
            },
          ],
        },
      }
    }
    showImport({
      file: '年度.xlsx',
      sheet: '年度余额',
      kind: 'B',
      header: 1,
      depth: 1,
      hidden: 0,
      period: '2026',
      fields: ['科目编码', '期初借'],
      labels: ['科目编码', '期初借方'],
      sample: ['1122', '30'],
      known: true,
    })
  })
  await action('重新试算').click()
  await page.getByText('第 1 次重新试算未通过').waitFor()
  await action('重新试算').click()
  await page.getByText('第 2 次重新试算完成').waitFor()
  await page.locator('.trial').getByText('2026年', { exact: true }).waitFor()
  assert.doesNotMatch(
    await page.locator('.recognition').innerText(),
    /去映射|科目未映射|报表归属|报表科目|延期|体检提醒|勾稽体检/,
  )
  await action('确认导入').click()
  assert.deepEqual(await page.evaluate(() => window.imported), ['更新', false, {}])
})

test('多行 导入提示与模板自定义维度', async () => {
  await page.evaluate(() =>
    showImport({
      file: '余额.xlsx',
      sheet: '余额',
      kind: 'B',
      header: 1,
      depth: 1,
      hidden: 0,
      period: '202601',
      fields: ['科目编码', '维度:银行类别'],
      labels: ['科目编码', '银行类别名称'],
      sample: ['1002', '甲'],
      known: true,
      dimension_note: '旧模板已补齐银行类别',
      aux_groups: [{ code: '1801', lines: [401, 402], dims: '项目:开办费' }],
    }),
  )
  await page.getByText(/旧模板已补齐银行类别/).waitFor()
  await page
    .getByText(/1801.*401.*402.*汇总/)
    .first()
    .waitFor()
  await page.evaluate(() =>
    showTemplate({
      batches: [],
      history: [],
      rules: [],
      dimensionOptions: { 表: ['维度:片区'] },
      templates: [
        [
          '表',
          JSON.stringify([
            'B',
            { 片区代码: '', 片区名称: '', 单位编码: '', 单位名称: '' },
          ]),
        ],
      ],
    }),
  )
  await page.getByText(/模板 1 ·/).click()
  await page.getByLabel('片区代码 对应列').selectOption('维度:片区')
  assert.equal(await page.locator('option[value="维度:单位"]').count(), 0)
})

test('多行 辅助余额从首行切换到第二条来源', async () => {
  await page.evaluate(async () => {
    const api = window.__TAURI_INTERNALS__,
      invoke = api.invoke
    window.restoreSource = () => (api.invoke = invoke)
    api.invoke = async (cmd, args) => {
      if (args.op === 'source')
        return {
          file: '余额.xlsx',
          sheet: '余额表',
          line: 401,
          labels: ['期末余额'],
          row: ['60.00'],
          members: [
            { line: 401, row: ['60.00'] },
            { line: 402, row: ['40.00'] },
          ],
        }
      const data = await invoke(cmd, args)
      if (!args.a.tabId?.endsWith('-list')) {
        if (args.op === 'query') data.colKeys.push('src', 'line')
        if (args.op === 'page') {
          data.rows[0].cells[15] = '由原表 2 行汇总'
          data.rows[0].cells.push('7', '401')
        }
      }
      return data
    }
    await ledger()
  })
  try {
    await page
      .locator('[data-row="0"] [data-field="dr"]')
      .click({ button: 'right' })
    await page.getByText('查看原表来源').click()
    const dialog = page.locator('dialog[open]')
    await dialog.getByText(/由原表 2 行汇总/).waitFor()
    assert.match(await dialog.innerText(), /60\.00/)
    await dialog.getByRole('button', { name: '第 402 行' }).click()
    assert.match(await dialog.innerText(), /40\.00/)
    await page.keyboard.press('Escape')
  } finally {
    await page.evaluate(() => restoreSource())
  }
})

test('多行 体检核对依据展开辅助余额的期初期末', async () => {
  await page.evaluate(() => {
    const api = window.__TAURI_INTERNALS__,
      invoke = api.invoke
    window.restoreAudit = () => (api.invoke = invoke)
    api.invoke = async (cmd, args) => {
      const item = '辅助余额同维度多行'
      if (args.op === 'auditOverview')
        return {
          revision: 1,
          coverage: [],
          pending: 1,
          acked: 0,
          groups: [
            {
              item,
              status: '待核实',
              pending: 1,
              acked: 0,
              count: 1,
              rowCount: 2,
            },
          ],
        }
      if (args.op === 'auditPage')
        return {
          revision: 1,
          rows: [
            {
              cells: ['202601', item, '资料不完整', '1801', '', '', '', '', ''],
              issueId: 8,
              groupKey: '组',
              ackStatus: '待核实',
              rowCount: 2,
              memberCount: 2,
            },
          ],
        }
      if (args.op === 'auditMembers')
        return {
          issueId: 8,
          revision: 1,
          hasMore: false,
          members: [
            [1, 7, 401, '202601', '', '', '2', '0', '58', '60'],
            [2, 7, 402, '202601', '', '', '0', '1', '41', '40'],
          ],
        }
      return invoke(cmd, args)
    }
    stageView('体检', ['202601'], { 2026: { from: 202601, to: 202601 } })
  })
  try {
    const dialog = page.locator('.audit-proof')
    await dialog.getByText(/涉及原表 2 行/).click()
    await dialog.getByText(/来源 7 第 402 行/).waitFor()
    assert.match(await dialog.innerText(), /期初 58.*期末 60/)
    await page.keyboard.press('Escape')
  } finally {
    await page.evaluate(() => restoreAudit())
  }
})

test('第二批 月间待核保留借贷发生、待核金额和凭证联查', async () => {
  try {
    await page.evaluate(() => {
      window.subject = ['6001', '营业收入']
      window.subjects = [subject]
      window.trendReport = {
        coverage: { ok: true },
        missingIncome: ['科目:6001'],
        reliability: { 6001: { closingTransfer: '缺依据' } },
        accounts: { 6001: { side: -1, show: 1 } },
        trace: [['营业收入', '6001', '营业收入', '', '-65', '10', '25']],
        pendingVouchers: { 6001: ['记-1'] },
      }
      stageView('月间分析', ['202601'], {
        2026: { from: 202601, to: 202601, adjustments: [] },
      })
    })
    await page.getByRole('button', { name: '经营趋势' }).click()
    await page.locator('.monthly td[data-value="25"]').waitFor()
    const values = await page.locator('.monthly tbody td[data-value]').evaluateAll(
      (cells) => cells.map((td) => td.dataset.value),
    )
    assert.deepEqual(values, ['', '无法计算', '无法计算', '10', '25', '35', '100', '1'])
    await page.locator('.monthly td[data-value="25"]').dblclick()
    assert.equal(await page.evaluate(() => link.code), '6001')
  } finally {
    await page.evaluate(() => { window.subjects = window.trendReport = undefined })
  }
})

test('余额表收展等待期间保留已有行，结果就绪后直接显示', async () => {
  try {
    await page.evaluate(async () => {
      window.branchRows = []
      await ledger({ page: '余额' })
    })
    await page.getByLabel('展开 1122').waitFor()
    await page.evaluate(() => {
      window.lostRows = false
      window.rowObserver = new MutationObserver(() => {
        if (!document.querySelector('.grid [data-row-id]') || document.querySelector('.busy'))
          window.lostRows = true
      })
      window.rowObserver.observe(document.body, { childList: true, subtree: true })
    })
    await page.getByLabel('展开 1122').click()
    await page.getByLabel('收起 1122').click()
    await page.getByLabel('展开 1122').waitFor()
    assert.equal(await page.evaluate(() => window.lostRows), false)
  } finally {
    await page.evaluate(() => {
      window.rowObserver?.disconnect()
      window.branchRows = window.rowObserver = window.lostRows = undefined
    })
  }
})

test('空辅助展开与筛选区分未挂客户和全部为空', async () => {
  try {
    await page.evaluate(async () => {
      window.branchRows = []
      window.blankAccount = {
        hasBalance: true,
        pending: false,
        name: '未指定客户',
        dr: '0',
        cr: '0',
        opening: '0',
        closing: '0',
      }
      await ledger({ page: '余额' })
    })
    await page.getByLabel('展开 1122').click()
    await page.locator('[data-row="1"] [data-field="name"]').dblclick()
    await page.waitForFunction(() => view.q.page === '明细')
    const q = await page.evaluate(
      () =>
        calls.findLast((x) => x.op === 'query' && x.a.q.page === '明细').a.q,
    )
    assert.deepEqual(
      [q.code, q.exactCode, q.unassigned],
      ['1122', true, '客户'],
    )
    await page.getByRole('button', { name: /更多筛选/ }).click()
    await page.getByLabel('空辅助筛选').selectOption('原始组合')
    await page.waitForFunction(() => view.q.unassigned === '原始组合')
    await page.getByLabel('空辅助筛选').selectOption('')
    await page.waitForFunction(() => !view.q.unassigned)
  } finally {
    await page.evaluate(() => {
      window.branchRows = window.blankAccount = undefined
    })
  }
})

test('班福双击先看全账套排名，展开再查明细', async () => {
  await page.evaluate(() => {
    const api=window.__TAURI_INTERNALS__,old=api.invoke
    window.restoreBenford=()=>{api.invoke=old}
    api.invoke=async (cmd,{op,a})=>{
      if(op==='benford')return {counts:{202601:{'1002.01':[2,1,0,0,0,0,0,0,0],'2202':[6,0,0,0,0,0,0,0,0]}}}
      if(op==='accountNames')return [['1002','银行存款'],['1002.01','工商银行'],['2202','应付账款']]
      return old(cmd,{op,a})
    }
    stageView('班福分析',['202601'],{2026:{from:202601,to:202601,adjustments:[],missing:[],cumulative:[]}})
  })
  try{
    const root=page.locator('.benford')
    await root.locator('th[data-digit="1"]').waitFor()
    const colors = await root.locator('.bf-total [data-digit]').evaluateAll((cells) =>
      cells.map((c) => getComputedStyle(c).backgroundColor),
    )
    assert.equal(colors[0], 'rgba(248, 139, 40, 0.32)')
    assert.equal(colors[8], 'rgba(42, 130, 231, 0.32)')
    await root.locator('th[data-digit="1"]').dblclick()
    assert.deepEqual(await root.locator('.bf-digits button').evaluateAll((cells) =>
      cells.map((c) => getComputedStyle(c).backgroundColor),
    ), colors)
    assert.equal(await page.evaluate(()=>window.link),null)
    const rows=root.locator('tbody tr')
    assert.match(await rows.first().innerText(),/应付账款/)
    await root.locator('tr[data-code="1002"] button').click()
    await root.locator('tr[data-code="1002.01"]').dblclick()
    assert.deepEqual(await page.evaluate(()=>[link.page,link.code,link.leading]),['明细','1002.01',1])
  }finally{await page.evaluate(()=>restoreBenford())}
})

test('验收修复 全部年度切到单月原表双击借方只查当月', async () => {
  try {
    await page.evaluate(() => {
      window.rangesForTest = [
        { key: '年', label: '2026年度', rawPeriod: '2026' },
        { key: '月', label: '2026年1月', from: 202601, to: 202601, rawPeriod: '202601' },
        { key: '调', label: '调整期', from: 202613, to: 202613, rawPeriod: '2026-A' },
      ]
    })
    for (const [key, from, to, raw] of [['月', 202601, 202601], ['年', 202601, 202612], ['调', 202613, 202613, '2026-A']]) {
      await page.evaluate(() => ledger({ page: '余额', from: 0, to: 0 }))
      await page.getByLabel('余额表来源期间').selectOption(key)
      if (key !== '年') await page.waitForFunction(k => view.q.balanceRangeKey === k, key)
      await page.locator('[data-row="0"] [data-field="dr"]').dblclick()
      await page.waitForFunction(() => view.q.page === '明细')
      const q = await page.evaluate(() => view.q)
      assert.deepEqual([q.side, q.from, q.to, q.rawPeriod], ['借', from, to, raw])
    }
  } finally {
    await page.evaluate(() => { window.rangesForTest = undefined })
  }
})

test('验收修复 同账套自动拆分完成刷新集中度，隐藏时等切回', async () => {
  await page.evaluate(() => { window.calls = [] })
  await finance(7, undefined, {}, undefined, { bookPath: '甲' })
  const emit = path => page.evaluate(path => {
    window.dispatchEvent(new CustomEvent('ledger-split-done', { detail: path }))
  }, path)
  const count = () => page.evaluate(() => calls.filter(x => x.op === 'finance').length)
  await emit('乙')
  await page.waitForTimeout(200)
  assert.equal(await count(), 1)
  await emit('甲')
  await page.waitForTimeout(300)
  assert.equal(await count(), 2)
  await page.evaluate(() => updateBook({ visible: false }))
  await page.waitForTimeout(80)
  await emit('甲')
  await page.waitForTimeout(200)
  assert.equal(await count(), 2)
  await page.evaluate(() => updateBook({ visible: true }))
  await page.waitForFunction(() => calls.filter(x => x.op === 'finance').length === 3)
})

test('验收修复 班福按原表级次和直记成员联查', async () => {
  await page.evaluate(() => {
    const api = window.__TAURI_INTERNALS__, old = api.invoke
    window.restoreBenford = () => { api.invoke = old }
    api.invoke = async (cmd, {op, a}) => {
      if (op === 'benford') return {
        counts: {202601: Object.fromEntries(['1002','10021','1002001','100200101','100201.01'].map(k => [k,[1,0,0,0,0,0,0,0,0]]))},
        parents: {'10021':'1002','1002001':'1002','100200101':'1002001'},
      }
      return old(cmd,{op,a})
    }
    stageView('班福分析',['202601'],{2026:{from:202601,to:202601,adjustments:[],missing:[],cumulative:[]}})
  })
  try {
    await page.locator('.benford th[data-digit="1"]').dblclick()
    await page.locator('.benford tr[data-code="1002"]').dblclick()
    assert.deepEqual(await page.evaluate(() => link.codes?.sort()), ['1002','1002001','100200101','100201.01','10021'])
  } finally { await page.evaluate(() => restoreBenford()) }
})

test('验收修复 班福切换首位数保留成员，解除或速切清除成员', async () => {
  try {
    await page.evaluate(() => {
      window.subject = ['1122', '应收账款']
      window.subjects = [['1002', '银行存款'], subject]
      return ledger({ page: '明细', code: '1122', codes: ['11221'], leading: 1 })
    })
    await page.getByLabel('首位数', { exact: true }).selectOption('2')
    await page.waitForFunction(() => view.q.leading === 2)
    assert.deepEqual(await page.evaluate(() => view.q.codes), ['11221'])
    await page.getByText('解除首位数筛选', { exact: true }).click()
    await page.waitForFunction(() => view.q.leading == null && !view.q.codes)
    await page.evaluate(() => ledger({ page: '明细', code: '1122', codes: ['11221'], leading: 1 }))
    const quick = page.getByLabel('科目速切')
    await quick.focus()
    await quick.pressSequentially('1002')
    await quick.press('Enter')
    await page.waitForFunction(() => view.q.code === '1002' && !view.q.codes)
  } finally {
    await page.evaluate(() => { window.subjects = window.subject = undefined })
  }
})
