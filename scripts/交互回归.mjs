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
              '\nexport {Pane,blank,fresh,makeTab}',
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
      const root = createRoot(document.getElementById('app'))
      window.show = (view, props) => {
        const Component = {Finance, Chart, Dupont, PeriodPicker}[view]
        function View() {
          const [range,setRange] = useState(props.range)
          const [book,updateBook] = useState({})
          window.updateBook = updateBook
          return <Component visible active revision={1} initialTab={types[props.kind]} {...props} {...book} range={range} setRange={setRange}/>
        }
        root.render(<View/>)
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
      import {Pane,blank,fresh,makeTab} from './src/Workspace'
      window.stageView=(name,periods,years)=>{
        window.calls=[]
        window.link=null
        const tab=makeTab(name)
        const book={periods,years,start:Object.values(years)[0].from,end:Object.values(years).at(-1).to,revision:1}
        root.render(<Pane key={tab.id} visible active tab={tab} book={book} updateTab={()=>{}} add={next=>window.link=next.view.q}/>)
      }
      window.ledger=(patch={})=>{
        window.clip=null
        window.calls=[]
        window.saved=null
        const tab={id:'test',view:fresh({...blank,page:'辅助余额',code:'1122',...patch}),stack:[],zoom:1}
        const years=Object.fromEntries([2025,2026].map(y=>[y,{from:y*100+1,to:y*100+1,missing:[],adjustments:[],cumulative:[]}]))
        return new Promise(ready=>root.render(<Pane key={Math.random()} visible active tab={tab} book={{start:202501,end:202601,periods:['202501','202601'],years,revision:1}} updateTab={x=>{window.view=x.view;ready()}}/>))
      }
      window.writeTable = writeTable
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
        if (cmd === 'save_table') window.saved = a
        if (window.calls) {
          window.calls.push({ op, a })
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
            if (op === 'query')
              return { count: a.q.page === '辅助余额' ? 2 : 0, epoch: 1 }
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
          if (op === 'partyCrossSummary')
            return {
              rows: [
                {
                  code: '1122',
                  name: '应收',
                  dims: '客户:甲',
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
              unassigned: { pending: false },
              diff: {},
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
    assert.deepEqual([q.dimFilters ?? [], q.auxPeriodKeys, q.side], [[], [[202502, '客户:甲']], '贷'])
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
