// 搜索下拉框验收：真实 React 组件 + 无头浏览器 + 脱敏合成数据，不改业务数据、不动桌面。
// 运行：C:/Program Files/nodejs/node.exe scripts/搜索下拉框验收.mjs
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import { chromium } from 'playwright-core'
import { build } from 'esbuild'

const PROJECT = process.cwd()
const OUT_ROOT =
  process.env.DROPDOWN_OUT || path.join(PROJECT, '.dropdown-out')
const stamp = new Date().toISOString().replace(/[-:.TZ]/g, '').slice(0, 14)
const RUN = path.join(OUT_ROOT, '运行_' + stamp)
fs.mkdirSync(RUN, { recursive: true })

const results = []
let failed = 0
async function test(name, fn) {
  try {
    await fn()
    results.push({ name, ok: true })
    console.log('通过　' + name)
  } catch (e) {
    failed += 1
    const msg = e && e.message ? e.message : String(e)
    results.push({ name, ok: false, error: msg })
    console.log('失败　' + name + '\n　　' + msg.split('\n').join('\n　　') + (process.env.STACK ? '\n' + e.stack : ''))
  }
}

function findChrome() {
  if (process.env.DROPDOWN_CHROMIUM && fs.existsSync(process.env.DROPDOWN_CHROMIUM))
    return process.env.DROPDOWN_CHROMIUM
  const base =
    process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, 'ms-playwright')
  if (base && fs.existsSync(base)) {
    for (const name of fs.readdirSync(base)) {
      if (!name.startsWith('chromium_headless_shell-')) continue
      const exe = path.join(
        base,
        name,
        'chrome-headless-shell-win64',
        'chrome-headless-shell.exe',
      )
      if (fs.existsSync(exe)) return exe
    }
  }
  return ''
}
const chromePath = findChrome()
if (!chromePath) throw new Error('未找到无头浏览器，请设置 DROPDOWN_CHROMIUM')

// 20 个文件共 77 处 <select> 的入口清单（按当前 2.2.0 候选版源码统计）。
const INVENTORY = {
  'src/components/PeriodPicker.tsx': 2,
  'src/components/报表归属.tsx': 2,
  'src/Finance.tsx': 9,
  'src/Import.tsx': 4,
  'src/main.tsx': 5,
  'src/Stage.tsx': 1,
  'src/Workspace.tsx': 8,
  'src/views/凭证查阅.tsx': 4,
  'src/views/勾稽体检.tsx': 3,
  'src/views/原表查阅.tsx': 1,
  'src/views/对方科目分析.tsx': 1,
  'src/views/已勾选清单.tsx': 2,
  'src/views/序时账与明细.tsx': 2,
  'src/views/往来重分类.tsx': 2,
  'src/views/映射规则中心.tsx': 10,
  'src/views/月度分析.tsx': 4,
  'src/views/科目余额表.tsx': 3,
  'src/views/账龄分析.tsx': 10,
  'src/views/辅助账.tsx': 3,
  'src/偏好.tsx': 1,
}

await test('入口清单：20 个文件 77 处 select 全部改用共享搜索下拉框', () => {
  let total = 0
  const summary = []
  for (const [file, count] of Object.entries(INVENTORY)) {
    const text = fs.readFileSync(path.join(PROJECT, file), 'utf8')
    const raw = (text.match(/<select\b/g) || []).length
    const used = (text.match(/<搜索下拉框(?=[\s>/])/g) || []).length
    assert.equal(raw, 0, file + ' 仍有原生 <select> 声明 ' + raw + ' 处')
    assert.equal(used, count, file + ' 应使用搜索下拉框 ' + count + ' 处，实际 ' + used)
    assert.match(text, /import\s+\{[^}]*搜索下拉框[^}]*\}\s+from/, file + ' 未导入共享搜索下拉框')
    total += used
    summary.push({ file, count: used })
  }
  assert.equal(total, 77, '20 个文件合计应为 77 处')
  fs.writeFileSync(path.join(RUN, '入口清单.json'), JSON.stringify(summary, null, 2), 'utf8')
})

await test('复用单一共享组件且保留 2 个 datalist 自由输入', () => {
  const comp = path.join(PROJECT, 'src/components/搜索下拉框.tsx')
  assert.ok(fs.existsSync(comp), '缺少 src/components/搜索下拉框.tsx')
  const component = fs.readFileSync(comp, 'utf8')
  assert.match(component, /<select\b/, '共享组件内应保留原生 select 兼容层')
  const importText = fs.readFileSync(path.join(PROJECT, 'src/Import.tsx'), 'utf8')
  assert.match(importText, /<datalist id="fields">/, 'Import 的 datalist 候选框应保留')
  const journal = fs.readFileSync(path.join(PROJECT, 'src/views/序时账与明细.tsx'), 'utf8')
  assert.match(journal, /<datalist id=\{list\}>/, '序时账的 datalist 自由输入应保留')
})

// ---------- 构建真实 React 组件产物 ----------
const entry = String.raw`
import React, { useState, useLayoutEffect, useRef } from 'react'
import { createRoot } from 'react-dom/client'
import './src/style.css'
import './src/workspace.css'
import './src/stage.css'
import './src/views/账簿.css'
import './src/views/原表查阅.css'
import { 搜索下拉框, 多选下拉框 } from './src/components/搜索下拉框'
import { AuxTools } from './src/views/辅助账'
import { accountCell } from './src/views/科目余额表'
import { Opponent } from './src/views/对方科目分析'
import { ContextMenu } from './src/components/ContextMenu'
import { JournalTools } from './src/views/序时账与明细'
import { ImportPanel } from './src/Import'
import { BookList } from './src/layout/账套名单'
import * as format from './src/format'
import { PeriodPicker } from './src/components/PeriodPicker'
import { useSettings } from './src/偏好'

const root = createRoot(document.getElementById('root'))
window.__log = []

function DialogStage({ cfg }) {
  const ref = useRef(null)
  useLayoutEffect(() => {
    if (ref.current && !ref.current.open) ref.current.showModal()
  }, [])
  return (
    <dialog
      ref={ref}
      id="testDialog"
      aria-label="测试弹窗"
      style={{ padding: 16, width: Math.min(430, innerWidth - 40), maxHeight: '82vh' }}
      onCancel={(e) => {
        window.__dialogCanceled = (window.__dialogCanceled || 0) + 1
      }}
    >
      <BasicInner cfg={cfg} />
    </dialog>
  )
}

function BasicInner({ cfg }) {
  const [value, setValue] = useState(cfg.initial ?? '')
  const [count, setCount] = useState(cfg.count ?? 0)
  const [disabled, setDisabled] = useState(!!cfg.disabled)
  window.__setBasicCount = setCount
  window.__setBasicValue = setValue
  window.__setBasicDisabled = setDisabled
  const options = []
  if (cfg.empty !== false)
    options.push(<option key="__empty" value="">全部科目</option>)
  for (let i = 0; i < count; i += 1) {
    const v = 'c' + (i + 1)
    const label = (i + 1) + '　示例选项编码' + v + '　名称甲类' + (i + 1)
    options.push(<option key={v} value={v}>{label}</option>)
  }
  if (cfg.fixed)
    for (const o of cfg.fixed)
      options.push(<option key={o.value} value={o.value} disabled={!!o.disabled} hidden={!!o.hidden}>{o.label}</option>)
  if (cfg.disabledOption)
    options.push(<option key="__dis" value="disabled" disabled>禁用选项不可提交</option>)
  if (cfg.longOption)
    options.push(
      <option key="__long" value="long">青岚新材料有限公司西部生产基地设备运维与技术服务分公司超长辅助项目名称用于验证换行与不裁切行为</option>
    )
  if (cfg.noValueOption)
    options.push(<option key="__novalue">2026</option>)
  if (cfg.hiddenFallback && !(cfg.valueHasHiddenFallback))
    options.push(<option key="__hidden" value={cfg.hiddenFallback} hidden>{cfg.hiddenFallback} 隐藏回退</option>)
  if (cfg.optgroup) {
    options.push(
      <optgroup key="g1" label="推荐">
        <option value="g1a">推荐项目A</option>
        <option value="g1b" disabled>推荐项目B(禁用)</option>
      </optgroup>,
      <optgroup key="g2" label="资产">
        <option value="g2a">资产项目C</option>
        <option value="g2b">资产项目D</option>
      </optgroup>
    )
  }
  const change = (e) => {
    if ('value' in cfg || cfg.defaultValue == null) setValue(e.target.value)
    const rec = { value: e.target.value, count: (window.__onChangeCount || 0) + 1 }
    window.__onChangeCount = rec.count
    window.__log.push(rec)
  }
  const common = {
    'aria-label': cfg.label ?? '基础下拉',
    ...(cfg.remote && { localFilter: false, onSearch: q => window.__log.push(q) }),
    disabled,
    onChange: change,
    children: options,
  }
  const showFace = cfg.defaultValue != null
    ? <搜索下拉框 {...common} defaultValue={cfg.defaultValue} />
    : <搜索下拉框 {...common} value={value} />
  const body = (
    <>
      <button id="beforeBtn">前一个按钮</button>
      {showFace}
      <button id="afterBtn">后一个按钮</button>
      <span id="cur">{String(value)}</span>
    </>
  )
  return (
    <div
      id="basicWrap"
      style={{
        padding: 20,
        paddingTop: cfg.spacer ? cfg.spacer : 20,
        height: cfg.wrapHeight || undefined,
      }}
    >
      {body}
    </div>
  )
}

function Basic({ cfg }) {
  if (cfg.dialog) return <DialogStage cfg={cfg} />
  if (cfg.scroll)
    return (
      <div id="scrollBox" style={{ height: cfg.boxHeight || 42, overflow: 'auto', padding: 6, border: '1px solid #ccc' }}>
        <BasicInner cfg={cfg} />
      </div>
    )
  return <BasicInner cfg={cfg} />
}

window.mountBasic = (cfg) => {
  window.__log = []
  window.__onChangeCount = 0
  window.__dialogCanceled = 0
  root.render(<Basic key={(cfg.key || '') + '-' + Math.random()} cfg={cfg} />)
}

const syntheticAccounts = [
  { code: '1122', name: '应收账款' },
  { code: '2202', name: '应付账款' },
  { code: '1002', name: '银行存款' },
]

function AuxCase({ initial, directoryText }) {
  const [q, setQ] = useState(initial)
  window.__auxQ = q
  const directory = format.accountDisplay(format.buildAccountHierarchy(syntheticAccounts))
  const update = (patch) => {
    setQ((old) => {
      const next = { ...old, ...patch }
      window.__auxQ = next
      return next
    })
  }
  return (
    <div className="shell real" style={{ width: '100%', minWidth: 0, background: 'var(--surface)' }}>
      <div className="tools filters core" style={{ display: 'flex', alignItems: 'center', gap: 5, width: '100%' }}>
        <AuxTools q={q} update={update} accounts={syntheticAccounts} revision={1} />
      </div>
      <pre id="auxState" style={{ display: 'none' }}>{JSON.stringify(q)}</pre>
    </div>
  )
}

window.mountAux = (initial) => {
  window.__log = []
  window.__auxHandler = window.__auxHandler || null
  root.render(<AuxCase key={Math.random()} initial={initial} />)
  void Promise.resolve()
}

window.showCell = () => {
  const row = Object.assign(['1122','应收账款'],{ index:0, raw:Object.assign(['1122','1','原表'],{hasAux:true}) })
  const info = { colKeys:['code','level','source'], children:new Map([['1122',{dims:['客户','部门'],dimBy:'客户'}]]) }
  const account = format.accountDisplay(format.buildAccountHierarchy(syntheticAccounts))
  root.render(<div className="compact-grid"><div className="row" style={{'--cols':'480px'}}>
    <span data-field="name">{accountCell({levelMode:'upto'}, info, row, 'name', x => window.cellValue=x, account)}</span>
  </div></div>)
}
window.showCommands = () => root.render(<ContextMenu x={22} y={45} close={() => root.render(null)} copy={v => window.copied = v} />)
window.showJournal = () => root.render(<JournalTools accounts={syntheticAccounts} q={{page:'明细',code:'1122'}} update={() => {}} />)
window.showImport = () => root.render(<ImportPanel initial={[{
  file:'模拟',sheet:'流水',kind:'J',labels:['科目','附加项'], fields:['科目编码',''],sample:['1122','研发'],
  hidden:0,header:1,depth:1,org:'',book:'',period:''
}]} />)
function MultiCase() {
  const [values, setValues] = useState([])
  return <多选下拉框 aria-label="测试多选" values={values} onChange={setValues} clearValue="all">
    <option value="a">甲</option>
    <option value="all">不限</option>
    <option value="">空编码</option>
  </多选下拉框>
}
window.showMulti = () => root.render(<MultiCase />)
window.showOpponent = (revision = 1) => {
  if (revision === 1) window.opponentKey = Math.random()
  root.render(<Opponent key={window.opponentKey} visible revision={revision} start={202501} end={202512} tabId="模拟" />)
}
window.__TAURI_INTERNALS__ = {
  transformCallback: () => 1,
  invoke: async (cmd, args) => {
    const op = args && args.op
    const a = args && args.a
    if (op === 'auxDirectory') {
      window.__log.push({ op: 'auxDirectory', a })
      if (window.__auxHandler) {
        const r = await window.__auxHandler(a)
        if (r) return r
      }
      return { dims: ['项目', '部门', '客户'], items: ['甲客户', 'P1', 'P10', '研发部'], total: 4 }
    }
    if (op === 'query') return { count: 2, epoch: 1 }
    if (op === 'page') return [['1122','应收账款','1'],['112201','应收明细','2']]
    if (op === 'pairGroups' && window.peerTree) return {groups: window.peerTree}
    if (op === 'split') return '已完成拆分'
    if (op === 'pairGroups') return { groups: [['1001','现金'],['1002','银行存款'],['','尚未确定']].map(([peerCode,peer]) => ({
      code:a.accountScope, peerCode, peer, parents:[], level:1, hasChildren:false, debit:'10',credit:'0',count:1,voucherCount:1,types:[]
    })) }
    if (op === 'folderList') return window.__bookFiles ?? []
    return null
  },
}

function PeriodCase({ p }) {
  const [v, setV] = useState({ from: p.from, to: p.to })
  window.__period = v
  return (
    <div id="periodBox" style={{ padding: 20 }}>
      <PeriodPicker
        start={202401}
        end={202612}
        from={v.from}
        to={v.to}
        periods={p.periods}
        years={p.years}
        rawPeriod={undefined}
        adjustments={undefined}
        change={(patch) => {
          window.__periodPatch = patch
          setV({ from: patch.from, to: patch.to })
        }}
      />
    </div>
  )
}
window.mountPeriod = (p) => root.render(<PeriodCase p={p} />)

let prefShow = null
function PrefCase() {
  const s = useSettings()
  prefShow = s.show
  window.__prefs = s
  return (
    <div id="prefBox" style={{ padding: 20 }}>
      <button id="openPref" onClick={s.show}>打开显示偏好</button>
      {s.dialog}
    </div>
  )
}
window.mountPrefs = () => root.render(<PrefCase />)

const ctxOptions = Array.from({ length: 5 }, (_, i) => (
  <option key={i} value={'v' + i}>{'示例选项名称略长 ' + i}</option>
))

function ContextCase() {
  const [value, setValue] = useState('v0')
  return (
    <div>
      <section id="ctxStage" className="stage">
        <div className="line">
          <搜索下拉框 aria-label="舞台选择" value={value} onChange={(e) => setValue(e.target.value)}>{ctxOptions}</搜索下拉框>
          <button id="ctxAfter">后一控件</button>
        </div>
        <div className="line">
          <label id="ctxLabel">
            标签文字
            <搜索下拉框 aria-label="标签选择" value={value} onChange={(e) => setValue(e.target.value)}>{ctxOptions}</搜索下拉框>
          </label>
        </div>
        <div className="line">
          <搜索下拉框 aria-label="禁用选择" value={value} disabled onChange={() => {}}>{ctxOptions}</搜索下拉框>
        </div>
      </section>
      <section id="ctxCore" className="shell real">
        <div className="tools filters core" style={{ display: 'flex', alignItems: 'center', gap: 5, width: 720 }}>
          <搜索下拉框 aria-label="辅助科目" className="aux-code" value="1122" onChange={() => {}}>
            <option value="1122">1122 应收账款</option>
            <option value="2202">2202 应付账款</option>
          </搜索下拉框>
          <搜索下拉框 aria-label="辅助具体项" value="P1" onChange={() => {}}>
            <option value="P1">P1</option>
          </搜索下拉框>
          <搜索下拉框 className="export-mode" value="选区" onChange={() => {}}>
            <option>选区</option>
            <option>整表</option>
          </搜索下拉框>
        </div>
      </section>
      <section id="ctxOriginal" className="dialog original-sheet" style={{ width: 620, height: 180 }}>
        <header>
          <h3>原表查阅</h3>
          <搜索下拉框 aria-label="选择原表" value="1" onChange={() => {}}>
            <option value="1">文件甲 / sheet1　2026-01-01　#1</option>
            <option value="2">文件乙 / sheet2　2026-01-01　#2</option>
          </搜索下拉框>
          <button>关闭</button>
        </header>
      </section>
      <section id="ctxMapping" className="stage">
        <details className="dimensions" open>
          <div>
            <table>
              <tbody>
                <tr>
                  <td>1122 应收账款</td>
                  <td>客户、项目</td>
                  <td>自动</td>
                  <td>
                    <搜索下拉框 aria-label="维度归集" value="" onChange={() => {}}>
                      <option value="">自动判断</option>
                      <option>客户</option>
                      <option>项目</option>
                    </搜索下拉框>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </details>
      </section>
      <section id="ctxImportMapping" style={{ width: 520, padding: 10 }}>
        <div className="mapping">
          <label className="mapped">
            <b>科目编码</b>
            <搜索下拉框 aria-label="科目编码对应列" value="科目编码" onChange={() => {}}>
              <option value="科目编码">科目编码</option>
              <option value="科目名称">科目名称</option>
            </搜索下拉框>
            <small>1122</small>
          </label>
        </div>
      </section>
    </div>
  )
}
window.mountContexts = () => root.render(<ContextCase />)

window.mountBookList = () => root.render(
  <BookList
    folder="示例账套目录"
    open={(file, separate) => { window.__bookOpened = [file, separate] }}
    close={() => { window.__bookClosed = true }}
  />,
)
`

const bundlePath = path.join(RUN, 'app.js')
const cssPath = path.join(RUN, 'app.css')
try {
  await build({
    stdin: { resolveDir: PROJECT, loader: 'tsx', contents: entry },
    jsx: 'automatic',
    bundle: true,
    loader: { '.css': 'css' },
    outfile: bundlePath,
    write: true,
    logLevel: 'silent',
  })
} catch (e) {
  failed += 1
  results.push({ name: '前端组件打包', ok: false, error: e.message })
  console.log('失败　前端组件打包\n　　' + String(e.message).split('\n').join('\n　　'))
}

let browser
let page
if (fs.existsSync(bundlePath)) {
  browser = await chromium.launch({ executablePath: chromePath, headless: true })
  page = await browser.newPage({ viewport: { width: 1100, height: 800 } })
  page.setDefaultTimeout(3500)
  const errors = []
  page.on('pageerror', (e) => errors.push(String(e)))
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()))
  await page.route('https://dropdown.test/', (route) =>
    route.fulfill({
      contentType: 'text/html',
      body: '<!doctype html><html lang="zh-CN"><head><meta charset="UTF-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>下拉验收</title></head><body><div id="root"></div></body></html>',
    }),
  )
  await page.goto('https://dropdown.test/')
  if (fs.existsSync(cssPath)) await page.addStyleTag({ path: cssPath })
  await page.addScriptTag({ path: bundlePath })

  const searchInput = () => page.locator('.ss-pop input')
  const popup = () => page.locator('.ss-pop')
  const options = () => page.locator('.ss-pop .ss-opt')
  const shot = async (name) => {
    await page.screenshot({ path: path.join(RUN, name), fullPage: false })
  }
  const openByLabel = async (label) => {
    await page.getByLabel(label, { exact: true }).click()
    await popup().waitFor({ state: 'visible' })
  }
  const mountBasic = async (cfg) => {
    await page.evaluate((c) => window.mountBasic(c), cfg)
    await page.getByLabel(cfg.label ?? '基础下拉', { exact: true }).waitFor()
  }
  const auxBase = (dimFilters = []) => ({
    page: '辅助余额',
    code: '1122',
    exactCode: false,
    from: 202601,
    to: 202612,
    rawPeriod: undefined,
    balanceMode: '原表',
    balanceRangeKey: undefined,
    auxSource: undefined,
    adjustments: undefined,
    exactAux: false,
    aux: '',
    auxKeys: undefined,
    auxPeriodKeys: undefined,
    businessOnly: false,
    dimFilters,
    crossDim: undefined,
    sort: [],
    sortKeys: [],
    monthly: false,
    level: 99,
  })
  const mountAux = async (initial) => {
    // 前一个场景也可能有同名控件，须等本次挂载提交后再选择。
    const previous = await page.locator('select[aria-label="辅助维度"]').elementHandles()
    await page.evaluate((q) => window.mountAux(q), initial)
    for (const el of previous) await el.waitForElementState('hidden')
    await page.waitForFunction(
      () => document.querySelector('select[aria-label="辅助维度"]')?.options.length > 1,
    )
  }
  const pickDim = async (dim) => {
    await page.getByLabel('辅助维度', { exact: true }).selectOption(dim)
    await page.getByLabel('辅助具体项', { exact: true }).waitFor()
  }

  await test('组件真实渲染：点击下拉、搜索框单独一行且自动聚焦', async () => {
    await mountBasic({ label: '基础下拉', count: 8, initial: 'c2' })
    const native = page.getByLabel('基础下拉', { exact: true })
    assert.equal(await native.evaluate((el) => el.tagName), 'SELECT')
    const face = page.locator('.ss').first()
    const style = await face.evaluate((el) => {
      const cs = getComputedStyle(el)
      const f = el.querySelector('.ss-face')
      const fs = getComputedStyle(f)
      return {
        height: cs.height,
        faceRadius: fs.borderRadius,
        fontSize: fs.fontSize,
        fontWeight: fs.fontWeight,
        label: f.textContent,
      }
    })
    assert.equal(style.height, '26px', '选择框高度应为26px')
    assert.equal(style.faceRadius, '4px', '选择框圆角应为4px')
    assert.equal(style.fontSize, '12px', '选择框字号应为12px')
    assert.equal(style.fontWeight, '400', '选择框文字应为常规400')
    await openByLabel('基础下拉')
    assert.equal(
      await searchInput().evaluate((el) => document.activeElement === el),
      true,
      '打开后搜索框应自动聚焦',
    )
    const layout = await page.evaluate(() => {
      const pop = document.querySelector('.ss-pop')
      const bar = pop.querySelector('.ss-search')
      const list = pop.querySelector('.ss-list')
      const r1 = bar.getBoundingClientRect()
      const r2 = list.getBoundingClientRect()
      return { barBottom: r1.bottom, listTop: r2.top, listBorderTop: getComputedStyle(list).borderTopWidth }
    })
    assert.ok(layout.listTop >= layout.barBottom - 0.5, '搜索栏应独占一行且在列表上方')
    assert.ok(parseFloat(layout.listBorderTop) >= 1, '搜索栏与列表之间应有分隔')
    const optStyle = await options().first().evaluate((el) => {
      const cs = getComputedStyle(el)
      return { fontWeight: cs.fontWeight, fontSize: cs.fontSize, minHeight: cs.minHeight, lineHeight: cs.lineHeight, whiteSpace: cs.whiteSpace }
    })
    assert.equal(optStyle.fontWeight, '400', '选项不应加粗')
    assert.equal(optStyle.fontSize, '12px')
    assert.equal(optStyle.whiteSpace, 'normal', '长名称应允许换行')
    const selectedStyle = await page.locator('.ss-opt[aria-selected="true"]').evaluate((el) => {
      const cs = getComputedStyle(el)
      const after = getComputedStyle(el, '::after')
      return {
        bg: cs.backgroundColor,
        checkBorder: parseFloat(after.borderRightWidth),
        checkRotate: after.transform,
      }
    })
    assert.notEqual(selectedStyle.bg, 'rgba(0, 0, 0, 0)', '已选项应有背景色')
    assert.ok(selectedStyle.checkBorder > 0, '已选项应显示勾选标记')
    assert.notEqual(selectedStyle.checkRotate, 'none', '勾选标记应旋转为对勾')
    await shot('基础打开.png')
  })

  await test('1/8/12/13 项数量：完整最多12条，更多滚动，较少收短', async () => {
    await mountBasic({ label: '数量下拉', count: 1, empty: false })
    await openByLabel('数量下拉')
    const h1 = await popup().evaluate((el) => el.getBoundingClientRect().height)
    await page.keyboard.press('Escape')
    await mountBasic({ label: '数量下拉', count: 8, empty: false })
    await openByLabel('数量下拉')
    const h8 = await popup().evaluate((el) => el.getBoundingClientRect().height)
    await page.keyboard.press('Escape')
    await mountBasic({ label: '数量下拉', count: 12, empty: false })
    await openByLabel('数量下拉')
    const info12 = await popup().evaluate((el) => {
      const list = el.querySelector('.ss-list')
      const rects = [...el.querySelectorAll('.ss-opt')].map((x) => x.getBoundingClientRect().height)
      return { h: el.getBoundingClientRect().height, clientHeight: list.clientHeight, scrollHeight: list.scrollHeight, row: rects[0] }
    })
    assert.ok(info12.row >= 27.5 && info12.row <= 28.5, '单行高度应为28px，实际 ' + info12.row)
    await page.keyboard.press('Escape')
    await mountBasic({ label: '数量下拉', count: 13, empty: false })
    await openByLabel('数量下拉')
    const info13 = await popup().evaluate((el) => {
      const list = el.querySelector('.ss-list')
      return { h: el.getBoundingClientRect().height, clientHeight: list.clientHeight, scrollHeight: list.scrollHeight, count: el.querySelectorAll('.ss-opt').length }
    })
    assert.equal(info13.count, 13)
    assert.ok(info13.scrollHeight > info13.clientHeight + 5, '13 项应可滚动')
    assert.ok(info13.h <= info12.h + 2, '13 项时列表高度应封顶在约12条')
    assert.ok(h8 < h1 + 5 || h1 > 0, '1 项应比 8 项短')
    assert.ok(h1 < h8, '1 项应比 8 项短')
    assert.ok(h8 < info12.h, '8 项应比 12 项短')
    await shot('十三项滚动.png')
  })

  await test('编码/名称过滤、清空仅清查询、无结果文案与保留已选', async () => {
    await mountBasic({ label: '过滤下拉', count: 13, initial: 'c2' })
    await openByLabel('过滤下拉')
    await searchInput().fill('c12')
    assert.equal(await options().count(), 1, '按编码过滤应只剩 1 项')
    assert.match(await options().first().innerText(), /名称甲类12/)
    await searchInput().fill('名称甲类7')
    assert.equal(await options().count(), 1, '按名称过滤应只剩 1 项')
    assert.equal(await searchInput().inputValue(), '名称甲类7')
    await page.locator('.ss-pop .ss-clear').click()
    assert.equal(await searchInput().inputValue(), '')
    assert.equal(await options().count(), 14, '清空仅清查询应恢复全部选项（含空值项）')
    assert.equal(await page.getByLabel('过滤下拉', { exact: true }).inputValue(), 'c2', '清空查询不应改变已选值')
    assert.equal(await searchInput().evaluate((el) => document.activeElement === el), true)
    await searchInput().fill('完全不存在')
    assert.match(await popup().innerText(), /没有匹配项/)
    await page.keyboard.press('Enter')
    assert.equal(await page.getByLabel('过滤下拉', { exact: true }).inputValue(), 'c2', '无匹配时 Enter 不应改值')
    assert.equal(await popup().isVisible(), true)
    await searchInput().fill('')
    // 清空查询后保留的已选仍标记选中
    assert.equal(await page.locator('.ss-opt[aria-selected="true"]').count(), 1)
  })

  await test('禁用项不可提交、禁用下拉不打开', async () => {
    await mountBasic({ label: '禁用项下拉', count: 3, disabledOption: true, initial: 'c1' })
    await openByLabel('禁用项下拉')
    const dis = page.locator('.ss-opt', { hasText: '禁用选项不可提交' })
    assert.equal(await dis.getAttribute('aria-disabled'), 'true')
    await dis.click({ force: true })
    assert.equal(await page.getByLabel('禁用项下拉', { exact: true }).inputValue(), 'c1')
    assert.equal(await popup().isVisible(), true)
    // 键盘跳过禁用项：continually ArrowDown 只在可用项中循环
    const activeTexts = []
    for (let i = 0; i < 3; i += 1) {
      await page.keyboard.press('ArrowDown')
      activeTexts.push(await page.locator('.ss-opt.active').innerText())
    }
    assert.ok(activeTexts.every((t) => !t.includes('禁用选项')), '方向键不应停在禁用项')
    await page.keyboard.press('Escape')
    await mountBasic({ label: '禁用下拉', count: 2, disabled: true })
    const disSelect = page.getByLabel('禁用下拉', { exact: true })
    assert.equal(await disSelect.isDisabled(), true)
    await disSelect.click({ force: true })
    assert.equal(await popup().count(), 0, '禁用下拉不应弹出')
    assert.match(await page.locator('.ss').innerText(), /全部科目/)
  })

  await test('鼠标/键盘选择、Enter/Esc/Tab/外点取消、焦点恢复与原回调', async () => {
    await mountBasic({ label: '键盘下拉', count: 6, initial: 'c2' })
    const native = page.getByLabel('键盘下拉', { exact: true })
    await openByLabel('键盘下拉')
    // 当前选中项高亮，Down/Up 循环
    await page.keyboard.press('ArrowDown')
    assert.match(await page.locator('.ss-opt.active').innerText(), /3/)
    await page.keyboard.press('ArrowUp')
    await page.keyboard.press('ArrowUp')
    assert.match(await page.locator('.ss-opt.active').innerText(), /1/)
    await page.keyboard.press('Enter')
    await popup().count().then((n) => assert.equal(n, 0, 'Enter 确认后关闭'))
    assert.equal(await native.inputValue(), 'c1')
    assert.equal(await page.evaluate(() => window.__log.map((x) => x.value).join(',')), 'c1')
    assert.equal(await native.evaluate((el) => document.activeElement === el), true, '确认后焦点回到原控件')
    // Esc 取消
    await openByLabel('键盘下拉')
    await searchInput().fill('c5')
    await page.keyboard.press('Escape')
    assert.equal(await popup().count(), 0)
    assert.equal(await native.inputValue(), 'c1', 'Esc 不改值')
    assert.equal(await page.evaluate(() => window.__onChangeCount), 1)
    // Tab 取消并离开到后一按钮
    await openByLabel('键盘下拉')
    await page.keyboard.press('Tab')
    assert.equal(await popup().count(), 0)
    assert.equal(await page.evaluate(() => document.activeElement.id), 'afterBtn', 'Tab 应关闭并移到下一控件')
    // 外点取消不改值；失焦离开时焦点留在用户点击的新控件
    await openByLabel('键盘下拉')
    await page.mouse.click(5, 5)
    assert.equal(await popup().count(), 0)
    assert.equal(await native.inputValue(), 'c1')
    await openByLabel('键盘下拉')
    await page.locator('#afterBtn').click()
    assert.equal(await popup().count(), 0, '点击其他控件应关闭下拉')
    assert.equal(await native.inputValue(), 'c1', '失焦关闭不应改值')
    assert.equal(await page.evaluate(() => document.activeElement.id), 'afterBtn', '失焦关闭后焦点应留在新控件')
    // 鼠标点击选项确认
    await openByLabel('键盘下拉')
    await page.locator('.ss-opt', { hasText: '名称甲类6' }).click()
    assert.equal(await native.inputValue(), 'c6')
    assert.equal(await page.evaluate(() => window.__log.map((x) => x.value).join(',')), 'c1,c6')
    assert.equal(await native.evaluate((el) => document.activeElement === el), true)
  })

  await test('从原生 select 键盘打开、空值与无 value 选项、selectOption 兼容', async () => {
    await mountBasic({ label: '兼容下拉', count: 3, empty: true, noValueOption: true, initial: 'c1' })
    const native = page.getByLabel('兼容下拉', { exact: true })
    await native.focus()
    await page.keyboard.press('ArrowDown')
    await popup().waitFor({ state: 'visible' })
    assert.equal(await searchInput().evaluate((el) => document.activeElement === el), true)
    await page.keyboard.press('Escape')
    // 空值选项
    await openByLabel('兼容下拉')
    await page.locator('.ss-opt', { hasText: '全部科目' }).click()
    assert.equal(await native.inputValue(), '')
    assert.equal(await page.evaluate(() => window.__log.at(-1).value), '')
    // 无 value 属性选项：原生 value 等于文本
    await openByLabel('兼容下拉')
    await searchInput().fill('2026')
    await page.keyboard.press('Enter')
    assert.equal(await native.inputValue(), '2026')
    // 原生 selectOption 仍可用并同步显示
    await native.selectOption('c3')
    assert.equal(await native.inputValue(), 'c3')
    assert.match(await page.locator('.ss-face').innerText(), /3/)
    await native.selectOption('')
    assert.match(await page.locator('.ss-face').innerText(), /全部科目/)
  })

  await test('IME 组合输入不误提交，仅清查询不误选', async () => {
    await mountBasic({ label: '输入法下拉', count: 4, initial: 'c1' })
    const native = page.getByLabel('输入法下拉', { exact: true })
    await openByLabel('输入法下拉')
    await searchInput().fill('名称甲类2')
    // 模拟组合态：compositionstart 后按 Enter 不应提交
    await searchInput().evaluate((el) => el.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true })))
    await page.keyboard.press('Enter')
    assert.equal(await popup().isVisible(), true, '组合态 Enter 不应关闭列表')
    assert.equal(await native.inputValue(), 'c1', '组合态 Enter 不应改值')
    // 真实按键的 isComposing 标记
    await searchInput().evaluate((el) => {
      const ev = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true, isComposing: true })
      el.dispatchEvent(ev)
    })
    assert.equal(await popup().isVisible(), true)
    assert.equal(await native.inputValue(), 'c1')
    await searchInput().evaluate((el) => el.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: '名称甲类2' })))
    assert.equal(await options().count(), 1)
    await page.keyboard.press('Enter')
    assert.equal(await popup().count(), 0)
    assert.equal(await native.inputValue(), 'c2')
  })

  await test('optgroup 分组、禁用项、隐藏回退项与 defaultValue 非受控', async () => {
    await mountBasic({ label: '分组下拉', count: 0, empty: false, optgroup: true, defaultValue: 'g2a', hiddenFallback: 'fallback', valueHasHiddenFallback: false })
    const native = page.getByLabel('分组下拉', { exact: true })
    assert.match(await page.locator('.ss-face').innerText(), /资产项目C/)
    await openByLabel('分组下拉')
    assert.match(await popup().innerText(), /推荐/)
    assert.match(await popup().innerText(), /资产/)
    assert.equal(await page.locator('.ss-group').count(), 2)
    await page.locator('.ss-opt', { hasText: '推荐项目B' }).click({ force: true })
    assert.equal(await native.inputValue(), 'g2a', '分组内禁用项不可选')
    await page.locator('.ss-opt', { hasText: '资产项目D' }).click()
    assert.equal(await native.inputValue(), 'g2b')
    assert.match(await page.locator('.ss-face').innerText(), /资产项目D/, '非受控 defaultValue 模式下也应同步显示')
    void native
  })

  await test('长名称换行、窄视口与底部向上展开不裁切', async () => {
    await mountBasic({ label: '长名称下拉', count: 2, longOption: true, initial: 'long' })
    const longFace = await page.locator('.ss-value').evaluate((el) => ({
      height: el.getBoundingClientRect().height,
      clipped: el.scrollWidth > el.clientWidth,
    }))
    assert.ok(longFace.height <= 26, '已选长名称在触发框中保持单行')
    assert.equal(longFace.clipped, true, '已选长名称在触发框中应为省略不撑宽')
    await openByLabel('长名称下拉')
    const longInfo = await page.locator('.ss-opt', { hasText: '青岚新材料' }).evaluate((el) => {
      const r = el.getBoundingClientRect()
      const pop = document.querySelector('.ss-pop').getBoundingClientRect()
      return { h: r.height, width: r.width, popRight: pop.right, vw: innerWidth, scrollW: document.querySelector('.ss-list').scrollWidth, clientW: document.querySelector('.ss-list').clientWidth }
    })
    assert.ok(longInfo.h > 28, '长名称应换行增高')
    assert.ok(longInfo.popRight <= longInfo.vw, '弹层不应超出窄视口')
    assert.ok(longInfo.scrollW <= longInfo.clientW + 1, '长名称不应产生横向滚动')
    await page.keyboard.press('Escape')
    // 窄视口 320
    await page.setViewportSize({ width: 320, height: 480 })
    await mountBasic({ label: '窄屏下拉', count: 8, initial: 'c1' })
    await openByLabel('窄屏下拉')
    const narrow = await popup().evaluate((el) => {
      const r = el.getBoundingClientRect()
      return { left: r.left, right: r.right, vw: innerWidth }
    })
    assert.ok(narrow.left >= 7 && narrow.right <= narrow.vw - 7, '窄视口弹层应留边距')
    await shot('窄视口.png')
    await page.keyboard.press('Escape')
    await page.setViewportSize({ width: 1100, height: 360 })
    await mountBasic({ label: '底部下拉', count: 13, spacer: 260 })
    await openByLabel('底部下拉')
    const bottom = await popup().evaluate((el) => {
      const r = el.getBoundingClientRect()
      const trigger = document.querySelector('.ss').getBoundingClientRect()
      const list = el.querySelector('.ss-list')
      return { top: r.top, bottom: r.bottom, vh: innerHeight, triggerTop: trigger.top, maxH: list.clientHeight, scrollH: list.scrollHeight, openedUp: r.bottom <= trigger.top + 2 }
    })
    assert.ok(bottom.bottom <= bottom.vh - 4, '底部弹出不应超出视口底部')
    assert.ok(bottom.top >= 0, '底部弹出不应超出视口顶部')
    assert.ok(bottom.openedUp || bottom.maxH < bottom.scrollH, '视口不足应向上展开或缩高')
    await shot('底部展开.png')
    await page.keyboard.press('Escape')
    await page.setViewportSize({ width: 1100, height: 800 })
    // overflow:hidden 滚动容器内不被裁切
    await mountBasic({ label: '滚动容器下拉', count: 8, scroll: true, boxHeight: 40 })
    await openByLabel('滚动容器下拉')
    const hit = await page.evaluate(() => {
      const opt = document.querySelector('.ss-pop .ss-opt')
      const r = opt.getBoundingClientRect()
      const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2)
      return document.querySelector('.ss-pop').contains(top)
    })
    assert.equal(hit, true, '滚动容器内弹层不应被 overflow 裁切')
  })

  await test('深色/青绿/暖白/默认蓝主题均使用现有变量且不固化白色', async () => {
    const themeResults = []
    for (const theme of ['', '青绿', '暖白', '深色']) {
      await page.evaluate((t) => {
        if (t) document.documentElement.dataset.theme = t
        else delete document.documentElement.dataset.theme
      }, theme)
      await mountBasic({ label: '主题下拉', count: 4, initial: 'c2' })
      await openByLabel('主题下拉')
      const colors = await page.evaluate(() => {
        const pop = document.querySelector('.ss-pop')
        const sel = pop.querySelector('.ss-opt[aria-selected="true"]')
        const probe = document.createElement('span')
        probe.style.background = 'var(--surface)'
        document.body.appendChild(probe)
        const surface = getComputedStyle(probe).backgroundColor
        probe.style.background = 'var(--selected)'
        const selected = getComputedStyle(probe).backgroundColor
        probe.style.background = 'var(--accent)'
        const accent = getComputedStyle(probe).backgroundColor
        probe.remove()
        return {
          popupBg: getComputedStyle(pop).backgroundColor,
          selectedBg: getComputedStyle(sel).backgroundColor,
          selectedColor: getComputedStyle(sel).color,
          surface,
          selected,
          accent,
          check: getComputedStyle(sel, '::after').borderRightColor,
        }
      })
      assert.equal(colors.popupBg, colors.surface, '主题 ' + (theme || '默认蓝') + ' 弹层背景应使用 --surface')
      assert.equal(colors.selectedBg, colors.selected, '主题 ' + (theme || '默认蓝') + ' 选中底色应使用 --selected')
      assert.equal(colors.selectedColor, colors.accent, '主题 ' + (theme || '默认蓝') + ' 选中文字应使用 --accent')
      if (theme === '深色') {
        assert.notEqual(colors.popupBg, 'rgb(255, 255, 255)', '深色主题不应固化白色')
      }
      themeResults.push({ theme: theme || '经典蓝', ...colors })
      if (theme === '深色') await shot('深色主题.png')
      else if (theme === '青绿') await shot('青绿主题.png')
      else if (theme === '暖白') await shot('暖白主题.png')
      await page.keyboard.press('Escape')
    }
    await page.evaluate(() => delete document.documentElement.dataset.theme)
    fs.writeFileSync(path.join(RUN, '主题样式.json'), JSON.stringify(themeResults, null, 2), 'utf8')
  })

  await test('弹窗 dialog 置顶内：搜索可聚焦输入、可选择、Esc 只关下拉不关弹窗', async () => {
    await mountBasic({ label: '弹窗下拉', count: 8, initial: 'c1', dialog: true })
    const dialogOpen = await page.locator('#testDialog').evaluate((el) => el.open)
    assert.equal(dialogOpen, true)
    await openByLabel('弹窗下拉')
    assert.equal(await searchInput().evaluate((el) => document.activeElement === el), true, 'dialog 内搜索框应可聚焦')
    const hit = await page.evaluate(() => {
      const pop = document.querySelector('.ss-pop')
      const input = pop.querySelector('input')
      const r = input.getBoundingClientRect()
      return { hit: pop.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2)), inDialog: document.getElementById('testDialog').contains(pop), topLayer: pop.matches(':popover-open') }
    })
    assert.equal(hit.hit, true, 'dialog 置顶时弹层应可点击')
    assert.equal(hit.inDialog, true, '弹层应挂在 dialog 内避免 inert')
    await searchInput().fill('c6')
    await page.keyboard.press('Enter')
    assert.equal(await page.getByLabel('弹窗下拉', { exact: true }).inputValue(), 'c6')
    await openByLabel('弹窗下拉')
    await page.keyboard.press('Escape')
    assert.equal(await popup().count(), 0)
    assert.equal(await page.locator('#testDialog').evaluate((el) => el.open), true, 'Esc 取消下拉不应关闭弹窗')
    await shot('弹窗内.png')
  })

  await test('辅助账：科目/维度/具体项可搜索，目录全量搜索与继续加载、重置保持', async () => {
    await page.evaluate(() => {
      window.__auxDirCalls = []
      window.__auxHandler = async (a) => {
        window.__auxDirCalls.push(a)
        if (a.keyword === '翻页') {
          return { dims: ['项目'], items: [a.offset ? '续页项' : '首页项'], total: 2 }
        }
        if (a.dim === '项目' && a.keyword) {
          return { dims: ['项目', '部门'], items: [a.keyword], total: 1 }
        }
        if (a.dim === '项目') return { dims: ['项目', '部门', '客户'], items: ['P1', 'P10', 'P2'], total: 3 }
        if (a.dim === '部门') return { dims: ['项目', '部门'], items: ['研发部'], total: 1 }
        return { dims: ['项目', '部门'], items: ['甲客户'], total: 1 }
      }
      window.mountAux({
        page: '辅助余额',
        code: '1122',
        exactCode: false,
        from: 202601,
        to: 202612,
        rawPeriod: undefined,
        balanceMode: '原表',
        balanceRangeKey: undefined,
        auxSource: undefined,
        adjustments: undefined,
        exactAux: false,
        aux: '',
        auxKeys: undefined,
        auxPeriodKeys: undefined,
        businessOnly: false,
        dimFilters: [],
        crossDim: undefined,
        sort: [],
        sortKeys: [],
        monthly: false,
        level: 99,
      })
    })
    await page.getByLabel('辅助科目', { exact: true }).waitFor()
    // 科目可搜索
    await openByLabel('辅助科目')
    await searchInput().fill('2202')
    assert.equal(await page.locator('.ss-opt:not([aria-disabled="true"])').filter({ hasText: '应付账款' }).count(), 1)
    await page.locator('.ss-opt', { hasText: '应付账款' }).click()
    await page.waitForFunction(() => window.__auxQ.code === '2202')
    // 维度可搜索并选择项目
    await openByLabel('辅助维度')
    await searchInput().fill('项目')
    await page.locator('.ss-opt', { hasText: '项目' }).first().click()
    await page.waitForFunction(() => window.__auxQ.dimFilters?.some((x) => x[0] === '项目'))
    await page.getByLabel('辅助具体项', { exact: true }).waitFor()
    // 具体项可从列表内搜索（后台全量搜索）并选择
    await openByLabel('辅助具体项')
    await popup().locator('input').fill('P10')
    await page.waitForFunction(() => window.__auxDirCalls.some((a) => a.keyword === 'P10' && a.offset === 0))
    await page.waitForFunction(() => [...document.querySelectorAll('.ss-opt')].some((x) => x.textContent.includes('P10')))
    assert.ok((await popup().innerText()).includes('P10'), '具体项列表应显示后台搜索结果')
    await page.locator('.ss-opt', { hasText: 'P10' }).click()
    await page.waitForFunction(() => window.__auxQ.dimFilters?.some((x) => x[1] === 'P10'))
    // 全量搜索 + 继续加载
    await openByLabel('辅助具体项')
    await popup().locator('input').fill('翻页')
    await page.waitForFunction(() => window.__auxDirCalls.some((a) => a.keyword === '翻页' && a.offset === 0))
    const loadMore = page.getByText('继续加载', { exact: true })
    await loadMore.waitFor({ state: 'visible' })
    await loadMore.click()
    await page.waitForFunction(() => window.__auxDirCalls.some((a) => a.keyword === '翻页' && a.offset === 1))
    await page.waitForFunction(() => [...document.querySelectorAll('.ss-opt')].some((x) => x.textContent.includes('续页项')))
    await page.keyboard.press('Escape')
    // 重置辅助条件：筛选清空、keyword 清空且重新请求目录
    await page.getByRole('button', { name: '重置辅助条件', exact: true }).click()
    await page.waitForFunction(() => (window.__auxQ.dimFilters || []).length === 0)
    await page.waitForFunction(() => {
      const calls = window.__auxDirCalls
      const last = calls[calls.length - 1]
      return last && last.keyword === '' && last.offset === 0
    })
    // 切换页面也会重置维度与目录游标
    await page.getByRole('button', { name: '辅助明细', exact: true }).click()
    await page.waitForFunction(() => window.__auxQ.page === '辅助明细')
    // 跨科目汇总：维度默认客商，具体项仍可搜索并按客商过滤
    await page.getByRole('button', { name: '跨科目汇总', exact: true }).click()
    await page.waitForFunction(() => window.__auxQ.page === '跨科目汇总')
    await page.waitForFunction(() => document.querySelector('select[aria-label="辅助维度"]')?.value === '@party')
    await openByLabel('辅助具体项')
    await popup().locator('input').fill('甲')
    await page.waitForFunction(() => window.__auxDirCalls.some((a) => a.dim === '@party' && a.keyword === '甲'))
    await page.locator('.ss-opt', { hasText: '甲客户' }).click()
    await page.waitForFunction(() => window.__auxQ.crossDim === '@party' && window.__auxQ.dimFilters?.some((x) => x[0] === '@party' && x[1] === '甲客户'))
    await page.keyboard.press('Escape')
  })

  await test('辅助账：迟到的旧目录响应不覆盖新搜索结果', async () => {
    await page.evaluate(() => {
      window.__auxDirCalls = []
      window.__auxLateResolve = null
      window.__auxHandler = (a) => {
        window.__auxDirCalls.push(a)
        if (a.keyword === '慢词') {
          return new Promise((resolve) => {
            window.__auxLateResolve = () =>
              resolve({ dims: ['项目'], items: ['迟到旧项'], total: 1 })
          })
        }
        if (a.keyword === '快词') return { dims: ['项目'], items: ['快速新项'], total: 1 }
        if (a.dim === '项目') return { dims: ['项目'], items: ['P1'], total: 1 }
        return { dims: ['项目'], items: ['甲客户'], total: 1 }
      }
      window.mountAux({
        page: '辅助余额',
        code: '1122',
        exactCode: false,
        from: 202601,
        to: 202612,
        rawPeriod: undefined,
        balanceMode: '原表',
        balanceRangeKey: undefined,
        auxSource: undefined,
        adjustments: undefined,
        exactAux: false,
        aux: '',
        auxKeys: undefined,
        auxPeriodKeys: undefined,
        businessOnly: false,
        dimFilters: [],
        crossDim: undefined,
        sort: [],
        sortKeys: [],
        monthly: false,
        level: 99,
      })
    })
    await page.getByLabel('辅助维度', { exact: true }).waitFor()
    await openByLabel('辅助维度')
    await popup().locator('input').fill('项目')
    await page.locator('.ss-opt', { hasText: '项目' }).first().click()
    await page.waitForFunction(() => window.__auxQ.dimFilters?.some((x) => x[0] === '项目'))
    await openByLabel('辅助具体项')
    await popup().locator('input').fill('慢词')
    await page.waitForFunction(() => typeof window.__auxLateResolve === 'function')
    await popup().locator('input').fill('快词')
    await page.waitForFunction(() => [...document.querySelectorAll('.ss-opt')].some((x) => x.textContent.includes('快速新项')))
    await page.evaluate(() => window.__auxLateResolve())
    await page.waitForTimeout(80)
    const opts = await page.locator('.ss-opt').allInnerTexts()
    assert.ok(opts.some((x) => x.includes('快速新项')), '新关键词结果应保留')
    assert.ok(!opts.some((x) => x.includes('迟到旧项')), '迟到的旧目录响应不应覆盖新结果')
    await page.keyboard.press('Escape')
  })

  await test('偏好真实组件：主选择下拉可搜索并切换主题', async () => {
    await page.evaluate(() => {
      localStorage.removeItem('显示偏好')
      window.mountPrefs()
    })
    await page.locator('#openPref').click()
    await page.locator('.preferences').waitFor()
    const themeSelect = page.getByLabel('主题', { exact: true })
    await themeSelect.click()
    await popup().waitFor()
    await searchInput().fill('深色')
    assert.equal(await page.locator('.ss-opt').count(), 1)
    await page.locator('.ss-opt').click()
    await page.waitForFunction(() => document.documentElement.dataset.theme === '深色')
    assert.match(await page.locator('.ss-face').filter({ hasText: '深色' }).first().innerText(), /深色/)
  })

  await test('期间选择真实组件：月份下拉沿用原日历逻辑且可搜索', async () => {
    await page.evaluate(() => {
      const years = {}
      for (const y of [2024, 2025, 2026])
        years[y] = { from: y * 100 + 1, to: y * 100 + 12, cumulative: [], adjustments: [], missing: [] }
      window.mountPeriod({ from: 202401, to: 202612, periods: ['202401', '202402'], years })
    })
    const picker = page.getByRole('button', { name: '选择期间' })
    assert.match(await picker.innerText(), /2024-01 至 2026-12/)
    await picker.click()
    const dialog = page.locator('dialog.drawer')
    await dialog.waitFor()
    const start = dialog.getByLabel('起始月份', { exact: true })
    const end = dialog.getByLabel('截止月份', { exact: true })
    assert.equal(await start.evaluate((el) => el.tagName), 'SELECT')
    assert.deepEqual(
      await start.locator('option').allTextContents(),
      Array.from({ length: 36 }, (_, i) => {
        const y = 2024 + Math.floor(i / 12)
        const m = (i % 12) + 1
        return y + '-' + String(m).padStart(2, '0')
      }),
    )
    await end.selectOption('202406')
    await start.click()
    await popup().waitFor()
    await searchInput().fill('2025')
    assert.equal(await options().count(), 12, '按年份搜索应筛出12个月')
    await page.locator('.ss-opt', { hasText: '2025-03' }).click()
    assert.match(await dialog.innerText(), /起始月份不能晚于截止月份/)
    const confirm = dialog.getByRole('button', { name: '确定', exact: true })
    assert.equal(await confirm.isDisabled(), true)
    await end.click()
    await popup().waitFor()
    await searchInput().fill('2025-12')
    await page.locator('.ss-opt', { hasText: '2025-12' }).click()
    await confirm.click()
    assert.match(await picker.innerText(), /2025-03 至 2025-12/)
    await dialog.waitFor({ state: 'detached' })
  })

  await test('辅助账远程搜索：等待当前返回后选首项、无结果与Enter防护', async () => {
    await page.evaluate(() => {
      window.__auxCalls = []
      window.__auxHandler = (a) => {
        window.__auxCalls.push(a)
        if (a.dim === '项目' && a.keyword === 'P10' && !a.offset) {
          return new Promise((resolve) => {
            window.__resolveP10 = () =>
              resolve({ dims: ['项目'], items: ['P10'], total: 1 })
          })
        }
        if (a.dim === '项目' && a.keyword === '无此' && !a.offset) {
          return new Promise((resolve) => {
            window.__resolveNone = () =>
              resolve({ dims: ['项目'], items: [], total: 0 })
          })
        }
        if (a.dim === '项目') {
          return { dims: ['项目'], items: ['P1', 'P10'], total: 2 }
        }
        return { dims: ['项目', '部门'], items: ['甲客户'], total: 1 }
      }
    })
    await mountAux(auxBase([['项目', 'P1'], ['部门', '研发']]))
    await pickDim('项目')
    const item = page.getByLabel('辅助具体项', { exact: true })
    assert.equal(await item.inputValue(), 'P1')
    assert.match(await page.locator('.ss[data-label="辅助具体项"]').innerText(), /P1/)
    await openByLabel('辅助具体项')
    await searchInput().fill('P10')
    await page.waitForFunction(() =>
      window.__auxCalls.some((a) => a.keyword === 'P10' && !a.offset),
    )
    assert.equal(await page.locator('.ss-opt.active').count(), 0, '等待返回时不应高亮旧值或全部')
    assert.equal(await page.locator('.ss-opt').count(), 0, '等待返回时不应显示旧候选')
    await page.keyboard.press('Enter')
    assert.equal(await item.inputValue(), 'P1', '等待返回时 Enter 不应提交旧值或全部')
    assert.equal(await popup().isVisible(), true)
    assert.deepEqual(await page.evaluate(() => window.__auxQ.dimFilters), [
      ['项目', 'P1'],
      ['部门', '研发'],
    ])
    await page.evaluate(() => window.__resolveP10())
    await page.waitForFunction(() =>
      [...document.querySelectorAll('.ss-opt')].some((x) => x.textContent.includes('P10')),
    )
    assert.equal(await page.locator('.ss-opt').count(), 1)
    assert.match(await page.locator('.ss-opt.active').innerText(), /P10/)
    await page.keyboard.press('Enter')
    assert.equal(await item.inputValue(), 'P10')
    assert.equal(await popup().count(), 0)
    assert.deepEqual(await page.evaluate(() => window.__auxQ.dimFilters), [
      ['项目', 'P10'],
      ['部门', '研发'],
    ])
    await openByLabel('辅助具体项')
    await searchInput().fill('无此')
    await page.waitForFunction(() =>
      window.__auxCalls.some((a) => a.keyword === '无此' && !a.offset),
    )
    assert.equal(await page.locator('.ss-opt').count(), 0, '等待无结果返回时不应显示旧候选')
    await page.evaluate(() => window.__resolveNone())
    await page.waitForFunction(() =>
      document.querySelector('.ss-pop')?.textContent.includes('没有匹配项'),
    )
    assert.equal(await page.locator('.ss-opt').count(), 0, '无结果不应显示全部占位项')
    assert.equal(await page.locator('.ss-opt.active').count(), 0)
    await page.keyboard.press('Enter')
    assert.equal(await item.inputValue(), 'P10', '无结果 Enter 不应改值')
    assert.equal(await popup().isVisible(), true)
    await page.keyboard.press('Escape')
    assert.equal(await popup().count(), 0)
    assert.deepEqual(await page.evaluate(() => window.__auxQ.dimFilters), [
      ['项目', 'P10'],
      ['部门', '研发'],
    ])
  })

  await test('辅助账远程搜索：迟到结果不覆盖新词，IME组合态不提交', async () => {
    await page.evaluate(() => {
      window.__auxCalls = []
      window.__auxHandler = (a) => {
        window.__auxCalls.push(a)
        if (a.dim === '项目' && a.keyword === '慢词' && !a.offset) {
          return new Promise((resolve) => {
            window.__resolveSlow = () =>
              resolve({ dims: ['项目'], items: ['迟到旧项'], total: 1 })
          })
        }
        if (a.dim === '项目' && a.keyword === '快词' && !a.offset) {
          return { dims: ['项目'], items: ['快速新项'], total: 1 }
        }
        if (a.dim === '项目' && a.keyword === '组合词' && !a.offset) {
          return { dims: ['项目'], items: ['组合匹配'], total: 1 }
        }
        if (a.dim === '项目') {
          return { dims: ['项目'], items: ['P1', 'P10'], total: 2 }
        }
        return { dims: ['项目'], items: ['甲客户'], total: 1 }
      }
    })
    await mountAux(auxBase([['项目', 'P1']]))
    await pickDim('项目')
    const item = page.getByLabel('辅助具体项', { exact: true })
    await openByLabel('辅助具体项')
    await searchInput().fill('慢词')
    await page.waitForFunction(() => typeof window.__resolveSlow === 'function')
    await searchInput().fill('快词')
    await page.waitForFunction(() =>
      [...document.querySelectorAll('.ss-opt')].some((x) => x.textContent.includes('快速新项')),
    )
    assert.match(await page.locator('.ss-opt.active').innerText(), /快速新项/)
    await page.evaluate(() => window.__resolveSlow())
    await page.waitForTimeout(80)
    const texts = await page.locator('.ss-opt').allInnerTexts()
    assert.ok(texts.some((x) => x.includes('快速新项')), '新关键词结果应保留')
    assert.ok(!texts.some((x) => x.includes('迟到旧项')), '迟到响应不应覆盖新结果')
    assert.match(await page.locator('.ss-opt.active').innerText(), /快速新项/)
    await page.keyboard.press('Enter')
    assert.equal(await item.inputValue(), '快速新项')
    assert.deepEqual(await page.evaluate(() => window.__auxQ.dimFilters), [
      ['项目', '快速新项'],
    ])
    await openByLabel('辅助具体项')
    const input = searchInput()
    await input.evaluate((el) =>
      el.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true })),
    )
    await input.fill('组合词')
    assert.ok(
      !(await page.evaluate(() => window.__auxCalls.some((a) => a.keyword === '组合词'))),
      '组合态不应触发搜索',
    )
    await page.keyboard.press('Enter')
    assert.equal(await item.inputValue(), '快速新项', '组合态 Enter 不应误提交')
    assert.equal(await popup().isVisible(), true)
    await input.evaluate((el) =>
      el.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: '组合词' })),
    )
    await page.waitForFunction(() =>
      window.__auxCalls.some((a) => a.keyword === '组合词' && !a.offset),
    )
    await page.waitForFunction(() =>
      [...document.querySelectorAll('.ss-opt')].some((x) => x.textContent.includes('组合匹配')),
    )
    assert.match(await page.locator('.ss-opt.active').innerText(), /组合匹配/)
    await page.keyboard.press('Enter')
    assert.equal(await item.inputValue(), '组合匹配')
  })

  await test('辅助账远程搜索：Tab到继续加载并Enter翻页，离开关闭，Esc取消保留组合', async () => {
    await page.evaluate(() => {
      window.__auxCalls = []
      window.__auxHandler = (a) => {
        window.__auxCalls.push(a)
        if (a.dim === '项目' && a.keyword === '翻页') {
          return a.offset
            ? { dims: ['项目'], items: ['续页项'], total: 3 }
            : { dims: ['项目'], items: ['首页项'], total: 3 }
        }
        if (a.dim === '项目') return { dims: ['项目'], items: ['P1', 'P10'], total: 2 }
        return { dims: ['项目'], items: ['甲客户'], total: 1 }
      }
    })
    await mountAux(auxBase([['项目', 'P1'], ['部门', '研发']]))
    await pickDim('项目')
    const item = page.getByLabel('辅助具体项', { exact: true })
    await openByLabel('辅助具体项')
    await searchInput().fill('翻页')
    await page.waitForFunction(() =>
      [...document.querySelectorAll('.ss-opt')].some((x) => x.textContent.includes('首页项')),
    )
    await page.getByText('继续加载', { exact: true }).waitFor()
    await page.keyboard.press('Tab')
    assert.equal(
      await page.evaluate(() => document.activeElement?.textContent?.trim()),
      '继续加载',
      'Tab 应移到继续加载按钮',
    )
    assert.equal(await popup().isVisible(), true, 'Tab 到弹层内按钮时不应关闭')
    await page.keyboard.press('Enter')
    await page.waitForFunction(() =>
      window.__auxCalls.some((a) => a.keyword === '翻页' && a.offset === 1),
    )
    await page.waitForFunction(() =>
      [...document.querySelectorAll('.ss-opt')].some((x) => x.textContent.includes('续页项')),
    )
    assert.equal(await popup().isVisible(), true)
    await page.keyboard.press('Tab')
    assert.equal(await popup().count(), 0, 'Tab 离开弹层后才关闭')
    assert.equal(await item.inputValue(), 'P1')
    await openByLabel('辅助具体项')
    await searchInput().fill('翻页')
    await page.waitForFunction(() =>
      [...document.querySelectorAll('.ss-opt')].some((x) => x.textContent.includes('首页项')),
    )
    await page.keyboard.press('Escape')
    assert.equal(await popup().count(), 0)
    assert.equal(await item.inputValue(), 'P1', 'Esc 取消不改值')
    await page.waitForFunction(() =>
      window.__auxCalls.some((a) => a.keyword === '' && !a.offset),
    )
    assert.deepEqual(await page.evaluate(() => window.__auxQ.dimFilters), [
      ['项目', 'P1'],
      ['部门', '研发'],
    ])
  })

  await test('下拉外壳尺寸与点击区：舞台/工具栏/原表/映射单元格全覆盖，label可打开', async () => {
    await page.evaluate(() => window.mountContexts())
    await page.waitForFunction(
      () => document.querySelectorAll('.ss').length >= 9,
    )
    const selectors = [
      '#ctxStage .line:first-child .ss',
      '#ctxLabel .ss',
      '#ctxStage .ss[data-label="禁用选择"]',
      '#ctxCore .ss:has(> .aux-code)',
      '#ctxCore .ss:has(> .export-mode)',
      '#ctxCore .ss[data-label="辅助具体项"]',
      '#ctxOriginal header .ss',
      '#ctxMapping .ss',
      '#ctxImportMapping .ss',
    ]
    for (const selector of selectors) {
      await page.locator(selector).scrollIntoViewIfNeeded()
      const info = await page.locator(selector).evaluate((ss) => {
        const sel = ss.querySelector('select')
        const face = ss.querySelector('.ss-face')
        const r = (el) => {
          const b = el.getBoundingClientRect()
          return { x: b.x, y: b.y, w: b.width, h: b.height, right: b.right }
        }
        const rr = r(sel)
        const hit = [0.5, 0.8, 0.97].map((f) => {
          const el = document.elementFromPoint(rr.x + rr.w * f, rr.y + rr.h / 2)
          return el === sel
        })
        return {
          ss: r(ss),
          sel: rr,
          face: r(face),
          hit,
          opacity: getComputedStyle(sel).opacity,
          disabled: !!sel.disabled,
        }
      })
      assert.ok(Math.abs(info.ss.w - info.sel.w) < 0.6, selector + ' 外壳与select应等宽')
      assert.ok(Math.abs(info.ss.h - info.sel.h) < 0.6, selector + ' 外壳与select应等高')
      assert.ok(Math.abs(info.sel.w - info.face.w) < 0.6, selector + ' select应覆盖显示面')
      assert.ok(Math.abs(info.sel.h - info.face.h) < 0.6, selector + ' select应覆盖显示面高度')
      assert.ok(info.hit.every(Boolean), selector + ' 透明select应覆盖至右边箭头')
      assert.equal(info.opacity, '0')
    }
    const widths = await page.evaluate(() => {
      const w = (sel) => Math.round(document.querySelector(sel).getBoundingClientRect().width)
      return {
        aux: w('#ctxCore .ss:has(> .aux-code)'),
        exportMode: w('#ctxCore .ss:has(> .export-mode)'),
        original: w('#ctxOriginal header .ss'),
        mapping: w('#ctxMapping .ss'),
        importMapping: w('#ctxImportMapping .ss'),
      }
    })
    assert.equal(widths.aux, 260)
    assert.equal(widths.exportMode, 76)
    assert.ok(widths.original > 160 && widths.original <= 620)
    assert.ok(widths.mapping <= 240)
    assert.ok(widths.importMapping <= 520)
    for (const selector of selectors.filter((s) => !s.includes('禁用选择'))) {
      await page.locator(selector).scrollIntoViewIfNeeded()
      const box = await page.locator(selector + ' select').boundingBox()
      assert.ok(box, selector + ' 应有可点击区域')
      assert.ok(box.y >= 0 && box.y + box.height <= page.viewportSize().height, selector + ' 应在视口内')
      await page.mouse.click(box.x + box.width - 3, box.y + box.height / 2)
      await popup().waitFor({ state: 'visible' })
      assert.equal(await page.locator('.ss-pop').count(), 1, selector + ' 点击右端应只开一个弹层')
      await page.keyboard.press('Escape')
      await page.waitForFunction(() => !document.querySelector('.ss-pop'))
    }
    await page.locator('#ctxStage .ss[data-label="禁用选择"]').scrollIntoViewIfNeeded()
    const disabledBox = await page.locator('#ctxStage .ss[data-label="禁用选择"] select').boundingBox()
    await page.mouse.click(disabledBox.x + disabledBox.width - 3, disabledBox.y + disabledBox.height / 2)
    assert.equal(await popup().count(), 0, '禁用下拉点击不应打开')
    await page.locator('#ctxLabel').scrollIntoViewIfNeeded()
    const labelBox = await page.locator('#ctxLabel').boundingBox()
    await page.mouse.click(labelBox.x + 8, labelBox.y + labelBox.height / 2)
    await popup().waitFor({ state: 'visible' })
    assert.equal(await page.locator('.ss-pop').count(), 1, '点击 label 文字应只打开一次')
    await page.keyboard.press('Escape')
    await page.waitForFunction(() => !document.querySelector('.ss-pop'))
    const faceBox = await page.locator('#ctxLabel .ss-face').boundingBox()
    await page.mouse.click(faceBox.x + faceBox.width - 4, faceBox.y + faceBox.height / 2)
    await popup().waitFor({ state: 'visible' })
    assert.equal(await page.locator('.ss-pop').count(), 1, '鼠标点击下拉应只打开一次')
    await page.keyboard.press('Escape')
  })

  await test('账套名单与搜索下拉同色同字号、选中不加粗、最多12项并保留右键搜索', async () => {
    await page.evaluate(() => window.mountContexts())
    await openByLabel('舞台选择')
    const ssStyle = await page.evaluate(() => {
      const opt = document.querySelector('.ss-opt[aria-selected="true"]')
      const cs = getComputedStyle(opt)
      return {
        color: cs.color,
        fontSize: cs.fontSize,
        fontWeight: cs.fontWeight,
        lineHeight: cs.lineHeight,
        minHeight: cs.minHeight,
        bg: cs.backgroundColor,
      }
    })
    await page.keyboard.press('Escape')
    await page.evaluate(() => {
      window.__bookOpened = null
      window.__bookClosed = false
      window.__bookFiles = Array.from({ length: 15 }, (_, i) => ({
        file: '1' + String(i).padStart(3, '0') + '示例公司.auditbook',
        status: i === 0 ? '当前窗口' : i === 1 ? '其他窗口已打开' : '',
      }))
      window.mountBookList()
    })
    await page.waitForFunction(() => document.querySelectorAll('.book-list button').length === 15)
    assert.equal(
      await page.getByPlaceholder('搜索公司编码或名称').getAttribute('title'),
      '示例账套目录',
    )
    const book = await page.locator('.book-list button').first().evaluate((el) => {
      const cs = getComputedStyle(el)
      const cur = el.classList.contains('current-book') ? cs : getComputedStyle(document.querySelector('.book-list .current-book'))
      const list = document.querySelector('.book-list')
      const row = el.getBoundingClientRect().height
      return {
        color: cs.color,
        fontSize: cs.fontSize,
        fontWeight: cs.fontWeight,
        lineHeight: cs.lineHeight,
        minHeight: cs.minHeight,
        currentWeight: cur.fontWeight,
        currentColor: cur.color,
        currentBg: cur.backgroundColor,
        row,
        count: document.querySelectorAll('.book-list button').length,
        clientHeight: list.clientHeight,
        scrollHeight: list.scrollHeight,
      }
    })
    assert.equal(book.color, ssStyle.color)
    assert.equal(book.fontSize, ssStyle.fontSize)
    assert.equal(book.fontWeight, ssStyle.fontWeight)
    assert.equal(book.lineHeight, ssStyle.lineHeight)
    assert.equal(book.minHeight, ssStyle.minHeight)
    assert.equal(book.currentWeight, ssStyle.fontWeight)
    assert.equal(book.currentColor, ssStyle.color)
    assert.equal(book.currentBg, ssStyle.bg)
    assert.equal(book.currentWeight, '400')
    assert.equal(book.count, 15)
    assert.ok(book.scrollHeight > book.clientHeight, '15 项应可滚动')
    assert.ok(book.clientHeight >= 12 * book.row - 2, '应至少完整显示 12 项')
    assert.ok(book.clientHeight <= 12 * book.row + 12, '列表高度应封顶约 12 项')
    const search = page.getByPlaceholder('搜索公司编码或名称')
    await search.fill('1014')
    assert.equal(await page.locator('.book-list button').count(), 1)
    assert.match(await page.locator('.book-list button').innerText(), /1014示例公司/)
    await page.locator('.book-list button').click({ button: 'right' })
    await page.getByRole('button', { name: '在新窗口打开', exact: true }).click()
    assert.deepEqual(await page.evaluate(() => window.__bookOpened), [
      '1014示例公司.auditbook',
      true,
    ])
  })

  await test('展开中切换四主题，搜索框和选中项保持常规字重', async () => {
    await mountBasic({ label: '实时主题', count: 15, initial: 'c2' })
    await openByLabel('实时主题')
    const original = await popup().elementHandle()
    const colors = new Set()
    for (const theme of ['青绿', '暖白', '深色', '经典蓝']) {
      const style = await original.evaluate((pop, theme) => {
        document.documentElement.dataset.theme = theme
        const elements = [pop.querySelector('input'), pop.querySelector('[aria-selected=true]'), pop.querySelector('[aria-selected=false]')]
        return [pop.isConnected, getComputedStyle(pop).backgroundColor, ...elements.map(el => {
          const s = getComputedStyle(el)
          return [s.fontSize, s.fontWeight]
        })]
      }, theme)
      assert.equal(style[0], true)
      colors.add(style[1])
      for (const font of style.slice(2)) assert.deepEqual(font, ['12px', '400'])
      assert.equal(await searchInput().evaluate(el => document.activeElement === el), true)
    }
    assert.ok(colors.size >= 3)
    await page.keyboard.press('Escape')
    await page.evaluate(() => delete document.documentElement.dataset.theme)
  })

  for (const scale of [1, 1.25, 1.5]) await test('显示缩放 ' + scale * 100 + '%，长列表定位、12 行和末项搜索', async () => {
    const p = await browser.newPage({ deviceScaleFactor: scale, viewport: { width: Math.floor(1440 / scale), height: Math.floor(960 / scale) } })
    p.setDefaultTimeout(3500)
    try {
      await p.addStyleTag({ path: cssPath })
      await p.evaluate(() => document.body.innerHTML = '<div id="root"></div>')
      await p.addScriptTag({ path: bundlePath })
      await p.evaluate(() => window.mountBasic({ count: 500, empty: false }))
      await p.locator('select').click()
      const box = await p.locator('.ss-pop').evaluate(el => {
        const r = el.getBoundingClientRect(), s = document.querySelector('select').getBoundingClientRect()
        const list = el.querySelector('.ss-list').getBoundingClientRect()
        const shown = [...el.querySelectorAll('.ss-opt')].filter(o => {
          const b = o.getBoundingClientRect()
          return b.top >= list.top && b.bottom <= list.bottom
        }).length
        return [devicePixelRatio, r.left === s.left, r.top - s.bottom, r.right <= innerWidth && r.bottom <= innerHeight, shown]
      })
      assert.deepEqual(box, [scale, true, 4, true, 12])
      await p.screenshot({path: path.join(RUN, '缩放' + scale * 100 + '.png')})
      await p.locator('.ss-search input').fill('名称甲类500')
      await p.keyboard.press('Enter')
      assert.equal(await p.locator('select').inputValue(), 'c500')
    } finally { await p.close() }
  })

  await test('序时账和导入列映射保留自由输入', async () => {
    for (const [mount, label, value] of [['showJournal','科目速切','尚无对应项'],['showImport','附加项 对应列','维度:自定义项']]) {
      await page.evaluate(name => window[name](), mount)
      const input = page.getByLabel(label, { exact:true })
      await input.fill(value)
      assert.equal(await input.inputValue(), value)
      assert.ok(await input.evaluate(el => el.list.options.length > 0))
    }
  })

  await test('科目余额表单元格内下拉 26px，回写辅助维度保留原始组合', async () => {
    await page.evaluate(() => window.showCell())
    const cell = page.locator('[data-field=name] .ss')
    await cell.waitFor()
    assert.equal((await cell.boundingBox()).height, 26)
    await openByLabel('辅助维度')
    await searchInput().fill('原始组合')
    await page.keyboard.press('Enter')
    assert.deepEqual(await page.evaluate(() => window.cellValue), {auxOpen:{'1122':'原始组合'}})
  })

  await test('辅助账切科目及切账后，旧目录不能覆盖当前选择', async () => {
    await page.evaluate(() => {
      window.__auxHandler = a => {
        if (a.keyword === '挂起') return new Promise(resolve => window.finishOld = () =>
          resolve({dims:['项目'],items:['旧目录'],total:1}))
        return {dims:['项目'],items:[a.q.code === '2202' ? '新科目' : '原科目'],total:1}
      }
    })
    await mountAux(auxBase())
    await pickDim('项目')
    const hold = async () => {
      await page.evaluate(() => window.finishOld = null)
      await openByLabel('辅助具体项')
      await searchInput().fill('挂起')
      await page.waitForFunction(() => !!window.finishOld)
    }
    const release = async item => {
      await openByLabel('辅助具体项')
      await options().filter({hasText:item}).click()
      await page.evaluate(() => window.finishOld())
      await openByLabel('辅助具体项')
      assert.equal(await page.getByLabel('辅助具体项').inputValue(), item)
      assert.doesNotMatch(await popup().innerText(), /旧目录/)
      await page.keyboard.press('Escape')
    }
    await hold()
    await openByLabel('辅助科目')
    await options().filter({hasText:'2202'}).click()
    await release('新科目')
    await hold()
    await mountAux(auxBase())
    await pickDim('项目')
    await release('原科目')
  })

  await test('右键命令保持 12px 常规字重，按 Enter 复制整行', async () => {
    await page.evaluate(() => window.showCommands())
    const menu = page.getByRole('menu')
    const copy = menu.getByText('复制整行')
    assert.equal(await menu.locator('select, input').count(), 0)
    assert.deepEqual(await copy.evaluate(el => {
      const cs = getComputedStyle(el)
      return [cs.fontSize, cs.fontWeight, el.offsetHeight]
    }), ['12px', '400', 28])
    await copy.press('Enter')
    assert.equal(await page.evaluate(() => window.copied), 'row')
  })

  await test('对方科目可搜索多选并保留尚未确定，级次与本方选择互不替代', async () => {
    await page.evaluate(() => window.showOpponent())
    await page.locator('tbody tr').first().waitFor()
    await openByLabel('对方科目级次')
    await searchInput().fill('只看末级')
    await page.keyboard.press('Enter')
    await openByLabel('对方科目多选')
    await searchInput().fill('1002')
    await options().click()
    await searchInput().fill('尚未确定')
    await page.keyboard.press('Enter')
    await page.keyboard.press('Escape')
    assert.equal(await page.locator('tbody tr').count(), 2)
    assert.doesNotMatch(await page.locator('tbody').innerText(), /现金/)
    assert.match(await page.locator('tbody').innerText(), /尚未确定/)
    assert.equal(await page.getByLabel('对方科目级次').inputValue(), 'leaf')
    await openByLabel('对方科目多选')
    await options().filter({ hasText: '所有对方科目' }).click()
    await page.keyboard.press('Escape')
    assert.equal(await page.locator('tbody tr').count(), 3)
    await page.getByLabel('本方科目', { exact:true }).click()
    await page.getByLabel('显示明细科目').check()
    await page.getByLabel('搜索科目编码或名称').fill('112201')
    await page.keyboard.press('Enter')
    assert.match(await page.getByLabel('本方科目', { exact:true }).innerText(), /112201/)
  })

  await test('多选对方科目同时选择上下级时只计一次，跨层搜索后可以取消', async () => {
    await page.evaluate(() => {
      const base = {code:'1122', peer:'银行存款', credit:'0', count:1, voucherCount:1, types:[]}
      window.peerTree = [
        {...base,peerCode:'1002',debit:'300',parents:[],level:1,hasChildren:true},
        {...base,peerCode:'100201',peer:'基本户',debit:'200',parents:['1002'],level:2,hasChildren:false},
        {...base,peerCode:'100202',peer:'一般户',debit:'100',parents:['1002'],level:2,hasChildren:false},
      ]
      window.showOpponent()
    })
    await page.getByLabel('展开 1002').waitFor()
    await openByLabel('对方科目多选')
    await searchInput().fill('基本户')
    await options().click()
    assert.match(await page.locator('.band').innerText(), /200[.]00/)
    await searchInput().fill('1002')
    await options().first().click()
    assert.equal(await page.locator('.ss-opt[aria-selected=true]').count(), 2)
    assert.match(await page.locator('.band').innerText(), /300[.]00/)
    await options().first().click()
    await page.keyboard.press('Escape')
    assert.match(await page.locator('.band').innerText(), /200[.]00/)
  })

  await test('远程打字未传等待标志时隐藏旧选项，回车等结果更新后才生效', async () => {
    await mountBasic({ label: '远程候选', count: 1, remote: true })
    await openByLabel('远程候选')
    await searchInput().fill('名称')
    assert.deepEqual(await page.evaluate(() => window.__log), ['名称'])
    assert.match(await popup().innerText(), /正在搜索/)
    assert.equal(await options().count(), 0)
    await page.keyboard.press('Enter')
    assert.equal(await page.locator('#cur').innerText(), '')
    await page.evaluate(() => window.__setBasicCount(2))
    await options().nth(1).waitFor()
    await page.keyboard.press('Enter')
    assert.equal(await page.locator('#cur').innerText(), 'c1')
  })

  await test('多选首项可选，非首位清空项按指定值重置并更新选中标识', async () => {
    await page.evaluate(() => window.showMulti())
    await openByLabel('测试多选')
    const selected = () => popup().locator('[aria-selected=true]').allInnerTexts()
    await options().first().click()
    await options().last().click()
    assert.deepEqual(await selected(), ['甲', '空编码'])
    await options().nth(1).click()
    assert.deepEqual(await selected(), ['不限'])
    await page.keyboard.press('Escape')
    assert.equal(await page.locator('.ss-value').innerText(), '不限')
  })

  await test('对方科目刷新仅剔除失效选择，拆分后全部失效时恢复全表及合计', async () => {
    await page.evaluate(() => {
      const base = {code:'1122', credit:'0', count:1, voucherCount:1, types:[], parents:[], level:1, hasChildren:false}
      window.peerTree = [
        {...base,peerCode:'1001',peer:'现金',debit:'10'},
        {...base,peerCode:'1002',peer:'银行存款',debit:'20'},
        {...base,peerCode:'2202',peer:'应付账款',debit:'40'},
      ]
      window.showOpponent()
    })
    const face = page.locator('.ss[data-label="对方科目多选"] .ss-value')
    await page.locator('tbody tr').nth(2).waitFor()
    await openByLabel('对方科目多选')
    for (const code of ['1001','1002']) await options().filter({hasText:code}).click()
    await page.keyboard.press('Escape')
    assert.match(await face.innerText(), /已选 2 项/)
    await page.evaluate(() => {
      window.peerTree.shift()
      window.showOpponent(2)
    })
    await page.waitForFunction(() => document.querySelector('[data-label="对方科目多选"] select')?.options.length === 3)
    assert.match(await face.innerText(), /已选 1 项/)
    assert.equal(await page.locator('tbody tr').count(), 1)
    assert.match(await page.locator('.band').innerText(), /20[.]00/)
    await page.evaluate(() => { window.peerTree.shift() })
    await page.getByRole('button', {name:'开始全量拆分'}).click()
    await page.waitForFunction(() => document.querySelector('[data-label="对方科目多选"] select')?.options.length === 2)
    assert.equal(await face.innerText(), '所有对方科目')
    assert.match(await page.locator('tbody').innerText(), /2202/)
    assert.match(await page.locator('.band').innerText(), /40[.]00/)
  })

  await test('页面无运行时错误', async () => {
    assert.deepEqual(errors, [], '页面错误：' + errors.join('\n'))
  })

  await browser.close()
}

const report = {
  time: new Date().toISOString(),
  runDir: RUN,
  total: results.length,
  passed: results.length - failed,
  failed,
  results,
}
fs.writeFileSync(path.join(RUN, '验收结果.json'), JSON.stringify(report, null, 2), 'utf8')
console.log('\n验收完成：通过 ' + (results.length - failed) + ' 项，失败 ' + failed + ' 项')
console.log('证据目录：' + RUN)
if (failed) process.exitCode = 1
