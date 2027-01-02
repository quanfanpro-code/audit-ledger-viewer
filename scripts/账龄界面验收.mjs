// 账龄界面行为验收：真实 React 组件 + 模拟账龄接口，在无头浏览器隔离运行，不操作桌面。
// 运行：node scripts/账龄界面验收.mjs
import assert from 'node:assert/strict'
import { chromium } from 'playwright-core'
import { build } from 'esbuild'

async function checkExtra(page, step) {
  const main = page.locator('main.front')
  const age = main.locator('.age')
  const change = async patch => page.evaluate(p => {
    Object.assign(window.state, p)
    window.emitToFrontend('aging-changed', {path: window.bookPath, reason:'calculate'})
  }, patch)
  const lines = [
    {name:'联查甲',code:'1122',dir:'借',closing:'20',bands:['10','10'],opening:'10'},
    {name:'无辅助 · 保证金（112201）',code:'1122',dir:'借',closing:'50',bands:['20','30'],opening:'30'},
    {name:'联查甲',code:'1122',dir:'贷',closing:'60',bands:['50','10'],opening:'0'},
    {name:'联查甲',code:'2202',dir:'贷',closing:'15',bands:['5','10'],opening:'10'},
  ]
  await change({calculated:true, resultId:'extra-directions', limits:[90], worldLines:lines, pending:[]})
  await age.getByRole('button', {name:'按单位明细'}).click()
  await age.getByLabel('科目范围').selectOption('')
  await age.getByLabel('搜索往来单位').fill('')
  const credit = age.getByRole('button', { name:'展开 联查甲 贷' })
  await credit.click()
  await age.locator('tr.child').nth(1).waitFor()
  const amounts = async locator => (await locator.locator('td.num').allInnerTexts()).map(x => Number(x.replaceAll(',', '').replace('—','0')))
  assert.deepEqual(await amounts(age.locator('tr.child')), [60,50,10,0,15,5,10,10])
  assert.deepEqual(await amounts(age.locator('tbody tr:not(.child)').filter({has:page.getByText('联查甲（贷）')})), [75,55,20,10])
  await age.getByRole('button', {name:'按科目汇总'}).click()
  const debit = age.getByRole('button', {name:/展开 .*应收账款 借/})
  await debit.waitFor()
  const foot = await age.locator('tfoot').innerText()
  await debit.click()
  await age.locator('tr.child').nth(1).waitFor()
  const child = await amounts(age.locator('tr.child'))
  assert.deepEqual(child.slice(0,4).map((x,i) => x + child[i+4]), [70,30,40,40])
  assert.match(await age.locator('tbody').innerText(), /1 户 · 无辅助分支 1 项/)
  await age.getByRole('button', {name:/展开 .*应收账款 贷/}).click()
  await age.locator('tr.child').nth(2).waitFor()
  assert.equal(await age.locator('tfoot').innerText(), foot)
  assert.deepEqual(await page.evaluate(() => window.calls.filter(c => c.a?.resultId === 'extra-directions' && c.a.code === '1122' && c.a.view === 'parties').map(c => c.a.direction)), ['借','贷'])
  await debit.click()
  assert.equal(await age.locator('tfoot').innerText(), foot)
  assert.deepEqual(await amounts(age.locator('tr.child')), [60,50,10,0])
  step('同科目同户双方向展开逐列核平，无辅助分支单列，多组展开收起不变总计')
  await change({limits:[365,730,1095,1460,1825], worldLines:null,otherPeriodPending:2,calculated:true, resultId:'extra-ready', completedAt:'2027-01-02 17:00:00', pending:[], blockPreview:true})
  await age.getByRole('button', {name:'按单位明细'}).click()
  await age.getByLabel('搜索往来单位').fill('')
  await age.getByLabel('科目范围').selectOption('')
  await age.getByText('华东机电有限公司').first().waitFor()
  assert.equal(await age.getByText('核查预览 · 查看核对差异', {exact:true}).count(), 1,
    '核实历史的其他期待办不能冲掉当前段的预览阻断')
  await age.getByText('华东机电有限公司').first().dblclick()
  const src = main.locator('.aging-sub')
  await src.locator('tbody tr').first().waitFor()
  assert.doesNotMatch(await src.innerText(), /待核实事项尚未全部处理/)
  await src.getByRole('button', { name: '期初依据' }).first().click()
  const detail = src.getByRole('dialog', { name: '期初依据' })
  await detail.getByText('华东机电有限公司', {exact:true}).first().waitFor()
  assert.match(await detail.innerText(), /1122/)
  assert.match(await detail.innerText(), /默认起算/)
  await detail.getByRole('button', {name:'返回来源'}).click()
  assert.match(await src.locator('tbody').innerText(), /1122\s+应收账款/, '无原码的期初行回退归集科目')
  assert.match(await src.locator('tbody').innerText(), /112201\s+应收设备款/)
  await src.getByRole('button', {name:'112201　应收设备款'}).first().click()
  await page.waitForFunction(() => window.calls.some(c => c.op === 'query' && c.a.q?.page === '明细' &&
    c.a.q.code === '112201' && c.a.q.from === 202301 && c.a.q.to === 202612))
  step('余额来源可查看本户期初依据、联查对应科目明细，阻断预览不误称待核实')
  await page.locator('.book-tabs [role="tab"]', {hasText:'账龄分析'}).first().click()
  await change({resultId:'extra-raw', scope:[{level:'1401',category:'其他应收款'}], worldLines:[
    {name:'非标材料户',code:'1221',rawCode:'140101',rawName:'材料采购明细',dir:'借',closing:'80',bands:['80','0','0','0','0','0'],opening:'0'},
  ]})
  await age.getByText('非标材料户').first().dblclick()
  await src.locator('tbody tr').first().waitFor()
  assert.match(await src.locator('tbody').innerText(), /140101\s+材料采购明细/)
  await src.getByRole('button', {name:'140101　材料采购明细'}).click()
  await page.waitForFunction(() => window.calls.some(c => c.op === 'query' && c.a.q?.page === '明细' &&
    c.a.q.code === '140101' && c.a.q.from === 202301 && c.a.q.to === 202612))
  step('非标来源归集到 1221 后按原科目 140101 展示并联查明细账')
  await page.locator('.book-tabs [role="tab"]', {hasText:'账龄分析'}).first().click()
  await change({scope:[], worldLines:null, otherPeriodPending:0, resultId:'extra-trial', trial:true, completedAt:'不应显示的时间', blockPreview:false})
  await page.waitForFunction(() => window.calls.some(c => c.a?.view === 'parties' && c.a.resultId === 'extra-trial'))
  assert.doesNotMatch(await age.innerText(), /已保存|正式结果|不应显示的时间/)
  assert.match(await age.innerText(), /试算/)
  assert.ok(await age.getByText('导出 XLSX').isDisabled())
  step('试算不冒充已保存，不显示完成时间，不调用已保存结果导出')
  await change({statusError:'账龄计算结果版本已过期，请重新计算'})
  await age.locator('.fault').filter({ hasText:'请重新计算' }).waitFor()
  assert.equal(await age.locator('tbody tr').count(), 0)
  assert.match(await age.locator('.empty').innerText(), /旧账龄结果已失效，请重新计算/)
  await age.getByText('知道了').last().click()
  await change({trial:false, statusError:'', resultId:'before-clear', completedAt:'2027-01-02 17:10:00'})
  await age.getByText('华东机电有限公司').first().waitFor()
  await change({calculated:false, resultId:null})
  await age.getByText('账龄结果已清空，请重新计算').waitFor()
  await page.evaluate(() => window.holdAfter('aging:parties'))
  await change({calculated:true, resultId:'extra-old'})
  await page.waitForFunction(() => window.afterGates['aging:parties']?.used)
  assert.doesNotMatch(await age.innerText(), /结果已清空，请重新计算/)
  await page.getByLabel('账套菜单').click()
  await page.locator('.book-list button', {hasText:'新账套'}).click()
  await page.locator('.topbar .book[title="新账套"]').waitFor()
  await page.evaluate(() => window.releaseAfter('aging:parties'))
  await page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))))
  assert.equal(await page.locator('.age,.aging-sub').count(), 0)
  assert.doesNotMatch(await main.innerText(), /华东机电/)
  step('版本过期清空旧结果并提示重新计算，切换账套后旧请求无法回填')
}

let stepCount = 0
const step = (name) => { stepCount += 1; console.log('通过　' + name) }

const bundle = await build({
  loader: { '.css': 'css' },
  stdin: {
    resolveDir: process.cwd(),
    loader: 'tsx',
    contents: `
import './src/style.css'
import { createRoot } from 'react-dom/client'
import { Workspace } from './src/Workspace'
import { useSettings } from './src/偏好'

const root = createRoot(document.getElementById('root'))
function TestHome() {
  return <Workspace demo={() => {}} display={useSettings()} />
}
window.home = () => root.render(<TestHome />)

const delay = (ms) => new Promise((r) => setTimeout(r, ms))
const month = (y) => Array.from({ length: 12 }, (_, i) => String(y * 100 + i + 1))
const periods = [2023, 2024, 2025, 2026].flatMap(month)
const years = Object.fromEntries(
  [2023, 2024, 2025, 2026].map((y) => [y, { from: y * 100 + 1, to: y * 100 + 12, missing: [], adjustments: [], cumulative: [] }]),
)
const book = () => ({
  profitTitle: '利润表', revision: 1, org: '远川实业（模拟）', book: '模拟账簿',
  path: 'C:\\\\示例\\\\远川.auditbook', start: 202301, end: 202612,
  periods: [periods], years, estimate: state.estimate, journalOnly: false, hasSources: true,
})

// 期初分户行：一个单位的每个科目一行，bands 为精确元字符串，opening 为其中期初带入。
const LINES = [
  { u: 'u1', name: '华东机电有限公司', code: '1122', rawCode: '112201', rawName: '应收设备款', dir: '借', closing: '628400', bands: ['0', '201400', '0', '0', '356800', '70200'], opening: '356800' },
  { u: 'u2', name: '江城建设集团有限公司', code: '1122', dir: '借', closing: '456000', bands: ['136000', '320000', '0', '0', '0', '0'], opening: '320000' },
  { u: 'u3', name: '南湖商贸有限公司', code: '1122', dir: '借', closing: '273600', bands: ['157600', '116000', '0', '0', '0', '0'], opening: '116000' },
  { u: 'u3', name: '南湖商贸有限公司', code: '2202', dir: '贷', closing: '86000', bands: ['86000', '0', '0', '0', '0', '0'], opening: '0' },
  { u: 'u4', name: '新源电气有限公司', code: '2202', dir: '贷', closing: '316000', bands: ['247600', '68400', '0', '0', '0', '0'], opening: '68400' },
  { u: 'u5', name: '海川机械制造有限公司', code: '1122', dir: '借', closing: '188640', bands: ['146640', '42000', '0', '0', '0', '0'], opening: '0' },
]
const SUBJECTS = [
  { code: '1122', name: '应收账款' },
  { code: '2202', name: '应付账款' },
]
// 与后端 store::subject_list 一致：内置归集科目 + 已保存非标一级科目。
const BASE_SUBJECTS = ['1121', '1122', '1123', '1221', '1486', '2202', '2203', '2204', '2241']
const subjectList = () => [
  ...new Set([...BASE_SUBJECTS, ...((state.scope || []).map((x) => x && x.level).filter(Boolean))]),
]
const bandDate = ['2026-06-01', '2025-05-12', '2024-08-15', '2023-09-01', '2022-08-15', '2021-12-31']
const days = (from) => Math.round((Date.parse('2026-12-31') - Date.parse(from)) / 86400000)
// 与后端 Buckets::find 同口径：边界点归前档（limits[i] < days 的个数即档位）。
const bucketOf = (n, limits) => (limits && limits.length ? limits.filter((hi) => hi < n).length : 0)

const state = {
  calculated: false, calculating: false, cancelRequested: false, seq: 0,
  resultId: null, completedAt: '', startDate: '2023-01-01', cutoff: '2026-12-31',
  limits: [365, 730, 1095, 1460, 1825], bills: true,
  estimate: false, configWarning: '', prefRev: 1, prefWarning: '',
  statusError: '', reviewsError: '', defect: '', defectView: '', rev: 1,
  scope: [], importDecomposed: false, openingView: null, segments: null,
  segmentDefault: '', worldLines: null, cutoffLines: null, cutoffBig: null,
  rejectMissingStatusCutoff: false,
          settingsError: '', reviewError: '', importError: '', openingWarnings: [],
          staleResult: false, staleMessage: '',
          pending: [{
    id: 't1', from: '东润商贸有限公司', to: '南湖商贸有限公司', code: '1122', codeName: '应收账款',
    amount: '86000', date: '2026-07-06', voucherTo: '转-026', voucherToKey: '[202607,"转","026"]',
    originalDate: '2024-04-22', originalVoucher: '记-102', originalKey: '[202404,"记","102"]',
    share: '86000', basis: '凭证未注明原批次，两笔同额业务需核实',
  }],
  records: [], openingRows: [], importPreview: null, bigParty: null,
}
window.state = state
const subjectNameOf = (code) =>
  SUBJECTS.find((x) => x.code === code)?.name ??
  ({ '1122': '应收账款', '1221': '其他应收款', '2202': '应付账款' }[code] ?? code)
// 新场景夹具：同一单位同方向多科目、多截止日不同金额/大户。未配置时仍用原 LINES，不影响原业务用例。
function linesAt(cut) {
  if (state.cutoffLines && state.cutoffLines[cut]) return state.cutoffLines[cut]
  if (state.worldLines) return state.worldLines
  return LINES
}
window.bookPath = book().path
window.calls = []
window.listeners = {}
window.listenCalls = []
window.eventSeq = 0
const callbacks = new Map()
let callbackId = 0
function emitToFrontend(event, payload) {
  const l = window.listeners[event]
  if (!l) return false
  const cb = callbacks.get(l.handler)
  if (!cb) return false
  cb({ event, id: l.eventId, payload })
  return true
}
window.emitToFrontend = emitToFrontend

// 按声明的一级码筛原科目前缀，汇总行仍返回归集码。
function matchesCode(l, code) {
  if (!code) return true
  const scope = state.scope.find(x => x.level === code)
  return scope ? subjectNameOf(l.code) === scope.category && l.rawCode?.startsWith(code) : l.code === code
}
function sourceRows(a, cut) {
  const rows = []
  const picked = linesAt(cut ?? state.cutoff).filter(
    (l) =>
      (!a.party || l.name === a.party) &&
      matchesCode(l, a.code) &&
      (!a.direction || l.dir === a.direction),
  )
  const openDays = days(state.startDate)
  const openBand = bucketOf(openDays, state.limits)
  const bandNames = bandLabelsOf(state.limits)
  for (const l of picked) {
    const codeName = subjectNameOf(l.code)
    // 期初带入是其中数：与分档金额同一批次，不重复计一次；其账龄天数按起算日到截止日计，
    // 落入档位与后端 Buckets::find 同口径（如 1460 天归 3–4 年，不再错写成 1–2 年）。
    const openIdx = +l.opening ? l.bands.findIndex((v) => +v && v === l.opening) : -1
    l.bands.forEach((v, i) => {
      if (!+v) return
      const isOpen = i === openIdx
      const rowBand = isOpen ? openBand : i
      const want =
        a.band == null || a.band === -1
          ? true
          : a.band === -2
            ? isOpen
            : a.band === rowBand
      if (!want) return
      if (isOpen) {
        rows.push({
          unit: l.name, code: l.code, codeName,
          from: state.startDate, voucher: '', voucherKey: '',
          memo: '期初账龄表 · 期初表.xlsx', amount: v, days: openDays,
          daysText: String(openDays), band: rowBand, bandName: bandNames[rowBand] ?? '期初带入',
          note: '期初带入 · 导入表行 · 实际账龄可能更长', kind: '期初',
          rowId: [l.code, l.name, '0', rowBand].join('|'),
        })
      } else {
        const openEnded = i === 5
        rows.push({
          unit: l.name, code: l.code, codeName,
          rawCode: l.rawCode, rawName: l.rawName,
          from: bandDate[i], voucher: '记-' + String(300 + i),
          voucherKey: JSON.stringify([202601, '记', String(300 + i)]),
          memo: '销售设备款', amount: v,
          days: openEnded ? '1826天以上' : days(bandDate[i]),
          daysText: openEnded ? '1826天以上' : String(days(bandDate[i])),
          band: i, bandName: bandNames[i] ?? ('第' + (i + 1) + '档'),
          note: '正常发生', kind: '凭证',
          rowId: [l.code, l.name, String(10 + i), i].join('|'),
        })
      }
    })
  }
  return rows
}
// 大户来源模拟：state.bigParty={unit,count,amount} 时按需生成 count 条真实形状的凭证批次，
// 结果缓存在当前页面，供翻页按 512 行切片；不写入 DOM，不改变小户夹具。
function bigSourceRows(big) {
  const key = big.unit + '|' + big.count + '|' + JSON.stringify(state.limits)
  if (window.__bigSourceCache && window.__bigSourceCache.key === key)
    return window.__bigSourceCache.rows
  const bandNames = bandLabelsOf(state.limits)
  const rows = new Array(big.count)
  for (let i = 0; i < big.count; i += 1) {
    const no = String(i + 1).padStart(6, '0')
    rows[i] = {
      unit: big.unit,
      code: '1122',
      codeName: '应收账款',
      from: '2026-06-30',
      voucher: '记-' + no,
      voucherKey: JSON.stringify([202606, '记', no]),
      memo: '大户模拟第' + (i + 1) + '笔',
      amount: '1.0000',
      days: 184,
      daysText: '184',
      band: 0,
      bandName: bandNames[0] ?? '第1档',
      note: '正常发生',
      kind: '凭证',
      rowId: '1122|' + big.unit + '|' + i + '|184',
    }
  }
  window.__bigSourceCache = { key, rows }
  return rows
}

function bandLabelsOf(limits) {
  const def = [365, 730, 1095, 1460, 1825]
  if (!limits || !limits.length) return ['不限账龄']
  if (limits.length === def.length && limits.every((v, i) => v === def[i]))
    return ['1年以内', '1–2年', '2–3年', '3–4年', '4–5年', '5年以上']
  const out = limits.map((n, i) => (i ? limits[i - 1] + 1 + '–' + n + '天' : '0–' + n + '天'))
  out.push(limits[limits.length - 1] + 1 + '天以上')
  return out
}
const fix4 = (n) => Number(n).toFixed(4)
// 与 Rust query.rs classify 同口径：days>阈值才算达标；期初区间跨阈值单列 spanned。
function olderHit(e, threshold) {
  if (!(Number(e.amount) > 0)) return 'out'
  const source = String(e.source || '')
  if (source.startsWith('期初余额(') && source.endsWith(')')) {
    const inner = source.slice('期初余额('.length, -1)
    if (inner.includes('天以上')) return Number(e.days) > threshold ? 'sure' : 'cross'
    const [a, b] = inner.replace(/天/g, '').split('-').map(Number)
    if (Number.isFinite(a) && Number.isFinite(b)) {
      const width = Math.max(0, Math.max(a, b) - Math.min(a, b))
      const shi = Number(e.days)
      const slo = Math.max(0, shi - width)
      if (slo > threshold) return 'sure'
      if (shi <= threshold) return 'out'
      return 'cross'
    }
  }
  return Number(e.days) > threshold ? 'sure' : 'out'
}
function deriveOlderEntries(l) {
  const out = []
  const bands = Array.isArray(l.bands) ? l.bands : []
  const openIdx = Number(l.opening) ? bands.findIndex((v) => Number(v) === Number(l.opening)) : -1
  bands.forEach((v, i) => {
    if (!Number(v)) return
    if (i === openIdx)
      out.push({ amount: v, days: days(state.startDate), source: '期初余额', bucket: i })
    else out.push({ amount: v, days: days(bandDate[i] || bandDate[bandDate.length - 1]), source: '', bucket: i })
  })
  return out
}
// 模拟 query.rs olderThanDays 聚合：只回聚合行（不返回明细），closing=达标金额、spanned=跨阈值金额。
function olderRows(lines, a, byUnit) {
  const threshold = Number(a.olderThanDays)
  const n = state.limits.length ? state.limits.length + 1 : 1
  const map = new Map()
  const names = new Map()
  for (const l of lines) {
    if (!matchesCode(l, a.code)) continue
    if (a.party && l.name !== a.party) continue
    if (a.direction && l.dir !== a.direction) continue
    if (a.search) {
      if (byUnit) {
        if (!l.name.includes(a.search)) continue
      } else if (!l.code.includes(a.search) && !subjectNameOf(l.code).includes(a.search)) continue
    }
    const entries = Array.isArray(l.entries) ? l.entries : deriveOlderEntries(l)
    let any = false
    const local = { closing: 0, opening: 0, spanned: 0, bands: Array(n).fill(0), units: new Set(), codes: new Set() }
    for (const e of entries) {
      const hit = olderHit(e, threshold)
      if (hit === 'out') continue
      any = true
      if (hit === 'cross') {
        local.spanned += Number(e.amount)
        continue
      }
      local.closing += Number(e.amount)
      if (String(e.source || '').startsWith('期初余额')) local.opening += Number(e.amount)
      const b = e.bucket != null ? Number(e.bucket) : bucketOf(Number(e.days), state.limits)
      if (b >= 0 && b < n) local.bands[b] += Number(e.amount)
    }
    if (!any) continue
    const key = byUnit ? l.name + '|' + l.dir : l.code + '|' + l.dir
    let cur = map.get(key)
    if (!cur) {
      cur = { closing: 0, opening: 0, spanned: 0, bands: Array(n).fill(0), units: new Set(), codes: new Set() }
      map.set(key, cur)
    }
    cur.closing += local.closing
    cur.opening += local.opening
    cur.spanned += local.spanned
    local.bands.forEach((v, i) => (cur.bands[i] += v))
    local.units.forEach((v) => cur.units.add(v))
    local.codes.forEach((v) => cur.codes.add(v))
    cur.units.add(l.name)
    cur.codes.add(l.code)
    if (!byUnit) names.set(l.code, subjectNameOf(l.code))
  }
  const rows = []
  for (const [key, g] of map) {
    const [obj, dir] = key.split('|')
    const closing = fix4(g.closing)
    const spanned = fix4(g.spanned)
    const opening = fix4(g.opening)
    const bands = g.bands.map(fix4)
    if (byUnit) {
      const single = g.codes.size === 1 ? [...g.codes][0] : ''
      rows.push({
        key: obj, rowId: key, name: obj, unit: obj, dir, direction: dir === '借' ? 'debit' : 'credit',
        code: single, codes: [...g.codes], count: g.codes.size, closing, opening, bands, spanned,
        olderThan: closing, olderSpanned: spanned,
      })
    } else {
      const name = names.get(obj) ?? subjectNameOf(obj)
      rows.push({
        key: obj, rowId: key, code: obj, name, dir, direction: dir === '借' ? 'debit' : 'credit',
        units: g.units.size, count: g.units.size, closing, opening, bands, spanned,
        olderThan: closing, olderSpanned: spanned,
      })
    }
  }
  return rows
}
// 模拟后端 all:true 一次取全：返回完整行、总数与每页 512 行的 pages 元数据；
// 可通过 state.defect 注入异常响应，用于验证前端拒绝截断、重复身份、页间不连续与结果变化。
function allOut(rows, a, view, limits) {
  let list = rows
  let total = list.length
  let pages = []
  for (let i = 0; i < total; i += 512) pages.push({ index: i, returned: Math.min(512, total - i) })
  const out = {
    view, resultId: state.resultId, cutoffDate: a.cutoffDate || state.cutoff, startDate: state.startDate,
    total, count: total, rows: list, index: 0, returned: total, hasMore: false, pages,
    limitsDays: limits ?? state.limits, bandLabels: bandLabelsOf(limits ?? state.limits),
  }
  const d = state.defect
  if (d && (!state.defectView || state.defectView === view)) {
    if (d === 'rowId-dup' && out.rows.length > 1)
      out.rows[1] = { ...out.rows[1], rowId: out.rows[0].rowId }
    else if (d === 'amount-bad')
      out.rows[0] = {
        ...out.rows[0], closing: 'NaN', opening: 'NaN', amount: 'NaN', diff: 'NaN',
        postClosing: 'NaN', adjust: 'NaN', bands: Array.isArray(out.rows[0].bands) ? out.rows[0].bands.map(() => 'NaN') : 'NaN',
      }
    else if (d === 'truncate') {
      out.rows = out.rows.slice(0, Math.max(0, out.rows.length - 1))
    } else if (d === 'pages-overshoot') {
      out.pages = [{ index: 0, returned: total + 1 }]
    } else if (d === 'pages-gap') {
      const half = Math.max(1, total - 1)
      out.pages = [{ index: 0, returned: half }, { index: half + 3, returned: Math.max(0, total - half) }]
    } else if (d === 'pages-missing') delete out.pages
    else if (d === 'hasMore') out.hasMore = true
    else if (d === 'resultId') out.resultId = 'other-result'
    else if (d === 'cutoff') out.cutoffDate = '1999-01-01'
    else if (d === 'count') out.count = total + 1
    else if (d === 'key-empty') out.rows[0] = { ...out.rows[0], key: '', unit: '', code: '' }
  }
  return out
}
function openingData() {
  const labels = bandLabelsOf(state.limits)
  const count = labels.length
  const zeros = (balance) => [String(balance), ...Array(Math.max(0, count - 1)).fill('0')]
  const rows = LINES.map((l) => {
    const nm = SUBJECTS.find((x) => x.code === l.code).name
    const def = zeros(l.closing)
    const savedRow = (state.openingRows || []).filter(
      (r) => r && r.code === l.code && r.party === l.name && r.dir === l.dir,
    ).at(-1)
    const explicit = savedRow && !savedRow.restore && (savedRow.explicit || savedRow.touched || savedRow.source === '手工' || savedRow.source === '期初导入' || savedRow.source === '导入' || savedRow.source === '导入表 · 期初表.xlsx')
    return {
      code: l.code, name: nm, party: l.name, dir: l.dir, balance: l.closing,
      bands: explicit || savedRow ? (savedRow.bands || def) : def,
      defaultBands: def, saved: !!savedRow && !savedRow.restore, source: savedRow ? (explicit ? (savedRow.source === '手工' ? '手工' : (savedRow.source || '期初导入')) : '默认起算') : '默认起算',
      leaves: [{ code: l.code, name: nm, dir: l.dir, balance: l.closing }],
    }
  })
  const controls = [
    { code: '1122', name: '应收账款', dir: '借', bookTotal: '1546640.0000', controlTotal: '1546640.0000', gap: '0.0000', balanced: true },
    { code: '2202', name: '应付账款', dir: '贷', bookTotal: '402000.0000', controlTotal: '402000.0000', gap: '0.0000', balanced: true },
  ]
  return {
    view: 'opening', startDate: state.startDate, bandCount: count, limitsDays: state.limits,
    rows, controls, gaps: [], warnings: state.openingWarnings || [],
  }
}
async function handleInvoke(cmd, args) {
  let { op, a = {} } = args ?? {}
  // stop_job 的参数是 { jobId }，没有 op 字段，先归一化再分发。
  if (op === undefined && args && args.jobId !== undefined) { op = 'stop_job'; a = args }
  if (cmd === 'plugin:event|listen') {
    window.listenCalls.push(args.event)
    const eventId = ++window.eventSeq
    window.listeners[args.event] = { handler: args.handler, eventId }
    return eventId
  }
  if (cmd === 'plugin:event|unlisten') {
    const l = window.listeners[args.event]
    if (l && l.eventId === args.eventId) delete window.listeners[args.event]
    return
  }
  if (cmd.startsWith('plugin:event|')) return 1
  window.calls.push({ op, a })
  const s = state
  switch (op) {
    case 'folderList':
      return [{ file: '新账套.auditbook', status: '' }]
    case 'folderOpen':
      return { ...book(), path: a.file, org: '新账套', revision: 2 }
    case 'startup':
    case 'info':
      return book()
    case 'bookFolder':
      return 'C:\\\\示例'
    case 'accountNames':
      return [
        ...SUBJECTS.map((s) => [s.code, s.name]),
        ['1121', '应收票据'],
        ['1221', '其他应收款'],
        ['6001', '主营业务收入'],
        ['1131', '应收往来'],
        ['1002', '银行存款'],
      ]
    case 'query':
      if (a.q?.page === '余额')
        return {
          count: 2, epoch: 1,
          cols: ['科目编码', '科目名称', '方向', '期初余额', '期末余额', '借方发生', '贷方发生'],
          colKeys: ['code', 'name', 'level', 'dir', 'opening', 'closing', 'dr', 'cr'],
          lines: false, debit: 0, credit: 0, open: 0, note: '',
        }
      return { count: 0, epoch: 1, cols: [], colKeys: [], lines: false, debit: 0, credit: 0, open: 0, note: '' }
    case 'page':
      return {
        rows: [
          { cells: ['1122', '应收账款', '1', '借', '792800', '1546640', '753840', '0'], rowId: 'b1' },
          { cells: ['2202', '应付账款', '1', '贷', '68400', '402000', '0', '333600'], rowId: 'b2' },
        ],
      }
    case 'analysisPrefs': {
      if (!a.save) return { baseRev: s.prefRev, aliases: [], align: [], rules: [], alerts: false }
      s.prefRev += 1
      const out = { baseRev: s.prefRev }
      if (s.prefWarning) {
        out.agingWarning = s.prefWarning
        emitToFrontend('aging-warning', { path: book().path, message: s.prefWarning, op: 'analysisPrefs' })
      }
      return out
    }
    case 'config': {
      if (a.key && !('单位' in a)) {
        const out = { ok: true }
        if (s.configWarning) {
          out.agingWarning = s.configWarning
          emitToFrontend('aging-warning', { path: book().path, message: s.configWarning, op: 'config' })
        }
        return out
      }
      const next = {
        ...book(),
        org: a['单位'] || book().org,
        book: a['账簿'] || book().book,
        estimate: a.estimate ?? s.estimate,
        ...(s.configWarning ? { agingWarning: s.configWarning } : {}),
      }
      s.estimate = next.estimate
      if (s.configWarning)
        emitToFrontend('aging-warning', { path: book().path, message: s.configWarning, op: 'config' })
      return next
    }
    case 'history':
      return { templates: [], batches: [] }
    case 'multiDimAccounts':
      return [{ code: '1122', name: '应收账款', dims: ['客户', '供应商'], auto: '客户', rule: '', status: '待核' }]
    case 'reportsMultiYear':
      return {
        columns: [{
          year: 2026, title: '利润表', version: '小企业会计准则',
          versions: { 小企业会计准则: [2023, null] },
          baseRev: 'rpt-1',
          coverage: { from: 202601, to: 202612, ok: true, label: '2026年12月' },
          settings: { forms: {}, maps: {}, groups: [] },
          names: {}, catalog: {}, accounts: {}, pending: [],
          balance: [], income: [], trace: [], checks: [], detail: [], points: [],
          reliability: {}, inputs: {}, missingIncome: [], warnings: [],
        }],
        balance: [], income: [],
      }
    case 'voucherCatalog': {
      const v = JSON.stringify([202601, '记', '301'])
      if (!('year' in a)) return { years: [2026] }
      if (!('rawp' in a)) return { periods: ['202601'] }
      if (!('word' in a)) return { words: ['记'] }
      return { count: 1, numbers: [{ v, no: '301' }] }
    }
    case 'pairGroups':
      return { groups: [], accountDirection: '' }
    case 'finance': {
      const leaf = (id, name) => ({
        state: '有效数值', name, value: 0.1, id, children: [], reason: '',
      })
      const dupont = [{
        state: '有效数值', name: '净资产收益率', value: 0.1, id: 0, reason: '',
        children: [
          {
            state: '有效数值', name: '营业净利率', value: 0.1, id: 1, reason: '',
            children: [leaf(4, '净利润'), leaf(5, '营业收入')],
          },
          {
            state: '有效数值', name: '总资产周转率', value: 0.5, id: 2, reason: '',
            children: [leaf(6, '营业收入'), leaf(7, '资产总额')],
          },
        ],
      }]
      return {
        ticket: 1, columns: [0], roles: ['value'], baseStart: null, categories: [], ratioCols: [0],
        changeCols: [null], detailRows: [], headers: ['期末'], names: ['（示例）'], rows: [[[0, null, false, '', '', null]]],
        hits: {}, note: '', periods: [{ ok: true, label: '2026年12月', from: 202601, to: 202612, prior: null }],
        options: { expenseBases: [], notices: [], dupont, dupontWarnings: [''] },
      }
    }
    case 'aging':
      switch (a.view) {
        case 'status': {
          if (s.statusError) throw Error(s.statusError)
          // 真实 Rust CLI 响应回放模式：原样返回已保存的真实 status，不经过模拟计算。
          if (s.realStatus && window.realFx) {
            if (s.realStatus === '01') return window.realFx.status01
            if (s.realStatus === '07') return window.realFx.status07
            if (s.realStatus === '05' && window.realFx.status05) return window.realFx.status05
            return window.realFx.status02
          }
          if (s.rejectMissingStatusCutoff && a.cutoffDate && !(s.segments && s.segments[a.cutoffDate]))
            throw Error(
              '本结果未计算截止日 ' + a.cutoffDate + '，已有截止日：' +
                (s.segments ? Object.keys(s.segments).join('、') : s.cutoff),
            )
          // segmentDefault 模拟真实后端无参 status：始终返回默认（最后一个）截止日段，
          // 不因最近一次按日期查询而改变；带 cutoffDate 的 status 才返回指定段。
          const segDate =
            a.cutoffDate && s.segments && s.segments[a.cutoffDate]
              ? a.cutoffDate
              : !a.cutoffDate && s.segmentDefault && s.segments && s.segments[s.segmentDefault]
                ? s.segmentDefault
                : ''
          if (segDate) {
            const seg = s.segments[segDate]
            if (a.cutoffDate && seg.state === 'ready') {
              s.resultId = seg.resultId
              s.cutoff = seg.cutoffDate
              s.completedAt = seg.completedAt
              s.calculated = true
            }
            return { view: 'status', openingSource: '指定日期', ...seg, cutoffDates: Object.keys(s.segments) }
          }
          if (!s.calculated)
            return {
              view: 'status', state: 'not_calculated', defaultStart: s.startDate, defaultCutoff: s.cutoff,
              limitsDays: s.limits, includeBills: s.bills, subjects: subjectList(),
              subjectScope: (s.scope || []).map((x) => ({ ...x })),
            }
          return {
            view: 'status', state: 'ready', resultId: s.resultId, startDate: s.startDate, cutoffDate: s.cutoff,
            trial: !!s.trial, completedAt: s.completedAt, limitsDays: s.limits, includeBills: s.bills,
            subjects: subjectList(), subjectScope: (s.scope || []).map((x) => ({ ...x })),
            openingSource: '指定日期',
            preview: s.pending.length > 0 || !!s.blockPreview,
            pendingCount: s.pending.length,
            pendingAmount: s.pending.length > 0 ? '86000' : '0.0000',
            exportable: s.pending.length === 0 && !s.blockPreview,
            ...(s.segments ? { cutoffDates: Object.keys(s.segments) } : {}),
          }
        }
        case 'parties': {
          if (a.olderThanDays != null)
            return allOut(olderRows(linesAt(a.cutoffDate || s.cutoff), a, true), a, 'parties')
          // 真实 Rust CLI 响应回放：02_parties_all.json 是真实桌面后台 all:true 响应（1025 行，pages 512/512/1）。
          if (window.realFx && a.all && a.resultId === window.realFx.parties02.resultId)
            return window.realFx.parties02
          if (
            window.realFx &&
            window.realFx.parties01 &&
            a.resultId === window.realFx.parties01.resultId
          ) {
            const p = window.realFx.parties01
            if (p.pages || !a.all) return p
            // 01 旧夹具为未分页桌面响应；按同版本 all:true 口径补齐分页元数据，行数据保持真实响应不变。
            return { ...p, pages: p.rows.length ? [{ index: 0, returned: p.rows.length }] : [] }
          }
          if (s.partyCount) {
            const many = []
            for (let i = 0; i < s.partyCount; i++) {
              const nm = '批量单位' + String(i).padStart(4, '0')
              many.push({
                key: nm, rowId: nm + '|借', name: nm, unit: nm, dir: '借', direction: 'debit',
                code: '1122', codes: ['1122'], count: 1, closing: '100.0000', opening: '0.0000',
                bands: state.limits.length ? [ ...Array(state.limits.length + 1).fill('0.0000') ].map((v, k) => k === 0 ? '100.0000' : v) : ['100.0000'],
              })
            }
            return allOut(many, a, 'parties')
          }
          // 同一单位兼有借贷时按方向返回两行（rowId=单位|方向），前端不得合并或轧差。
          const values = new Map()
          for (const l of linesAt(a.cutoffDate || s.cutoff)) {
            if (!matchesCode(l, a.code)) continue
            if (a.search && !l.name.includes(a.search)) continue
            if (a.direction && l.dir !== a.direction) continue
            const key = l.name + '|' + l.dir
            const cur = values.get(key) || {
              key: l.name, rowId: key, name: l.name, unit: l.name, dir: l.dir,
              direction: l.dir === '借' ? 'debit' : 'credit', code: l.code, codes: [],
              count: 0, closing: 0, opening: 0, bands: state.limits.length ? Array(state.limits.length + 1).fill(0) : [0],
            }
            cur.codes.push(l.code)
            cur.count = cur.codes.length
            if (cur.codes.length !== 1) cur.code = ''
            cur.closing += Number(l.closing)
            cur.opening += Number(l.opening)
            if (state.limits.length)
              for (let i = 0; i < cur.bands.length; i++) cur.bands[i] += Number(l.bands[i] ?? 0)
            else cur.bands[0] += Number(l.closing)
            values.set(key, cur)
          }
          const rows = [...values.values()].map((r) => ({
            ...r, closing: String(r.closing), opening: String(r.opening), bands: r.bands.map(String),
          }))
          if (s.bigParty) {
            const b = s.bigParty
            rows.push({
              key: b.unit, rowId: b.unit + '|借', name: b.unit, unit: b.unit, dir: '借',
              direction: 'debit', code: '1122', codes: ['1122'], count: 1,
              closing: b.amount, opening: '0.0000',
              bands: state.limits.length
                ? [b.amount, ...Array(state.limits.length).fill('0.0000')]
                : [b.amount],
            })
          }
          return allOut(rows, a, 'parties')
        }
        case 'subjects': {
          const count = state.limits.length ? state.limits.length + 1 : 1
          const subjectLines = linesAt(a.cutoffDate || state.cutoff)
          if (a.olderThanDays != null)
            return allOut(olderRows(subjectLines, a, false), a, 'subjects')
          if (a.party) {
            const rows = subjectLines.filter(
              (l) => l.name === a.party && matchesCode(l, a.code) && (!a.direction || l.dir === a.direction),
            ).map((l) => ({
              key: l.code, rowId: [l.code, l.name, l.dir].join('|'), code: l.code,
              name: subjectNameOf(l.code), dir: l.dir,
              units: 1, count: 1, closing: l.closing, bands: l.bands, opening: l.opening,
            }))
            return allOut(rows, a, 'subjects')
          }
          // 按科目汇总：同科目下借贷分方向各成一行，不轧差。
          const subjRows = []
          for (const { code, name } of SUBJECTS) {
            for (const dir of ['借', '贷']) {
              const lines = subjectLines.filter((l) => l.code === code && l.dir === dir)
              if (!lines.length) continue
              const bands = Array(count).fill(0)
              for (const l of lines)
                for (let i = 0; i < bands.length; i++) bands[i] += Number(l.bands[i] ?? 0)
              subjRows.push({
                key: code, rowId: code + '|' + dir, code, name, dir,
                direction: dir === '借' ? 'debit' : 'credit',
                closing: String(lines.reduce((x, l) => x + Number(l.closing), 0)),
                bands: bands.map(String),
                opening: String(lines.reduce((x, l) => x + Number(l.opening), 0)),
                units: lines.length, count: lines.length,
              })
            }
          }
          return allOut(subjRows, a, 'subjects')
        }
        case 'sources': {
          // 真实桌面同版本响应回放：01_sources.json 为真实后台查询结果，不经过模拟数据。
          if (
            s.realStatus === '01' &&
            window.realFx &&
            window.realFx.sources01 &&
            window.realFx.sources01.resultId === s.resultId
          ) {
            const p = window.realFx.sources01
            if (a.all) {
              if (p.pages) return p
              // 01 旧夹具为未分页桌面响应；按同版本 all:true 口径补齐分页元数据，行数据保持真实响应不变。
              return { ...p, pages: p.rows.length ? [{ index: 0, returned: p.rows.length }] : [] }
            }
            const idx = Number.isInteger(a.index) && a.index >= 0 ? a.index : 0
            const allRows = p.rows ?? []
            const total = Number(p.total ?? p.count ?? allRows.length)
            const slice = allRows.slice(idx, idx + 512)
            const { pages: _pages, ...rest } = p
            return {
              ...rest,
              rows: slice,
              index: idx,
              count: total,
              total,
              returned: slice.length,
              hasMore: idx + slice.length < total,
            }
          }
          const cut = a.cutoffDate || s.cutoff
          const cutoffBig = s.cutoffBig && s.cutoffBig[cut]
          const big = cutoffBig && a.party === cutoffBig.unit
            ? cutoffBig
            : s.bigParty && a.party === s.bigParty.unit
              ? s.bigParty
              : null
          const rows = big ? bigSourceRows(big) : sourceRows(a, cut)
          const bandName = a.band == null || a.band === -1 ? '期末余额' : a.band === -2 ? '其中期初带入' : '第' + (a.band + 1) + '档'
          const total = big ? big.count : rows.length
          const amount = big
            ? big.amount
            : String(rows.reduce((x, r) => x + Number(r.amount), 0))
          const header = {
            title: a.partyName || a.codeName || '', startDate: s.startDate, cutoffDate: cut,
            band: a.band ?? -1, bandName, amount, count: total,
          }
          if (a.all) {
            const out = allOut(rows, a, 'sources')
            out.header = header
            return out
          }
          // 余额来源单页响应（与真实后端 finish 的分页字段一致：无 pages，index 为行偏移）。
          const idx = Number.isInteger(a.index) && a.index >= 0 ? a.index : 0
          const slice = rows.slice(idx, idx + 512)
          const out = {
            view: 'sources', resultId: state.resultId, cutoffDate: cut,
            startDate: state.startDate, limitsDays: state.limits,
            bandLabels: bandLabelsOf(state.limits),
            cols: ['往来单位', '科目编码', '科目名称', '计龄起点', '凭证', '摘要', '剩余金额', '天数', '账龄', '说明'],
            colKeys: ['unit', 'code', 'codeName', 'from', 'voucher', 'memo', 'amount', 'days', 'band', 'note'],
            colTypes: {
              unit: 'text', code: 'code', codeName: 'text', from: 'date', voucher: 'text',
              memo: 'text', amount: 'amount', days: 'text', band: 'text', note: 'text',
            },
            header, totals: { amount }, index: idx, count: total, total,
            returned: slice.length, hasMore: idx + slice.length < total, rows: slice,
          }
          const d = state.defect
          if (d && (!state.defectView || state.defectView === 'sources')) {
            if (d === 'rowId-dup' && out.rows.length > 1)
              out.rows[1] = { ...out.rows[1], rowId: out.rows[0].rowId }
            else if (d === 'amount-bad')
              out.rows[0] = { ...out.rows[0], amount: 'NaN' }
            else if (d === 'truncate') out.rows = out.rows.slice(0, Math.max(0, out.rows.length - 1))
            else if (d === 'index') out.index = idx + 1
            else if (d === 'returned') out.returned = slice.length + 1
            else if (d === 'hasMore') out.hasMore = !out.hasMore
            else if (d === 'header-count') out.header = { ...out.header, count: total + 1 }
            else if (d === 'resultId') out.resultId = 'other-result'
            else if (d === 'cutoff') out.cutoffDate = '1999-01-01'
            else if (d === 'count') out.count = total + 1
            else if (d === 'key-empty') out.rows[0] = { ...out.rows[0], unit: '', code: '' }
            else if (d === 'short-page') {
              out.rows = out.rows.slice(0, Math.max(0, out.rows.length - 1))
              out.returned = out.rows.length
              out.hasMore = idx + out.returned < total
            } else if (d === 'header-amount')
              out.header = { ...out.header, amount: String(Number(amount) + 1) }
            else if (d === 'header-cutoff')
              out.header = { ...out.header, cutoffDate: '1999-01-01' }
            else if (d === 'no-resultId') delete out.resultId
            else if (d === 'no-cutoff') delete out.cutoffDate
            else if (d === 'no-count') delete out.count
            else if (d === 'no-total') delete out.total
          }
          return out
        }
        case 'reconcile': {
          const rows = [
            { code: '1122', rowId: '1122|借', name: '应收账款', dir: '借', opening: '792800.0000', dr: '753840.0000', cr: '0.0000', closing: '1546640.0000', bands: '1546640.0000', diff: '0.00', postClosing: '1546640.0000', adjust: '0', control: '1546640.0000', controlGap: '0.00', preOk: true, units: 4 },
            { code: '2202', rowId: '2202|贷', name: '应付账款', dir: '贷', opening: '68400.0000', dr: '0.0000', cr: '333600.0000', closing: '402000.0000', bands: '402000.0000', diff: '0.00', postClosing: '402000.0000', adjust: '0', control: '402000.0000', controlGap: '0.00', preOk: true, units: 2 },
          ]
          const out = allOut(rows, a, 'reconcile')
          if (s.blockPreview) Object.assign(out, {
            blockers: ['跨年分户核对未通过'],
            subjectStart: [{ raw: '112201', code: '1122', top: false, basis: '原表', control: '120.0000', parts: '120.0000', gap: '0.0000' }],
            subjectCutoff: [{ raw: '112202', code: '1122', top: true, basis: '滚算', control: '157.0000', parts: '156.9999', gap: '-0.0001' }],
            yearBridges: [
              { raw: '112201', unit: '跨年甲户', year: 2026, previous: '123.0000', opening: '100.0000', gap: '-23.0000', status: '不一致', blocking: true },
              { raw: '112202', unit: '跨年乙户', year: 2026, previous: null, opening: '30.0000', gap: null, status: '缺上年末', blocking: true },
            ],
            startDetails: ['起算日余额缺少依据'], cutoffDetails: ['截止日余额缺少依据'],
          })
          out.notes = ['原账按科目核对，借贷分别核对序时账。本账无重分类与对抵调整。']
          out.cols = ['科目编码', '科目名称', '方向', '对抵前期初', '对抵前借方', '对抵前贷方', '对抵前期末', '对抵后分档合计', '原账与列示差额', '对抵后列示', '对抵/重分类调整', '独立控制数', '控制差']
          out.colKeys = ['code', 'name', 'dir', 'opening', 'dr', 'cr', 'closing', 'bands', 'diff', 'postClosing', 'adjust', 'control', 'controlGap']
          out.totals = { opening: '861200.0000', dr: '753840.0000', cr: '333600.0000', closing: '1948640.0000', bands: '1948640.0000', diff: '0.00', postClosing: '1948640.0000', adjust: '0', control: '1948640.0000', controlGap: '0.00' }
          return out
        }
        case 'reviews':
          if (s.reviewsError) throw Error(s.reviewsError)
          return {
            view: 'reviews', pending: s.pending, records: s.records,
            pendingCount: s.otherPeriodPending ?? s.pending.length, pendingAmount: '86000', total: s.records.length,
            ...(s.staleResult
              ? {
                  staleResult: true,
                  staleMessage:
                    s.staleMessage ||
                    '旧账龄计算结果已失效，需重新计算：账龄结果与当前导入历史不符',
                }
              : {}),
          }
        case 'opening': {
          if (s.realOpening && window.realFx) return window.realFx.opening07
          if (s.openingView) return s.openingView
          return openingData()
        }
      }
      throw Error('未知账龄视图 ' + a.view)
    case 'agingCalculate': {
      if (s.calculating) throw Error('已有计算在进行')
      s.calculating = true
      await delay(500)
      s.calculating = false
      if (s.cancelRequested) {
        s.cancelRequested = false
        throw Error('已取消计算')
      }
      s.calculated = true
      s.resultId = 'r' + ++s.seq
      s.completedAt = '2027-01-01 12:34:56'
      if (a.cutoffDate) s.cutoff = a.cutoffDate
      if (a.startDate) s.startDate = a.startDate
      if (a.limitsDays) s.limits = a.limitsDays
      if (a.includeBills != null) s.bills = a.includeBills
      if (a.subjectScope != null) s.scope = a.subjectScope
      s.segments = null
      emitToFrontend('aging-changed', { path: book().path, reason: 'calculate' })
      return { saved: true, resultId: s.resultId, startDate: s.startDate, cutoffDate: s.cutoff, cutoffDates: [s.cutoff] }
    }
    case 'stop_job':
      s.cancelRequested = true
      return
    case 'agingSettings': {
      if (a.save === false) return { validated: true }
      if (s.settingsError) throw Error(s.settingsError)
      if (a.limitsDays) s.limits = a.limitsDays
      if (a.includeBills != null) s.bills = a.includeBills
      if (a.startDate) s.startDate = a.startDate
      if (a.cutoffDate) s.cutoff = a.cutoffDate
      if (a.subjectScope != null) s.scope = a.subjectScope
      if (a.opening) {
        // 模拟后端整表/合并写入：这次提交的明确分配更新/恢复默认；未提及的旧分配保留。
        const prev = Array.isArray(s.openingRows) ? s.openingRows : []
        const submitted = Array.isArray(a.opening) ? a.opening : []
        const isExplicit = (r) => {
          const allZero = Array.isArray(r.bands) && r.bands.every((v) => Number(v) === 0)
          if (allZero || r.restore) return false
          return !!(r.explicit || r.touched || r.source === '手工' || r.source === '期初导入' || r.source === '导入')
        }
        const next = prev.filter((p) => !submitted.some((x) => x.code === p.code && x.party === p.party && x.dir === p.dir))
        for (const r of submitted) if (isExplicit(r)) next.push(r)
        s.openingRows = next
      }
      const was = s.calculated
      const changed = was
      if (changed) {
        s.calculated = false
        s.resultId = null
        s.rev += 1
        emitToFrontend('aging-changed', { path: book().path, reason: 'settings' })
      }
      return { saved: true, cleared: was, revision: s.rev }
    }
    case 'agingReview': {
      const kindOf = (id) => id.startsWith('票据:') ? '票据确认' : id.startsWith('暂估') ? '暂估冲回' : '转户确认'
      const validDecisions = ['承接原款', '按新款计龄', '排除', '退回待核实']
      if (!a.id) throw Error('核实记录缺少事项编号')
      if (!validDecisions.includes(a.decision)) throw Error('核实决定无效')
      if ((a.decision !== '退回待核实') && !String(a.basis || '').trim()) throw Error('登记判断须填写依据；退回待核实可留空')
      if (s.reviewError) throw Error(s.reviewError)
      const i = s.pending.findIndex((x) => x.id === a.id)
      const item = i >= 0 ? s.pending[i] : s.records.find((x) => x.id === a.id)
      if (!item) throw Error('待核实事项不存在或已处理')
      const kind = kindOf(a.id)
      if (kind === '票据确认' && a.decision === '排除') throw Error('票据确认事项只能选择承接原款、按新款计龄或退回待核实')
      if (kind === '暂估冲回' && a.decision !== '退回待核实') throw Error('暂估缺口只能退回待核实')
      const originalShare = String(item.share ?? item.originalAmount ?? item.amount ?? '')
      const max = Number(item.share ?? item.originalAmount ?? item.amount)
      const amt = String(a.amount ?? item.amount ?? '').trim()
      if (!/^\\d+(\\.\\d{1,4})?$/.test(amt)) throw Error('核实金额须为非负数字')
      if (Number(amt) > max) throw Error('核实金额超过可承接份额 ' + String(item.share ?? item.originalAmount ?? item.amount))
      if (a.decision !== '退回待核实' && Number(amt) <= 0) throw Error('核实金额须大于零')
      const old = s.records.findIndex((x) => x.id === a.id)
      const oldRec = old >= 0 ? s.records[old] : null
      if (i >= 0) s.pending.splice(i, 1)
      const rec = {
        id: item.id, time: '2027-01-01 12:00:00',
        object: item.to || item.object || item.from || '',
        from: item.from || '', to: item.to || '',
        code: item.code, codeName: item.codeName,
        amount: amt,
        originalAmount: oldRec?.originalAmount ?? oldRec?.share ?? originalShare,
        share: oldRec?.originalAmount ?? oldRec?.share ?? originalShare,
        date: item.date || '', voucherTo: item.voucherTo || '', voucherToKey: item.voucherToKey || '',
        originalDate: item.originalDate || '', originalVoucher: item.originalVoucher || '',
        originalKey: item.originalKey || '',
        decision: a.decision, basis: a.basis || '',
        prior: oldRec
          ? oldRec.decision + '｜' + (oldRec.basis || '')
          : (item.prior || undefined),
        batch: a.batch || '', reversal: a.reversal || '', orderBasis: a.orderBasis || '',
        originDirection: a.originDirection || '',
        status: a.decision === '退回待核实' ? '需重新核实' : (oldRec ? '已改判' : '有效'),
        needsReverify: a.decision === '退回待核实',
      }
      if (old >= 0) s.records[old] = rec
      else s.records.unshift(rec)
      const was = s.calculated
      if (was) {
        s.calculated = false
        s.resultId = null
        s.rev += 1
        emitToFrontend('aging-changed', { path: book().path, reason: 'review' })
      }
      return { ok: true, saved: true, cleared: was, revision: s.rev }
    }
    case 'agingTemplate':
      return { path: 'C:\\\\示例\\\\账龄期初示例.xlsx' }
    case 'agingImport': {
      if (s.importError) throw Error(s.importError)
      const count = s.limits.length ? s.limits.length + 1 : 1
      const rows = LINES.map((l, i) => {
        const bands = Array(count).fill('0')
        bands[i % count === 0 && count > 1 ? 1 : 0] = l.closing
        return {
          code: l.code, name: SUBJECTS.find((x) => x.code === l.code).name, party: l.name,
          partyKey: '2025:客户:' + l.name, dir: l.dir, balance: l.closing, bands,
          source: '期初导入', file: '期初表.xlsx', sheet: '2023-01-01', row: i + 2,
          extra: false, confirmed: true, basis: '与日初分户余额核平',
        }
      })
      if (s.importDecomposed) {
        const l = LINES[0]
        rows.push({
          code: '1122', name: '应收账款', party: '西岭贸易有限公司', partyKey: '2025:客户:西岭贸易',
          dir: '借', balance: '50000.0000', bands: ['50000.0000', ...Array(count - 1).fill('0.0000')],
          source: '期初导入', file: '期初表.xlsx', sheet: '2023-01-01', row: 99,
          extra: true, confirmed: true, basis: '期初分解：显式身份 2025:客户:西岭贸易；依据 期初表.xlsx/2023-01-01 第99行；合计 50000.0000 与控制数核平',
        })
      }
      if (a.apply) {
        const was = s.calculated
        s.openingRows = rows
        if (was) {
          s.calculated = false
          s.resultId = null
          emitToFrontend('aging-changed', { path: book().path, reason: 'import' })
        }
        return { ok: true }
      }
      s.importPreview = { file: '期初表.xlsx', sheet: '2023-01-01', issues: [], decomposed: s.importDecomposed ? 1 : 0, rows }
      return s.importPreview
    }
    case 'agingExport':
      if (!s.calculated) throw Error('尚未计算账龄')
      return { path: 'C:\\\\示例\\\\账龄分析工作簿.xlsx', count: 9 }
  }
  throw Error('未知操作 op=' + op + ' cmd=' + cmd + ' a=' + JSON.stringify(a).slice(0, 120) + ' args=' + JSON.stringify(args))
}
window.handleInvoke = handleInvoke
// 响应计算完成后扣住不返回，用于制造迟到的旧状态/旧子行响应。
window.afterGates = {}
window.holdAfter = (kind, match) => {
  let resolve
  const p = new Promise((r) => (resolve = r))
  window.afterGates[kind] = { p, resolve, used: false, match: typeof match === 'function' ? match : null }
}
window.releaseAfter = (kind) => {
  const g = window.afterGates && window.afterGates[kind]
  if (g) {
    delete window.afterGates[kind]
    g.resolve()
  }
}
window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
  unregisterListener: (event, eventId) => {
    const l = window.listeners[event]
    if (l && l.eventId === eventId) delete window.listeners[event]
  },
  registerListener: () => {},
}
window.__TAURI_INTERNALS__ = {
  transformCallback: (cb, once) => {
    const id = ++callbackId
    callbacks.set(id, once ? (e) => { callbacks.delete(id); cb(e) } : cb)
    return id
  },
  invoke: async (cmd, args) => {
    const res = await window.handleInvoke(cmd, args)
    const opName = args?.op ?? cmd
    const kind = opName === 'aging' ? 'aging:' + (args?.a?.view ?? '') : opName
    const g = window.afterGates && window.afterGates[kind]
    if (g && !g.used && (!g.match || g.match(args))) {
      g.used = true
      await g.p
    }
    return res
  },
}
window.home()
`,
  },
  jsx: 'automatic',
  bundle: true,
  write: false,
  outfile: 'aging.test.js',
})

const jsOutput = bundle.outputFiles.find((f) => f.path.endsWith('.js'))
const cssOutput = bundle.outputFiles.find((f) => f.path.endsWith('.css'))
if (!jsOutput) throw new Error('esbuild 未产出脚本文件')
if (!cssOutput || !cssOutput.text.includes('.shell.real') || !cssOutput.text.includes('.age'))
  throw new Error('esbuild 未按实际入口产出完整样式（style.css / workspace.css / stage.css / 账龄分析.css）')
const appCss = cssOutput.text
const appJs = jsOutput.text
const pageHtml =
  '<!doctype html><html lang="zh-CN"><head><meta charset="UTF-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>超级小账套</title></head><body><div id="root"></div></body></html>'
if (process.env.AGING_BUNDLE_DUMP) (await import('node:fs')).writeFileSync(process.env.AGING_BUNDLE_DUMP, appJs)

const fs = await import('node:fs')
const cache = process.env.LOCALAPPDATA + '/ms-playwright'
const chromeCandidates = [
  process.env.AGING_CHROMIUM,
  chromium.executablePath(),
  ...(fs.existsSync(cache) ? fs.readdirSync(cache)
    .filter(name => name.startsWith('chromium_headless_shell-'))
    .map(name => cache + '/' + name + '/chrome-headless-shell-win64/chrome-headless-shell.exe') : []),
].filter(Boolean)
const chromePath = chromeCandidates.find((x) => fs.existsSync(x))
if (!chromePath) throw new Error('未找到可用的无头浏览器：' + chromeCandidates.join('；'))
const browser = await chromium.launch({ executablePath: chromePath, headless: true })
const errors = []
try {
  const page = await browser.newPage()
  page.setDefaultTimeout(8000)
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()))
  page.on('pageerror', (e) => {
    errors.push(String(e))
    console.log('页面异常', e.stack || String(e))
  })
  page.on('request', (r) => {
    const u = new URL(r.url())
    if (!['tauri.localhost', 'ipc.localhost', '', 'aging.test'].includes(u.hostname) && u.protocol !== 'data:')
      errors.push(u.href)
  })
  await page.route('https://aging.test/', (route) =>
    route.fulfill({ contentType: 'text/html', body: pageHtml }),
  )
  await page.goto('https://aging.test/')
  await page.addStyleTag({ content: appCss })
  await page.addScriptTag({ content: appJs })

  const nav = (name) => page.locator('nav').getByRole('button', { name, exact: true })
  const tab = (title) => page.locator('.book-tabs [role="tab"]', { hasText: title })
  const calls = () => page.evaluate(() => window.calls.map((c) => c.op))
  const agingCalls = () =>
    page.evaluate(() =>
      window.calls.filter((c) => /^aging/.test(c.op)).map((c) => ({ op: c.op, a: c.a })),
    )
  const resetCalls = () => page.evaluate(() => (window.calls = []))

  await page.getByRole('button', { name: '账套菜单' }).waitFor()
  await page.locator('.grid, .empty-book, .welcome').first().waitFor()
  await page
    .waitForFunction(
      () => !!document.querySelector('nav .group'),
      undefined,
      { timeout: 15000 },
    )
    .catch(async () => {
      console.log(
        '启动诊断',
        await page.evaluate(() => ({
          body: document.body.innerText.slice(0, 400),
          calls: window.calls.map((c) => c.op),
        })),
      )
      throw Error('侧栏未渲染')
    })
  console.log(
    '启动状态',
    await page.evaluate(() => ({
      ops: window.calls.map((c) => c.op).slice(0, 20),
      nav: document.querySelector('nav')?.innerText.slice(0, 200),
    })),
  )
  // 未打开任何账龄视图前，不应注册账龄事件或旧的全局改账事件，也不应查询 info。
  const startupListeners = await page.evaluate(() => Object.keys(window.listeners))
  assert(
    !startupListeners.some((e) =>
      ['aging-changed', 'aging-warning', 'ledger-revision'].includes(e),
    ),
    '未打开账龄视图前不应订阅账龄或全局改账事件：' + startupListeners.join(','),
  )
  assert.equal(
    await page.evaluate(() => window.calls.filter((c) => c.op === 'info').length),
    0,
    '启动阶段不应发起 info 查询',
  )

  // 侧栏：账龄入口在财务分析内，核实记录在异常与体检组。
  await nav('财务分析').click()
  const metrics = nav('账龄分析')
  await metrics.waitFor()
  const names = await page
    .locator('nav')
    .locator('button', { hasText: /分析$/ })
    .allInnerTexts()
  assert.ok(
    names.indexOf('往来及集中度分析') < names.indexOf('账龄分析') &&
      names.indexOf('账龄分析') < names.indexOf('趋势及异常波动分析'),
    '账龄分析应位于往来及集中度分析与趋势及异常波动分析之间',
  )
  const group = page.locator('nav .group', { hasText: '异常与体检' })
  await group.waitFor()
  const groupNames = await page.locator('nav').evaluate(() => {
    const seq = []
    for (const el of document.querySelector('nav').children) {
      const text = el.textContent.trim()
      if (el.classList.contains('group')) seq.push(['g', text])
      else if (el.tagName === 'BUTTON') seq.push(['b', text])
    }
    const start = seq.findIndex(([k, t]) => k === 'g' && t === '异常与体检')
    const end = seq.findIndex(([k, t]) => k === 'b' && t === '显示偏好')
    return seq.slice(start, end).map(([, t]) => t)
  })
  assert.deepEqual(
    groupNames,
    [
      '异常与体检',
      '往来重分类',
      '勾稽体检',
      '账龄核实记录',
      '已勾选清单',
      '映射与规则中心',
    ],
    '异常与体检分组应为往来重分类、勾稽体检、账龄核实记录、已勾选清单、映射与规则中心',
  )
  // 保持财务分析展开，直接进入账龄分析
  step('侧栏：财务分析含账龄分析，异常与体检分组含核实记录且映射中心为末项')

  // 首次进入：尚未计算，主表不填零，导出不可用，不启动计算。
  await nav('账龄分析').click()
  await tab('账龄分析').click()
  await page.getByText('尚未计算账龄').waitFor()
  assert(await page.getByText('尚未计算账龄').first().isVisible())
  const exportBtn = page.getByRole('button', { name: '导出 XLSX' })
  assert.equal(await exportBtn.isDisabled(), true, '未计算时导出应不可用')
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'aging' && c.a.view === 'status'),
  )
  assert(
    !(await calls()).includes('agingCalculate'),
    '打开页面不应启动计算',
  )
  step('首次进入显示尚未计算，导出禁用且未启动计算')

  // 打开账龄视图后才订阅两个账龄专用事件；不再订阅旧的全局 ledger-revision。
  await page.waitForFunction(
    () => !!window.listeners['aging-changed'] && !!window.listeners['aging-warning'],
  )
  const agingListeners = await page.evaluate(() => Object.keys(window.listeners))
  assert(
    agingListeners.includes('aging-changed') &&
      agingListeners.includes('aging-warning') &&
      !agingListeners.includes('ledger-revision'),
    '打开账龄视图后应只订阅账龄专用事件：' + agingListeners.join(','),
  )
  const listenCalls = await page.evaluate(() => window.listenCalls)
  assert(
    !listenCalls.includes('ledger-revision'),
    '不应再注册全局 ledger-revision 事件：' + listenCalls.join(','),
  )

  // 核实记录页始终可进入。
  await nav('账龄核实记录').click()
  await tab('账龄核实记录').click()
  await page.getByText('东润商贸有限公司').waitFor()
  await page.locator('main.front').getByRole('button', { name: '返回查账' }).click()
  await tab('账龄分析').click()
  step('账龄核实记录在未计算时也可进入')

  // 取消计算：不产生结果。
  await page.getByRole('button', { name: '计算账龄', exact: true }).first().click()
  await page.getByRole('button', { name: '取消计算' }).waitFor()
  await page.getByRole('button', { name: '取消计算' }).click()
  await page.getByText('已取消计算').waitFor()
  assert.equal(await page.getByText('尚未计算账龄').first().isVisible(), true)
  const calc = (await agingCalls()).find((c) => c.op === 'agingCalculate')
  assert.equal(calc.a.jobId.length > 0, true, '计算应携带页签作业号')
  assert.match(calc.a.jobId, /^aging:calc:/, '计算任务应使用账龄独立作业标识')
  const stopCall = await page.evaluate(() =>
    window.calls.filter((c) => c.op === 'stop_job').at(-1),
  )
  assert.equal(stopCall?.a?.jobId, calc.a.jobId, '取消应复用原 stop_job 命令且只指向本账龄任务')
  assert.equal(calc.a.cutoffDate, '2026-12-31')
  assert.deepEqual(calc.a.limitsDays, [365, 730, 1095, 1460, 1825])
  assert(
    !(await calls()).includes('agingExport'),
    '取消后不应导出',
  )
  step('计算可取消，取消后仍为尚未计算且请求参数符合约定')

  // 正式计算：进度、完成时间、汇总与主表。
  await page.getByRole('button', { name: '计算账龄', exact: true }).first().click()
  await page.getByText(/已保存|完成/).first().waitFor()
  await page.getByText('华东机电有限公司').first().waitFor()
  const band = await page.locator('.age .band').first().innerText()
  assert(band.includes('借方'), '汇总条应分借贷列示余额：' + band)
  assert(band.includes('1,546,640'), '汇总条应含借方余额合计：' + band)
  assert(band.includes('402,000'), '汇总条应含贷方余额合计：' + band)
  assert(band.includes('5 户'), '同一真实单位借贷两行只计 1 户：' + band)
  const sortedNames = await page.evaluate(() =>
    [...document.querySelectorAll('.age table tbody tr')].map(
      (tr) => tr.querySelector('button.name')?.textContent ?? '',
    ),
  )
  assert.deepEqual(
    sortedNames,
    [
      '华东机电有限公司（借）', '江城建设集团有限公司（借）', '新源电气有限公司（贷）',
      '南湖商贸有限公司（借）', '南湖商贸有限公司（贷）', '海川机械制造有限公司（借）',
    ],
    '默认按期末余额降序，同一对象的借贷分行相邻：' + JSON.stringify(sortedNames),
  )
  const amounts = await page
    .locator('.age table tbody td.num')
    .allInnerTexts()
  assert(amounts.some((t) => t.includes('628,400')), '主表应按期末余额降序展示')
  assert(await exportBtn.isEnabled(), '计算完成且无待核实时导出应可用')
  step('计算完成显示结果、借贷分列汇总（同对象只计一户、默认按期末余额降序）与完成状态')

  // 展开：单位加号显示科目行，可同时展开多组，减号收起。
  const expand = (name) => page.getByRole('button', { name: '展开 ' + name })
  await expand('华东机电有限公司').click()
  await page.getByText('应收账款').first().waitFor()
  await expand('江城建设集团有限公司').click()
  assert.equal(await expand('华东机电有限公司').innerText(), '−')
  await expand('华东机电有限公司').click() // 收起本组
  assert.equal(await expand('华东机电有限公司').innerText(), '＋')
  assert.equal(await expand('江城建设集团有限公司').innerText(), '−', '收起一组不影响另一组')
  await expand('华东机电有限公司').click()
  step('单位加号展开科目行，多组可同时展开，减号只收起本组')

  // 科目范围与搜索。
  await page.locator('.ss[data-label="科目范围"] select').selectOption({ label: '1122　应收账款' })
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'aging' && c.a.view === 'parties' && c.a.code === '1122'),
  )
  assert(
    (await page.locator('.age table tbody').innerText()).includes('南湖商贸'),
    '单科目下仍应列出该科目余额的单位',
  )
  await page.getByLabel('搜索往来单位').fill('江城')
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'aging' && c.a.view === 'parties' && c.a.search === '江城'),
  )
  await page.waitForFunction(() => {
    const t = document.querySelector('.age table tbody')
    return t && t.innerText.includes('江城建设') && !t.innerText.includes('华东机电')
  })
  const filtered = await page.locator('.age .band').first().innerText()
  assert(filtered.includes('筛选'), '搜索后汇总条应为筛选合计：' + filtered)
  await page.getByLabel('搜索往来单位').fill('')
  await page.locator('.ss[data-label="科目范围"] select').selectOption({ label: '所有科目' })
  await page.waitForFunction(() => {
    const t = document.querySelector('.age table tbody')
    return t && t.innerText.includes('华东机电')
  })
  step('单科目范围与单位搜索按父级过滤并切换筛选合计')

  // 双击名称打开余额来源页签；再查另一笔更新同一页签。
  await page.getByText('华东机电有限公司').first().dblclick()
  await tab('余额来源').waitFor()
  const sourceTab = page.locator('.book-tabs [role="tab"][aria-selected="true"]')
  assert.equal(await sourceTab.innerText(), '余额来源')
  await page.getByRole('button', { name: '返回账龄分析' }).waitFor()
  const sourceText = await page.locator('main.front section.stage:visible').innerText()
  assert(sourceText.includes('华东机电有限公司'), '来源页首应显示对象')
  assert(sourceText.includes('628,400'), '来源页首应显示金额')
  assert(sourceText.includes('2023-01-01'), '来源页首应显示起算日')
  assert(sourceText.includes('记-'), '来源明细应显示凭证号')
  assert(sourceText.includes('实际账龄可能更长'), '期初带入应提示实际账龄可能更长')
  step('双击单位名称打开独立余额来源页签')

  // 双击档位金额只查该档；再查另一笔更新同一页签，不新开。
  await tab('账龄分析').click()
  await page.locator('.age table tbody tr', { hasText: '华东机电' }).locator('td.num').nth(2).dblclick()
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'aging' && c.a.view === 'sources' && c.a.band === 1),
  )
  const tabs = await page.locator('.book-tabs [role="tab"]').allInnerTexts()
  assert.equal(tabs.filter((t) => t === '余额来源').length, 1, '再次查来源应更新同一页签')
  await page.waitForFunction(() =>
    document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent === '余额来源',
  )
  await page
    .locator('main.front section.stage:visible')
    .getByText('201,400.00')
    .first()
    .waitFor()
  step('双击档位金额只查该档并复用来源页签')

  // 来源页点凭证号联查原凭证。
  await page.getByRole('button', { name: /^记-/ }).first().click()
  await tab('记-301').waitFor()
  assert.equal(
    await page.locator('.book-tabs [role="tab"][aria-selected="true"]').innerText(),
    '记-301',
    '点凭证号应打开并选中原凭证页签',
  )
  await page.waitForFunction(() =>
    window.calls.some(
      (c) => c.op === 'query' && c.a.q?.page === '凭证' && c.a.q?.voucher?.includes('记'),
    ),
  )
  await page.locator('.book-tabs .chosen button[aria-label^="关闭"]').click()
  await page.waitForFunction(
    () => ![...document.querySelectorAll('.book-tabs [role="tab"]')].some((t) => t.textContent === '记-301'),
  )
  step('来源页凭证号联查打开凭证查阅页签')

  // 来源页按 Esc 返回账龄分析。
  const current = page.locator('.book-tabs [role="tab"][aria-selected="true"]')
  if ((await current.innerText()) !== '余额来源') await tab('余额来源').click()
  await page.keyboard.press('Escape')
  await page.waitForFunction(
    () =>
      document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent ===
      '账龄分析',
  )
  step('余额来源页按 Esc 返回账龄分析')

  // 按科目汇总：科目加号展开单位；双击父行金额查该科目全部单位来源。
  await page.getByRole('button', { name: '按科目汇总' }).click()
  await page.getByRole('button', { name: '展开 应收账款' }).waitFor()
  await page.getByRole('button', { name: '展开 应收账款' }).click()
  await page.getByText('海川机械制造有限公司').first().waitFor()
  await page
    .locator('.age table tbody tr', { hasText: '应收账款' })
    .first()
    .locator('td.num')
    .first()
    .dblclick()
  await page.waitForFunction(() =>
    window.calls.some(
      (c) => c.op === 'aging' && c.a.view === 'sources' && c.a.code === '1122' && c.a.party == null,
    ),
  )
  await page.getByRole('button', { name: '返回账龄分析' }).click()
  await page.waitForFunction(
    () =>
      document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent ===
      '账龄分析',
  )
  step('按科目汇总展开单位，双击科目金额查该科目全部单位来源')

  // 原账核对：差额为零，借贷分列。
  await page.getByRole('button', { name: '原账核对' }).click()
  await page.getByText('0.00').first().waitFor()
  const checkText = await page.locator('.age table').innerText()
  assert(checkText.includes('753,840') && checkText.includes('333,600'), '核对表应借贷分列发生额')
  step('原账核对视图借贷分列且差额为零')

  // 计算规则抽屉：分档可变，未确认不生效，保存清空结果。
  await page.getByRole('button', { name: '按单位明细' }).click()
  await page.getByRole('button', { name: '计算规则' }).click()
  const drawer = page.locator('dialog[aria-label="计算规则"]')
  await drawer.waitFor()
  const bandInput = drawer.getByLabel('第2档上限')
  await bandInput.fill('800')
  await drawer.getByRole('button', { name: '增加档位' }).click()
  assert.equal(await drawer.getByLabel('第6档上限').count(), 1, '增加档位后应有6个上限')
  assert.equal(await drawer.getByLabel('第7档上限').count(), 0, '增加一档不应多出第7档')
  await drawer.getByRole('button', { name: '恢复默认' }).click()
  assert.equal(await drawer.getByLabel('第6档上限').count(), 0, '恢复默认应回到5个上限')
  assert.equal(await drawer.getByLabel('第5档上限').count(), 1)
  assert.equal(await drawer.getByLabel('第7档上限').count(), 0)
  assert(
    (await drawer.innerText()).includes('清空当前账龄结果'),
    '规则抽屉应提示保存将清空结果',
  )
  await drawer.getByRole('button', { name: '取消' }).click()
  await page.waitForFunction(() => window.state.limits.join() === '365,730,1095,1460,1825')
  await page.getByText('华东机电有限公司').first().waitFor()
  assert.equal(await page.getByText('尚未计算账龄').count(), 0, '取消不应清空结果')
  await page.getByRole('button', { name: '计算规则' }).click()
  await drawer.getByLabel('第2档上限').fill('700')
  await drawer.getByRole('button', { name: '保存' }).click()
  await page.getByText('尚未计算账龄').waitFor()
  assert.deepEqual(
    (await agingCalls()).filter((c) => c.op === 'agingSettings').at(-1).a.limitsDays,
    [365, 700, 1095, 1460, 1825],
    '保存应提交新分档',
  )
  const sourceTabsAfter = await page.locator('.book-tabs [role="tab"]').allInnerTexts()
  assert(!sourceTabsAfter.includes('余额来源'), '结果清空后应关闭余额来源页签')
  step('计算规则抽屉分档可变、取消不生效、保存清空结果并关闭来源页签')

  // 重新计算，测试期初账龄设置。
  await page.getByRole('button', { name: '计算账龄', exact: true }).first().click()
  await page.getByText('华东机电有限公司').first().waitFor()
  await page.getByRole('button', { name: '期初账龄设置' }).click()
  const settings = page.locator('dialog[aria-label="期初账龄设置"]')
  await settings.waitFor()
  assert(
    (await settings.innerText()).includes('华东机电有限公司'),
    '期初设置应带出已知期初分户',
  )
  await settings.getByRole('button', { name: '下载 Excel 示例' }).click()
  await page.waitForFunction(() => window.calls.some((c) => c.op === 'agingTemplate'))
  await settings.getByRole('button', { name: '导入期初表' }).click()
  await page.waitForFunction(() => window.calls.some((c) => c.op === 'agingImport'))
  await page.waitForFunction(() =>
    (document.querySelector('dialog[aria-label="期初账龄设置"]')?.innerText ?? '').includes('期初表.xlsx'),
  )
  await settings.getByRole('button', { name: '保存设置' }).click()
  await page.getByText('尚未计算账龄').waitFor()
  const saved = (await agingCalls()).filter((c) => c.op === 'agingSettings').at(-1)
  assert.equal(Array.isArray(saved.a.opening), true, '保存应提交期初分档行')
  step('期初账龄设置宽表弹窗：带出分户、示例、导入预览并保存清空结果')

  // 再次计算后处理待核实转户。
  await page.getByRole('button', { name: '计算账龄', exact: true }).first().click()
  await page.getByText('华东机电有限公司').first().waitFor()
  const reviewBtn = page.getByRole('button', { name: /待核实/ })
  await reviewBtn.click()
  const reviewDrawer = page.locator('dialog[aria-label="核对转户"]')
  await reviewDrawer.waitFor()
  const reviewText = await reviewDrawer.innerText()
  assert(reviewText.includes('东润商贸有限公司') && reviewText.includes('南湖商贸有限公司'), '应显示转出转入双方')
  assert(reviewText.includes('86000') || reviewText.includes('86,000'), '应显示影响金额')
  assert(reviewText.includes('记-102') || reviewText.includes('转-026'), '应显示双方凭证')
  await reviewDrawer.getByText('承接原款').click()
  await reviewDrawer.getByLabel('依据').fill('双方凭证与询证回函一致')
  await reviewDrawer.getByRole('button', { name: '保存判断' }).click()
  await page.waitForTimeout(600)
  await page.getByText('尚未计算账龄').waitFor()
  const review = (await agingCalls()).find((c) => c.op === 'agingReview')
  assert.equal(review.a.decision, '承接原款')
  assert.equal(review.a.basis, '双方凭证与询证回函一致')
  step('核对转户抽屉保存承接判断并清空结果')

  // 核实记录页可见改判入口与历史。
  await nav('账龄核实记录').click()
  await tab('账龄核实记录').click()
  await page.getByText('承接原款').first().waitFor()
  step('核实记录页保存并显示人工判断')

  // 导出。
  await tab('账龄分析').click()
  await page.getByRole('button', { name: '计算账龄', exact: true }).first().click()
  await page.getByText('华东机电有限公司').first().waitFor()
  await resetCalls()
  await exportBtn.click()
  await page.getByText(/已导出/).waitFor()
  const exported = (await agingCalls()).at(-1)
  assert.equal(exported.op, 'agingExport')
  assert.match(exported.a.jobId, /^aging:export:/, '导出任务应使用账龄独立作业标识')
  step('导出 XLSX 从当前有效结果发起')

  // 财务分析下拉跨入账龄，旧分析页保持不变。
  const financeGroup = nav('财务分析')
  if ((await financeGroup.getAttribute('aria-expanded')) !== 'true') await financeGroup.click()
  await nav('往来及集中度分析').click()
  await tab('往来及集中度分析').click()
  const category = page.locator('main.front').locator('.ss[data-label="分析类别"] select')
  await category.waitFor()
  const options = await category.locator('option').allInnerTexts()
  assert.equal(options.length, 11, '分析类别应含原十类加账龄')
  assert.equal(
    options.indexOf('账龄分析'),
    options.indexOf('往来及集中度分析') + 1,
    '账龄应紧跟往来及集中度分析',
  )
  await resetCalls()
  await category.selectOption('账龄分析')
  await page.waitForFunction(
    () =>
      document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent ===
      '账龄分析',
  )
  assert((await tab('往来及集中度分析').count()) === 1, '原分析页签应保留')
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'aging' && c.a.view === 'status'),
  )
  // 账龄页下拉切回旧分析，账龄页签保留。
  const agingCategory = page.locator('main.front').locator('.ss[data-label="分析类别"] select')
  await agingCategory.selectOption('杜邦分析')
  await page.waitForFunction(
    () =>
      document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent ===
      '杜邦分析',
  )
  assert((await tab('账龄分析').count()) === 1, '账龄页签应保留')
  step('分析类别下拉与账龄页互相跨入且保留出发页签')

  // 更改截止日生效后清空结果。
  await tab('账龄分析').click()
  await page.locator('main.front').getByText('华东机电有限公司').first().waitFor()
  await page.locator('main.front').getByLabel('截止日').fill('2026-11-30')
  await page.locator('main.front').getByText('尚未计算账龄').waitFor()
  const dates = (await agingCalls()).filter((c) => c.op === 'agingSettings').at(-1).a
  assert.equal(dates.cutoffDate, '2026-11-30', '确认新日期应保存生效条件')
  step('确认更改截止日后清空结果提示重算')

  // 仅三个账龄页面免刷新：估算开关变化时账龄页保留本地状态，非账龄页按原逻辑重挂载。
  await page.locator('main.front').getByRole('button', { name: '计算账龄', exact: true }).first().click()
  await page.locator('main.front').getByText('华东机电有限公司').first().waitFor()
  await nav('对方科目分析').click()
  await tab('对方科目分析').click()
  const levelSelect = page.locator('main.front').getByLabel('对方科目级次')
  await levelSelect.waitFor()
  await levelSelect.selectOption('99')
  assert.equal(await levelSelect.inputValue(), '99')
  await tab('账龄分析').click()
  const agingSearch = page.locator('main.front').getByLabel('搜索往来单位')
  await agingSearch.waitFor()
  await agingSearch.fill('华东')
  await page.getByRole('button', { name: '账套操作' }).click()
  await page.getByRole('button', { name: '单位与辅助维度' }).click()
  const settingsForm = page.locator('form.account-settings')
  await settingsForm.waitFor()
  const estimateBox = settingsForm.getByRole('checkbox', { name: '无余额表时按期初为0推算' })
  assert.equal(await estimateBox.isChecked(), false)
  await estimateBox.check()
  await settingsForm.getByRole('button', { name: '保存' }).click()
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'config' && c.a.estimate === true),
  )
  await settingsForm.waitFor({ state: 'detached' })
  assert.equal(
    await page.locator('main.front').getByLabel('搜索往来单位').inputValue(),
    '华东',
    '估算变化不应重挂载账龄分析页，筛选状态应保留',
  )
  await tab('对方科目分析').click()
  assert.equal(
    await page.locator('main.front').getByLabel('对方科目级次').inputValue(),
    '1',
    '估算变化时非账龄页应恢复按估算重挂载的原逻辑',
  )
  step('仅三个账龄页面免刷新，其他页面恢复按估算重挂载原逻辑')

  // 设置保存成功但账龄清理异常时，原界面应展示独立警告且不使保存失败。
  await page.evaluate(() => {
    window.state.configWarning =
      '设置已保存，但账龄旧结果清理异常，旧结果已不可读，请稍后重新计算：模拟清理失败'
  })
  await page.getByRole('button', { name: '账套操作' }).click()
  await page.getByRole('button', { name: '单位与辅助维度' }).click()
  const warnForm = page.locator('form.account-settings')
  await warnForm.waitFor()
  await warnForm.getByRole('button', { name: '保存' }).click()
  await warnForm.waitFor({ state: 'detached' })
  await page.getByText('设置已保存，但账龄旧结果清理异常').waitFor()
  assert(
    await page.getByText('设置已保存，但账龄旧结果清理异常').first().isVisible(),
    '清理异常告警应在原界面可见',
  )
  await page.getByRole('button', { name: '知道了' }).click()
  await page.evaluate(() => {
    window.state.configWarning = ''
  })
  step('设置保存清理异常时原保存成功并显示独立告警')

  // ---- 复核补充验收：事件按账套路径生效、并排账龄页同步失效、清理告警与残留历史 ----
  const infoCalls = async () => (await calls()).filter((o) => o === 'info').length
  const bookPath = await page.evaluate(() => window.bookPath)
  const emit = (event, payload) =>
    page.evaluate(
      ({ event, payload }) => window.emitToFrontend(event, payload),
      { event, payload },
    )
  const agingTab = () =>
    page.locator('.book-tabs [role="tab"]', { hasText: '账龄分析' })

  // 两个账龄分析页签并排，收到本账套事件后同时失效且不残留旧数字、不触发 info。
  assert.equal(await agingTab().count(), 1, '进入本步前应只有一个账龄分析页签')
  await agingTab().first().click({ button: 'right' })
  await page.getByRole('menu').getByRole('button', { name: '复制页签' }).click()
  await page.keyboard.press('Escape')
  assert.equal(await agingTab().count(), 2, '复制后应有两个账龄分析页签')
  for (let i = 0; i < 2; i++) {
    await agingTab().nth(i).click({ button: 'right' })
    await page.getByRole('menu').getByRole('button', { name: '固定页签' }).click()
    await page.keyboard.press('Escape')
  }
  await agingTab().first().click({ button: 'right' })
  await page.getByRole('menu').getByRole('button', { name: '关闭其他' }).click()
  await page.keyboard.press('Escape')
  assert.deepEqual(
    (await page.locator('.book-tabs [role="tab"]').allInnerTexts()).map((s) =>
      s.replace('◆ ', '').trim(),
    ),
    ['账龄分析', '账龄分析'],
    '并排验收只保留两个已固定的账龄分析页签',
  )
  const splitBtn = page.getByRole('button', { name: '并排对照' })
  await splitBtn.click()
  await page.waitForFunction(() => {
    const list = [...document.querySelectorAll('main:not([hidden]) .age')]
    return (
      list.length === 2 &&
      list.every(
        (el) =>
          el.innerText.includes('华东机电有限公司') &&
          el.innerText.includes('628,400'),
      )
    )
  })
  step('复制并排两个账龄页均显示当前结果')

  // 其他账套路径的通知不刷新本账套。
  await resetCalls()
  await emit('aging-changed', { path: 'C:\\其他\\其他.auditbook', reason: 'settings' })
  await page.waitForTimeout(200)
  assert.equal(
    (await agingCalls()).filter((c) => c.a?.view === 'status').length,
    0,
    '其他账套的 aging-changed 不应触发本账套刷新',
  )

  await page.evaluate(() => {
    window.state.calculated = false
    window.state.resultId = null
  })
  await resetCalls()
  await emit('aging-changed', { path: bookPath, reason: 'settings' })
  await page.waitForFunction(() => {
    const list = [...document.querySelectorAll('main:not([hidden]) .age')]
    return (
      list.length === 2 &&
      list.every(
        (el) =>
          el.innerText.includes('尚未计算账龄') && !el.innerText.includes('628,400'),
      )
    )
  })
  assert(
    (await agingCalls()).some((c) => c.op === 'aging' && c.a.view === 'status'),
    '失效事件应刷新账龄页状态',
  )
  assert.equal(await infoCalls(), 0, '账龄失效不应触发 info 全量刷新')
  assert.equal(
    (await calls()).filter((o) => ['query', 'finance'].includes(o)).length,
    0,
    '账龄失效不应刷新其他页面',
  )
  step('并排账龄页收到本账套失效事件同步清空且不触发 info')

  // 重算发布后并排的另一个账龄页同步显示新结果。
  await resetCalls()
  await page
    .locator('main:not([hidden]) .age')
    .getByRole('button', { name: '计算账龄', exact: true })
    .first()
    .click()
  await page.waitForFunction(() => {
    const list = [...document.querySelectorAll('main:not([hidden]) .age')]
    return (
      list.length === 2 &&
      list.every(
        (el) =>
          el.innerText.includes('华东机电有限公司') &&
          el.innerText.includes('628,400'),
      )
    )
  })
  assert.equal(await infoCalls(), 0, '重算发布后同步并排页不应触发 info')
  step('并排两个账龄页在重算发布后均同步显示新结果')

  // 余额来源页与账龄页并排时，失效事件使旧来源数字消失并关闭来源页签。
  await page.locator('main.front .age').getByText('华东机电有限公司').first().dblclick()
  await tab('余额来源').waitFor()
  await page.getByRole('button', { name: '返回账龄分析' }).waitFor()
  await page.locator('main.front').getByText('628,400').first().waitFor()
  await splitBtn.click() // 先关闭旧的并排对象
  await page.waitForFunction(
    () =>
      document.querySelector('.topbar button[aria-pressed]')?.getAttribute('aria-pressed') ===
      'false',
  )
  await splitBtn.click() // 再与来源所属的账龄页并排
  await page.waitForFunction(() => {
    const list = [...document.querySelectorAll('main:not([hidden])')]
    return (
      list.length === 2 &&
      list.some(
        (m) => m.innerText.includes('余额来源') && m.innerText.includes('628,400'),
      ) &&
      list.some((m) => m.querySelector('.age') && m.innerText.includes('628,400'))
    )
  })
  await page.evaluate(() => {
    window.state.calculated = false
    window.state.resultId = null
  })
  await resetCalls()
  await emit('aging-changed', { path: bookPath, reason: 'settings' })
  await page.waitForFunction(() => {
    if (
      [...document.querySelectorAll('.book-tabs [role="tab"]')].some((t) =>
        t.textContent.includes('余额来源'),
      )
    )
      return false
    const list = [...document.querySelectorAll('main:not([hidden]) .age')]
    return (
      list.length >= 1 &&
      list.every(
        (el) => el.innerText.includes('尚未计算账龄') && !el.innerText.includes('628,400'),
      )
    )
  })
  assert.equal(await infoCalls(), 0, '来源页失效不应触发 info')
  assert.equal(await tab('余额来源').count(), 0, '结果失效后应关闭余额来源页签')
  step('并排余额来源页在失效事件后不保留旧数字并关闭来源页签')

  // Finance 偏好保存返回不含提示时，仍由 aging-warning 事件在界面显示清理告警。
  await page.evaluate(() => {
    window.state.prefWarning =
      '分析偏好已保存，但账龄旧结果清理异常，旧结果已不可读，请稍后重新计算：模拟归并清理失败'
  })
  const financeGroupBtn = nav('财务分析')
  if ((await financeGroupBtn.getAttribute('aria-expanded')) !== 'true')
    await financeGroupBtn.click()
  await nav('趋势及异常波动分析').click()
  await tab('趋势及异常波动分析').waitFor()
  const alertBox = page
    .locator('main.front label', { hasText: '异常提示' })
    .locator('input[type="checkbox"]')
  await alertBox.waitFor()
  await resetCalls()
  await alertBox.check()
  const prefWarn = '分析偏好已保存，但账龄旧结果清理异常'
  await page.getByText(prefWarn).first().waitFor()
  assert(await page.getByText(prefWarn).first().isVisible(), '偏好保存清理告警应显示')
  assert((await calls()).includes('analysisPrefs'), '应发起 analysisPrefs 保存')
  await page
    .locator('.busy')
    .filter({ hasText: prefWarn })
    .getByRole('button', { name: '知道了' })
    .click()
  await page.evaluate(() => {
    window.state.prefWarning = ''
  })
  step('Finance 偏好保存收到账龄清理告警事件并显示提示')

  // 映射与规则中心保存主维度返回不含提示时，仍由 aging-warning 事件在界面显示清理告警。
  const mapWarn =
    '主维度设置已保存，但账龄旧结果清理异常，旧结果已不可读，请稍后重新计算：模拟映射清理失败'
  await page.evaluate((w) => {
    window.state.configWarning = w
  }, mapWarn)
  await nav('映射与规则中心').click()
  await tab('映射与规则中心').waitFor()
  const groupBtn = page.locator('main.front').getByRole('button', { name: '辅助与往来' })
  await groupBtn.waitFor()
  await groupBtn.click()
  const dimSelect = page.locator('main.front select[aria-label="主维度"]')
  await dimSelect.waitFor()
  await resetCalls()
  await dimSelect.selectOption('客户')
  await page.getByText(mapWarn).first().waitFor()
  assert(await page.getByText(mapWarn).first().isVisible(), '映射保存清理告警应显示')
  assert((await calls()).includes('config'), '应发起 config 保存主维度')
  const mapConfig = await page.evaluate(() =>
    window.calls.filter((c) => c.op === 'config').at(-1),
  )
  assert.equal(mapConfig?.a?.key, '1122')
  assert.equal(mapConfig?.a?.rule, '客户')
  await page
    .locator('.busy')
    .filter({ hasText: mapWarn })
    .getByRole('button', { name: '知道了' })
    .click()
  await page.evaluate(() => {
    window.state.configWarning = ''
  })
  step('映射与规则中心保存主维度收到账龄清理告警事件并显示提示')

  // 状态残留时主表显示错误并清掉旧行，核实历史仍可查看；核实记录刷新失败保留已显示历史。
  await agingTab().first().click()
  await page.evaluate(() => {
    window.state.statusError = ''
    window.state.reviewsError = ''
    window.state.calculated = true
    window.state.resultId = 'r-review-check'
  })
  await resetCalls()
  await emit('aging-changed', { path: bookPath, reason: 'calculate' })
  await page.waitForFunction(() => {
    const el = document.querySelector('main.front .age')
    return el && el.innerText.includes('华东机电有限公司') && el.innerText.includes('628,400')
  })
  await page.evaluate(() => {
    window.state.reviewsError = '核实记录读取失败：模拟'
  })
  await emit('aging-changed', { path: bookPath, reason: 'review' })
  const reviewFault = page
    .locator('main.front .age .fault')
    .filter({ hasText: '核实记录读取失败：模拟' })
  await reviewFault.waitFor()
  assert(await reviewFault.isVisible(), '主表读取核实记录失败应显示错误而非静默忽略')
  await reviewFault.getByRole('button', { name: '知道了' }).click()
  await page.evaluate(() => {
    window.state.reviewsError = ''
  })

  const residualMsg = '账龄计算依据无法核对，旧结果已停用（模拟清理残留），请稍后重新计算'
  await page.evaluate((m) => {
    window.state.statusError = m
  }, residualMsg)
  await emit('aging-changed', { path: bookPath, reason: 'settings' })
  await page.waitForFunction((m) => {
    const el = document.querySelector('main.front .age')
    return (
      el &&
      el.innerText.includes(m) &&
      !el.innerText.includes('628,400')
    )
  }, residualMsg)
  const failedAge = page.locator('main.front .age')
  assert.doesNotMatch(await failedAge.innerText(), /尚未计算账龄/)
  assert.match(await failedAge.locator('.empty').innerText(), /旧账龄结果已失效，请重新计算/)
  assert.ok(await failedAge.getByText('导出 XLSX').isDisabled())
  step('残留清理状态拒读时主表清掉旧行并显示错误，不冒充有效余额')

  await nav('账龄核实记录').click()
  await tab('账龄核实记录').click()
  await page.locator('main.front').getByText('承接原款').first().waitFor()
  const historyText = await page.locator('main.front').innerText()
  assert(
    historyText.includes('南湖商贸有限公司') &&
      historyText.includes('承接原款') &&
      historyText.includes('记录 1 条'),
    '状态拒读时人工核实历史仍应可查看：' + historyText.slice(0, 300),
  )
  await page.evaluate(() => {
    window.state.reviewsError = '核实记录刷新失败：模拟'
  })
  await emit('aging-changed', { path: bookPath, reason: 'review' })
  const listFault = page
    .locator('main.front .fault')
    .filter({ hasText: '核实记录刷新失败：模拟' })
  await listFault.waitFor()
  assert(await listFault.isVisible(), '核实记录刷新失败应显示错误')
  const keptHistory = await page.locator('main.front').innerText()
  assert(
    keptHistory.includes('承接原款') && keptHistory.includes('记录 1 条'),
    '核实记录刷新失败时应保留已显示的历史记录',
  )
  step('残留清理时核实历史仍可查看，刷新失败保留历史并显示错误')
  await listFault.getByRole('button', { name: '知道了' }).click()
  await page.evaluate(() => { window.state.reviewsError = '' })
  await agingTab().first().click()
  for (const [reason, expected] of [
    ['账龄状态读取异常：连接中断', '账龄状态读取失败'],
    ['账龄结果头损坏或为清理残留，请重新计算', '旧账龄结果已失效，请重新计算'],
  ]) {
    await page.evaluate(m => { window.state.statusError = m }, reason)
    await emit('aging-changed', { path: bookPath, reason: 'settings' })
    await failedAge.locator('.fault').filter({hasText:reason}).waitFor()
    await failedAge.locator('.fault button').click()
    assert.doesNotMatch(await failedAge.innerText(), /尚未计算账龄|628,400/)
    assert.equal(await failedAge.locator('.empty strong').innerText(), expected)
  }
  await page.evaluate(() => { window.state.statusError = '' })
  await failedAge.locator('.empty').getByRole('button', { name: '重新计算' }).click()
  await failedAge.locator('tbody').getByText('华东机电有限公司').first().waitFor()
  assert.doesNotMatch(await failedAge.innerText(), /已失效|状态读取失败|尚未计算账龄/)
  step('状态读取失败与旧结果损坏分别提示，关闭错误条仍可重算并恢复余额')
  await tab('账龄核实记录').click()
  await page.evaluate(() => {
    window.state.reviewsError = ''
    window.state.statusError = ''
    window.state.calculated = false
    window.state.resultId = null
  })

  // ================= 五阶桌面联调补充验收（新字段、新交互与缺陷拒绝） =================
  const mainEl = () => page.locator('main.front')
  const ageEl = () => page.locator('main.front .age')
  const shotDir = process.env.AGING_SHOTS || ''
  const shot = async (name) => {
    if (!shotDir) return
    await fs.promises.mkdir(shotDir, { recursive: true })
    await page.screenshot({ path: shotDir + '/' + name + '.png' })
  }
  const resetWorld = async (patch = {}) => {
    await page.evaluate((p) => {
      Object.assign(window.state, {
        calculated: false, calculating: false, cancelRequested: false, resultId: null,
        completedAt: '', startDate: '2023-01-01', cutoff: '2026-12-31',
        limits: [365, 730, 1095, 1460, 1825], bills: true, estimate: false,
        configWarning: '', prefWarning: '', statusError: '', reviewsError: '',
        settingsError: '', reviewError: '', importError: '', openingWarnings: [],
        staleResult: false, staleMessage: '',
        defect: '', defectView: '', importDecomposed: false, openingView: null,
        segments: null, openingRows: [], pending: [], records: [], pendingAmount: '0',
        blockPreview: false, partyCount: 0, realStatus: '', realOpening: false, scope: [], seq: 0,
        bigParty: null, segmentDefault: '', worldLines: null, cutoffLines: null, cutoffBig: null,
        rejectMissingStatusCutoff: false, trial: false,
      }, p)
      window.afterGates = {}
    }, patch)
  }
  const emitChanged = async (reason = 'settings') => {
    await page.evaluate((r) => window.emitToFrontend('aging-changed', { path: window.bookPath, reason: r }), reason)
  }
  const gotoAgingTab = async () => {
    const fg = nav('财务分析')
    if ((await fg.getAttribute('aria-expanded')) !== 'true') await fg.click()
    await nav('账龄分析').click()
    await tab('账龄分析').first().click()
    await mainEl().locator('.age').waitFor()
  }
  const waitRows = async (text = '华东机电有限公司') => {
    await page.waitForFunction((t) => {
      const el = document.querySelector('main.front .age table tbody')
      return el && el.innerText.includes(t)
    }, text)
  }
  const lastAging = async (op) =>
    page.evaluate((o) => window.calls.filter((c) => c.op === o).at(-1), op)
  const calcAndWait = async () => {
    await mainEl().getByRole('button', { name: '计算账龄', exact: true }).first().click()
    await waitRows()
  }
  const splitToggle = page.getByRole('button', { name: '并排对照' })
  if ((await splitToggle.getAttribute('aria-pressed')) === 'true') await splitToggle.click()
  // 读取真实样式计算值与单元格尺寸，验证不是无样式表格。
  const styleSnapshot = () =>
    page.evaluate(() => {
      const pick = (sel) => {
        const el = document.querySelector(sel)
        if (!el) return null
        const s = getComputedStyle(el)
        const r = el.getBoundingClientRect()
        return {
          bg: s.backgroundColor, color: s.color, display: s.display, overflowX: s.overflowX,
          whiteSpace: s.whiteSpace, w: Math.round(r.width), h: Math.round(r.height),
        }
      }
      const cells = (sel) =>
        [...document.querySelectorAll(sel)].map((el) => {
          const s = getComputedStyle(el)
          const r = el.getBoundingClientRect()
          return {
            text: el.innerText.replace(/\s+/g, ' ').trim(), w: Math.round(r.width),
            sw: el.scrollWidth, cw: el.clientWidth, whiteSpace: s.whiteSpace,
            textAlign: s.textAlign, fontVariant: s.fontVariantNumeric,
          }
        })
      return {
        theme: document.documentElement.dataset.theme,
        realShell: !!document.querySelector('.shell.real[data-theme]'),
        tabs: document.querySelectorAll('.book-tabs [role="tab"]').length,
        body: pick('body'),
        shell: pick('.shell.real'),
        aside: pick('aside'),
        topbar: pick('.topbar'),
        stage: pick('main.front .age'),
        sheet: pick('main.front .age .gridtop'),
        thead: pick('main.front .age .gridtop thead th'),
        td: pick('main.front .age .gridtop tbody td'),
        nameBtn: pick('main.front .age .gridtop tbody tr:first-child button.name'),
        ths: cells('main.front .age .gridtop thead th'),
        tds: cells('main.front .age .gridtop tbody tr:first-child td.num'),
      }
    })
  const checkCellFit = (snap, label) => {
    assert.ok(snap.ths.length >= 4, label + '应渲染真实表头')
    for (const th of snap.ths)
      assert.ok(
        th.w > 0 && th.sw <= th.cw + 1,
        label + ' 表头被挤压或截断：' + JSON.stringify(th),
      )
    assert.ok(snap.tds.length >= 3, label + '应渲染金额列')
    for (const td of snap.tds)
      assert.ok(
        td.w >= 60 && td.sw <= td.cw + 1,
        label + ' 金额列被挤压或截断：' + JSON.stringify(td),
      )
    assert.ok(
      snap.nameBtn && snap.nameBtn.w >= 80 && snap.nameBtn.h <= 56,
      label + ' 往来单位名称应横向正常显示而非逐字竖排：' + JSON.stringify(snap.nameBtn),
    )
    assert.ok(
      snap.ths.some((th) => th.whiteSpace === 'nowrap') &&
        snap.tds.every((td) => td.textAlign === 'right'),
      label + ' 表头与金额列应保持不换行且金额右对齐',
    )
  }

  // ---- 1. 1000×640 布局、深浅主题、显示单位不触发重算 ----
  await page.setViewportSize({ width: 1000, height: 640 })
  await resetWorld()
  await emitChanged()
  await gotoAgingTab()
  await mainEl().getByText('尚未计算账龄').waitFor()
  await calcAndWait()
  await waitRows()
  // 清掉前序用例遗留的搜索/科目筛选，按完整单位表检查真实样式与截图。
  const search1 = mainEl().getByLabel('搜索往来单位')
  if (await search1.count()) await search1.fill('')
  const code1 = mainEl().locator('.ss[data-label="科目范围"] select')
  if (await code1.count()) await code1.selectOption('')
  await waitRows('南湖商贸有限公司')
  await page.waitForFunction(
    () => document.querySelectorAll('main.front .age table tbody tr').length === 6,
  )
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)
  assert.ok(overflow <= 2, '1000×640 下页面不应横向溢出：' + overflow)
  const lightStyle = await styleSnapshot()
  assert.equal(lightStyle.realShell, true, '应使用真实主窗口容器层次 .shell.real[data-theme]')
  assert.ok(lightStyle.tabs >= 1, '应渲染真实页签栏')
  assert.equal(lightStyle.shell.bg, 'rgb(255, 255, 255)', '浅色主窗口表面颜色应来自真实样式变量')
  assert.equal(lightStyle.stage.bg, 'rgb(255, 255, 255)', '浅色账龄页背景应来自真实样式变量')
  assert.equal(lightStyle.body.color, 'rgb(35, 51, 73)', '浅色正文颜色应来自真实样式变量')
  assert.equal(lightStyle.thead.bg, 'rgb(244, 246, 249)', '浅色表头背景应来自真实样式变量')
  checkCellFit(lightStyle, '1000×640 浅色')
  await shot('01_账龄_1000x640_浅色')
  await page.getByRole('button', { name: '深色模式' }).click()
  assert.equal(await page.evaluate(() => document.documentElement.dataset.theme), '深色', '应切到深色主题')
  await page.waitForFunction(() => getComputedStyle(document.body).color === 'rgb(220, 228, 239)')
  const darkStyle = await styleSnapshot()
  assert.equal(darkStyle.shell.bg, 'rgb(32, 46, 64)', '深色主窗口表面颜色应真实变化')
  assert.equal(darkStyle.stage.bg, 'rgb(32, 46, 64)', '深色账龄页背景应真实变化')
  assert.equal(darkStyle.body.color, 'rgb(220, 228, 239)', '深色正文颜色应真实变化')
  assert.equal(darkStyle.thead.bg, 'rgb(41, 57, 77)', '深色表头背景应真实变化')
  assert.notEqual(darkStyle.shell.bg, lightStyle.shell.bg)
  assert.notEqual(darkStyle.stage.bg, lightStyle.stage.bg)
  assert.notEqual(darkStyle.thead.bg, lightStyle.thead.bg)
  assert.notEqual(darkStyle.body.color, lightStyle.body.color)
  assert.notEqual(lightStyle.td.color, darkStyle.td.color, '深浅主题表格文字颜色应变化')
  checkCellFit(darkStyle, '1000×640 深色')
  await shot('02_账龄_1000x640_深色')
  await page.getByRole('button', { name: '浅色模式' }).click()
  assert.notEqual(await page.evaluate(() => document.documentElement.dataset.theme), '深色', '应切回浅色主题')
  // 常规 1366 宽：真实布局、表头与金额列不挤压，并保留深浅两套截图。
  await page.setViewportSize({ width: 1366, height: 768 })
  await page.waitForFunction(() => window.innerWidth === 1366)
  const wideOverflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)
  assert.ok(wideOverflow <= 2, '1366×768 下页面不应横向溢出：' + wideOverflow)
  const wideLight = await styleSnapshot()
  assert.equal(wideLight.shell.bg, 'rgb(255, 255, 255)', '1366 宽浅色样式应生效')
  assert.ok(wideLight.shell.w > 1200 && wideLight.aside.w >= 180, '1366 宽应显示真实侧栏与主区：' + JSON.stringify(wideLight.shell))
  checkCellFit(wideLight, '1366×768 浅色')
  await shot('01B_账龄_1366x768_浅色')
  await page.getByRole('button', { name: '深色模式' }).click()
  await page.waitForFunction(() => getComputedStyle(document.body).color === 'rgb(220, 228, 239)')
  const wideDark = await styleSnapshot()
  assert.equal(wideDark.stage.bg, 'rgb(32, 46, 64)', '1366 宽深色背景应生效')
  checkCellFit(wideDark, '1366×768 深色')
  await shot('02B_账龄_1366x768_深色')
  await page.getByRole('button', { name: '浅色模式' }).click()
  await page.setViewportSize({ width: 1000, height: 640 })
  await waitRows()
  await resetCalls()
  await nav('显示偏好').click()
  const prefDlg = page.getByRole('dialog', { name: '显示偏好' })
  await prefDlg.waitFor()
  await prefDlg.getByLabel('金额单位').selectOption('万元')
  await page.waitForFunction(() => document.querySelector('main.front .age')?.innerText.includes('62.84'))
  assert((await ageEl().innerText()).includes('金额单位　万元'), '切换显示单位后应显示万元')
  await page.waitForTimeout(150)
  assert(
    !(await calls()).includes('agingCalculate') && !(await calls()).includes('agingSettings'),
    '切换显示单位不应重新计算或改写账龄设置',
  )
  await prefDlg.getByLabel('金额单位').selectOption('元')
  await prefDlg.getByRole('button', { name: '完成' }).click()
  await waitRows()
  step('1000×640布局无横向溢出，深浅主题与显示单位切换不改变计算')

  // ---- 2. 单击选中、键盘 Enter 联查来源与凭证、关闭后保留筛选/滚动/展开/选中 ----
  await mainEl().getByLabel('搜索往来单位').fill('华东')
  await page.waitForFunction(() => {
    const t = document.querySelector('main.front .age table tbody')
    return t && t.innerText.includes('华东机电') && !t.innerText.includes('江城建设')
  })
  const hdRow = () => mainEl().locator('.age table tbody tr', { hasText: '华东机电' }).first()
  await hdRow().locator('button.fold').click()
  await page.waitForFunction(() =>
    document.querySelector('main.front .age table tbody')?.innerText.includes('应收账款'),
  )
  await shot('10_展开_1000x640')
  const liveCell = hdRow().locator('td.num.live').first()
  await liveCell.click()
  assert.equal(await liveCell.getAttribute('aria-selected'), 'true', '单击非零金额应选中')
  const gridScroll = mainEl().locator('.age .sheet.gridtop')
  // 真实样式表中 .stage .sheet 已设 overflow:auto，不再临时注入样式；在较窄窗口下验证真实横向滚动。
  await page.setViewportSize({ width: 420, height: 640 })
  const gridW = await gridScroll.evaluate((el) => ({
    sw: el.scrollWidth,
    cw: el.clientWidth,
    overflowX: getComputedStyle(el).overflowX,
  }))
  assert.equal(gridW.overflowX, 'auto', '真实样式应使账龄主表容器可横向滚动：' + JSON.stringify(gridW))
  assert.ok(gridW.sw >= gridW.cw + 100, '窄窗口下账龄主表应产生横向滚动空间：' + JSON.stringify(gridW))
  await gridScroll.evaluate((el) => (el.scrollLeft = 80))
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))
  assert.ok((await gridScroll.evaluate((el) => el.scrollLeft)) >= 70, '设置横向滚动应生效')
  await liveCell.press('Enter')
  await tab('余额来源').first().waitFor()
  await page.waitForFunction(
    () => document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent === '余额来源',
  )
  assert(
    (await agingCalls()).some((c) => c.op === 'aging' && c.a.view === 'sources' && c.a.direction === '借'),
    '按方向分行后，单位来源联查应携带该行方向',
  )
  await page.getByRole('button', { name: /^记-/ }).first().click()
  await tab('记-301').first().waitFor()
  await page.locator('.book-tabs .chosen button[aria-label^="关闭"]').click()
  await page.waitForFunction(() =>
    ![...document.querySelectorAll('.book-tabs [role="tab"]')].some((t) => t.textContent === '记-301'),
  )
  if (
    (await page.locator('.book-tabs [role="tab"][aria-selected="true"]').innerText()) !== '余额来源'
  )
    await tab('余额来源').first().click()
  await page.keyboard.press('Escape')
  await page.waitForFunction(
    () => document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent?.includes('账龄分析'),
  )
  assert.equal(await mainEl().getByLabel('搜索往来单位').inputValue(), '华东', '返回后筛选应保留')
  assert.equal(await hdRow().locator('button.fold').innerText(), '−', '返回后展开状态应保留')
  assert.equal(
    await hdRow().locator('td.num.live').first().getAttribute('aria-selected'),
    'true',
    '返回后选中应保留',
  )
  assert.ok((await gridScroll.evaluate((el) => el.scrollLeft)) >= 70, '返回后横向滚动位置应保留')
  await page.setViewportSize({ width: 1000, height: 640 })
  await waitRows('华东机电有限公司')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows('南湖商贸有限公司')
  const nameBtn = hdRow().locator('button.name')
  await nameBtn.focus()
  await page.keyboard.press('Enter')
  await tab('余额来源').first().waitFor()
  await page.keyboard.press('Escape')
  await page.waitForFunction(
    () => document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent?.includes('账龄分析'),
  )
  step('单击选中、键盘 Enter 联查独立来源页签与凭证，返回后筛选/滚动/展开/选中均保留')

  // ---- 3. 同一单位兼有借贷分方向两行，不轧差 ----
  const bodyRows = await mainEl().locator('.age table tbody tr').allInnerTexts()
  const nhRows = bodyRows.filter((t) => t.includes('南湖商贸有限公司'))
  assert.equal(nhRows.length, 2, '同一单位借贷应分方向两行：' + JSON.stringify(nhRows))
  assert.ok(
    nhRows.some((t) => t.includes('（借）') && t.includes('273,600.00') && !t.includes('86,000.00')),
    '借方行应只显示借方余额',
  )
  assert.ok(
    nhRows.some((t) => t.includes('（贷）') && t.includes('86,000.00') && !t.includes('273,600.00')),
    '贷方行应只显示贷方余额',
  )
  const footText = await mainEl().locator('.age table tfoot').innerText()
  assert.ok(footText.includes('5 户'), '页脚户数按真实单位计 5 户（南湖借贷两行同户）：' + footText)
  assert.ok(footText.includes('借 1,546,640.00'), '页脚期末余额须分借贷列示借方合计：' + footText)
  assert.ok(footText.includes('贷 402,000.00'), '页脚期末余额须分借贷列示贷方合计：' + footText)
  assert.ok(!footText.includes('1,948,640.00'), '页脚不得把借贷轧差成一行合计：' + footText)
  step('同一单位兼有借贷分方向两行展示，合计分借贷列示且同户只计 1 户')

  // ---- 4. 核实：暂估只能退回、票据限制与参数、部分金额、继续同批、清空后改判 ----
  const pTransfer = {
    id: 't-batch', from: '东润商贸有限公司', to: '南湖商贸有限公司', code: '1122', codeName: '应收账款',
    amount: '86000', date: '2026-07-06', voucherTo: '转-026', voucherToKey: '[202607,"转","026"]',
    originalDate: '2024-04-22', originalVoucher: '记-102', originalKey: '[202404,"记","102"]',
    share: '86000', basis: '凭证未注明原批次，需核实对应关系',
  }
  const pBill = {
    id: '票据:202607:026', from: '甲公司', to: '乙公司', code: '1122', codeName: '应收账款',
    amount: '500.00', date: '2026-07-06', voucherTo: '转-026', voucherToKey: '[202607,"转","026"]',
    originalDate: '2024-04-22', originalVoucher: '记-102', originalKey: '[202404,"记","102"]',
    share: '500.00', basis: '票据确认说明',
  }
  const pEst = {
    id: '暂估:202607:001', from: '甲公司', to: '乙公司', code: '2202', codeName: '应付账款',
    amount: '300.00', date: '2026-07-10', voucherTo: '记-010', voucherToKey: '[202607,"记","010"]',
    originalDate: '', originalVoucher: '', originalKey: '', share: '300.00', basis: '暂估缺口说明',
  }
  await resetWorld({
    calculated: true, resultId: 'r-rev', completedAt: '2027-01-02 10:00:00',
    pending: [pTransfer, pBill, pEst], records: [], pendingAmount: '86800.00',
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await waitRows()
  await mainEl().getByRole('button', { name: '待核实 3' }).click()
  const rvDrawer = page.locator('dialog[aria-label="核对转户"]')
  await rvDrawer.waitFor()
  const fsEst = rvDrawer.locator('fieldset[data-kind="暂估冲回"]')
  assert.equal(await fsEst.locator('input[type=radio]').count(), 1, '暂估缺口只能选择退回待核实')
  await fsEst.locator('input[type=radio]').check()
  assert.equal(await fsEst.getByRole('button', { name: '保存判断' }).isEnabled(), true, '退回待核实可留空依据')
  await shot('03_核实_暂估退回')
  await fsEst.getByRole('button', { name: '保存判断' }).click()
  await mainEl().getByText('尚未计算账龄').waitFor()
  const callEst = (await lastAging('agingReview')).a
  assert.equal(callEst.id, '暂估:202607:001')
  assert.equal(callEst.decision, '退回待核实')
  assert.equal(callEst.basis, '')
  assert.equal(await page.evaluate(() => window.state.pending.length), 2, '同批剩余待核实应保留')
  assert.equal(await page.evaluate(() => window.state.calculated), false, '首个判断保存后应立即清空计算结果')
  assert.equal(await page.evaluate(() => window.state.resultId), null, '旧结果编号不得继续保留')
  assert.equal(await mainEl().locator('.age table').count(), 0, '首个判断保存后不得残留旧余额表')
  // 首个判断清结果后不再跳离抽屉：同批剩余两项仍留在抽屉中可连续处置。
  await page.waitForFunction(
    () => document.querySelectorAll('dialog[aria-label="核对转户"] fieldset').length === 2,
  )
  assert.ok(
    (await mainEl().innerText()).includes('同批剩余 2 项'),
    '保存首个判断后应提示同批剩余待办数量',
  )

  // 继续同批：在同一核对抽屉中处理票据确认
  const fsBill = rvDrawer.locator('fieldset[data-kind="票据确认"]')
  assert.equal(await fsBill.locator('label.choice', { hasText: '排除' }).count(), 0, '票据确认不可排除')
  await fsBill.locator('label.choice', { hasText: '按新款计龄' }).locator('input[type=radio]').check()
  await fsBill.getByLabel('核实金额').fill('100.00')
  assert.equal(await fsBill.getByLabel('先后顺序说明').inputValue(), '', '顺序参数不得自动套用自由文本依据')
  await fsBill.getByLabel('依据').fill('票据要素与转入凭证一致')
  await fsBill.getByLabel('原批次').fill('2026-07')
  await fsBill.getByLabel('冲回原事项编号').fill('转-026')
  await fsBill.getByLabel('先后顺序说明').fill('按凭证日期先后')
  await fsBill.getByLabel('原款方向').selectOption('贷方')
  await fsBill.getByRole('button', { name: '保存判断' }).click()
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'agingReview' && String(c.a.id).startsWith('票据:')),
  )
  const callBill = (await lastAging('agingReview')).a
  assert.equal(callBill.id, '票据:202607:026')
  assert.equal(callBill.decision, '按新款计龄')
  assert.equal(callBill.basis, '票据要素与转入凭证一致')
  assert.equal(callBill.amount, '100.00')
  assert.equal(callBill.batch, '2026-07')
  assert.equal(callBill.reversal, '转-026')
  assert.equal(callBill.orderBasis, '按凭证日期先后')
  assert.equal(callBill.originDirection, '贷方')
  await page.waitForFunction(() => window.state.pending.length === 1)
  await page.waitForFunction(
    () => document.querySelectorAll('dialog[aria-label="核对转户"] fieldset').length === 1,
  )

  // 同批最后一笔：部分金额校验后保存
  const fsTr = rvDrawer.locator('fieldset[data-kind="转户确认"]')
  await fsTr.locator('label.choice', { hasText: '承接原款' }).locator('input[type=radio]').check()
  await fsTr.getByLabel('依据').fill('双方凭证与询证回函一致')
  await fsTr.getByLabel('核实金额').fill('999999')
  assert.equal(await fsTr.getByRole('button', { name: '保存判断' }).isDisabled(), true, '超额金额不能保存')
  assert.ok((await fsTr.innerText()).includes('不能超过可承接份额'), '应提示超额')
  await fsTr.getByLabel('核实金额').fill('500')
  assert.equal(await fsTr.getByRole('button', { name: '保存判断' }).isEnabled(), true)
  await fsTr.getByRole('button', { name: '保存判断' }).click()
  await page.waitForFunction(() => window.state.pending.length === 0)
  await page.waitForFunction(() => !document.querySelector('dialog[aria-label="核对转户"]'))
  const callTr = (await lastAging('agingReview')).a
  assert.equal(callTr.id, 't-batch')
  assert.equal(callTr.amount, '500')
  await page.waitForFunction(() => window.state.records.length === 3)

  // 核实记录页：退回待核实记录保留历史与需重新核实状态。
  await nav('账龄核实记录').click()
  await tab('账龄核实记录').first().click()
  await mainEl().getByText('退回待核实').first().waitFor()
  const recText1 = await mainEl().innerText()
  assert.ok(recText1.includes('需重新核实') && recText1.includes('待核实 0 项'), '清空结果后仍显示待核实与历史')

  // 清空后仍可改判：把已核实记录改成排除，并保留批次/顺序等证据字段
  const recRow = mainEl().locator('table').first().locator('tbody tr', { hasText: '南湖商贸有限公司' }).first()
  await recRow.getByRole('button', { name: '改判' }).click()
  const rv4 = page.locator('dialog[aria-label="改判"]')
  await rv4.waitFor()
  const fsRe = rv4.locator('fieldset[data-kind="转户确认"]')
  assert.equal(
    await fsRe.locator('label.choice', { hasText: '承接原款' }).locator('input[type=radio]').isChecked(),
    true,
    '改判应带出原判断',
  )
  await fsRe.locator('label.choice', { hasText: '排除' }).locator('input[type=radio]').check()
  await fsRe.getByLabel('依据').fill('经核实不构成往来余额')
  // 改判按原始可承接份额核对：首次待办 86000 元，即使已部分核实 500 元，改判上限仍为原始份额 86000。
  await fsRe.getByLabel('核实金额').fill('86001')
  assert.equal(await fsRe.getByRole('button', { name: '保存判断' }).isDisabled(), true, '改判超过原始可承接份额应禁用')
  assert.ok((await fsRe.innerText()).includes('不能超过可承接份额 86000'), '应提示原始可承接份额 86000')
  await fsRe.getByLabel('核实金额').fill('500')
  await shot('04_核实_改判')
  await fsRe.getByRole('button', { name: '保存判断' }).click()
  await page.waitForFunction(() => window.state.records.some((r) => r.decision === '排除'))
  const callRe = (await lastAging('agingReview')).a
  assert.equal(callRe.id, 't-batch')
  assert.equal(callRe.decision, '排除')
  assert.equal(callRe.amount, '500')
  await page.waitForFunction(() => {
    const el = document.querySelector('main.front')
    return el && el.innerText.includes('已改判') && el.innerText.includes('排除')
  })
  assert.equal(await page.evaluate(() => window.state.records.length), 3, '改判不应新增重复记录')
  step('核实：暂估退回/票据参数/部分金额/顺序参数独立填写，清空后继续同批并改判')

  // ---- 5. 期初账龄设置：真实字段、恢复默认、编辑保留来源、导入整表与分解身份显式确认 ----
  const zeroBands = (balance) => [balance, '0', '0', '0', '0', '0']
  const openingCraft = {
    view: 'opening', startDate: '2023-01-01', bandCount: 6,
    limitsDays: [365, 730, 1095, 1460, 1825],
    rows: [
      {
        code: '1122', name: '应收账款', party: '华东机电有限公司', dir: '借', balance: '628400.0000',
        bands: zeroBands('628400.0000'), defaultBands: zeroBands('628400.0000'), saved: false,
        source: '默认起算', leaves: [{ code: '1122', name: '应收账款', dir: '借', balance: '628400.0000' }],
      },
      {
        code: '1122', name: '应收账款', party: '江城建设集团有限公司', dir: '借', balance: '456000.0000',
        bands: ['136000.0000', '320000.0000', '0', '0', '0', '0'],
        defaultBands: zeroBands('456000.0000'), saved: true, source: '手工',
        leaves: [{ code: '1122', name: '应收账款', dir: '借', balance: '456000.0000' }],
      },
      {
        code: '1122', name: '应收账款', party: '西岭贸易有限公司', dir: '借', balance: '50000.0000',
        bands: zeroBands('50000.0000'), defaultBands: zeroBands('50000.0000'), saved: true,
        source: '期初导入', extra: true, decomposed: true, partyKey: '2025:客户:西岭贸易',
        file: '期初表.xlsx', sheet: '2023-01-01', row: 99,
        basis: '期初分解：显式身份 2025:客户:西岭贸易；依据 期初表.xlsx/2023-01-01 第99行；合计 50000.0000 与控制数核平',
        leaves: [{ code: '1122', name: '应收账款', dir: '借', balance: '50000.0000' }],
      },
      {
        code: '1122', name: '应收账款', party: '海川机械制造有限公司', dir: '借', balance: '188640.0000',
        bands: zeroBands('188640.0000'), defaultBands: zeroBands('188640.0000'), saved: false,
        source: '默认起算', leaves: [{ code: '1122', name: '应收账款', dir: '借', balance: '188640.0000' }],
      },
    ],
    controls: [
      { code: '1122', name: '应收账款', dir: '借', bookTotal: '1546640.0000', controlTotal: '1546640.0000', gap: '0.0000', balanced: true },
    ],
    gaps: [],
    warnings: ['有 1 条客商归并规则无效或相互冲突，未套用，相关分户保留原始维度'],
  }
  await resetWorld({ openingView: openingCraft })
  await emitChanged()
  await gotoAgingTab()
  await mainEl().getByText('尚未计算账龄').waitFor()
  await mainEl().getByRole('button', { name: '期初账龄设置' }).click()
  let od = page.locator('dialog[aria-label="期初账龄设置"]')
  await od.waitFor()
  const odText0 = await od.innerText()
  assert.ok(odText0.includes('期初控制数核对') && odText0.includes('核平'), '应展示控制数核对')
  assert.ok(odText0.includes('有 1 条客商归并规则无效'), '应展示告警')
  const westRow = () => od.locator('tbody tr', { hasText: '西岭贸易有限公司' })
  assert.ok((await westRow().innerText()).includes('2025:客户:西岭贸易'), '应展示分解身份编码')
  assert.ok((await westRow().innerText()).includes('期初表.xlsx / 2023-01-01 第99行'), '应展示导入依据')
  assert.equal(await westRow().getByLabel('西岭贸易有限公司 确认分解身份').isChecked(), true, '已存分解行沿用保存状态')
  await shot('05_期初_真实字段')
  await od.getByRole('button', { name: '保存设置' }).click()
  await od.waitFor({ state: 'detached' })
  const p0 = (await lastAging('agingSettings')).a.opening
  const byParty = (list, name) => list.find((r) => r.party === name)
  const pHd0 = byParty(p0, '华东机电有限公司')
  assert.equal(pHd0.explicit, undefined, '未动默认行不得提交 explicit')
  assert.equal(pHd0.touched, undefined, '未动默认行不得提交 touched')
  assert.equal(pHd0.source, '默认起算')
  const pJc0 = byParty(p0, '江城建设集团有限公司')
  assert.deepEqual(pJc0.bands, ['136000.0000', '320000.0000', '0', '0', '0', '0'])
  assert.equal(pJc0.source, '手工')
  const pXl0 = byParty(p0, '西岭贸易有限公司')
  assert.equal(pXl0.confirmed, true)
  assert.equal(pXl0.partyKey, '2025:客户:西岭贸易')
  assert.equal(pXl0.extra, true)
  assert.equal(pXl0.decomposed, true)
  assert.equal(pXl0.file, '期初表.xlsx')
  assert.equal(pXl0.sheet, '2023-01-01')
  assert.equal(pXl0.row, 99)

  // 未动行保留 + 按档拆分/整户选档 + 恢复默认
  await mainEl().getByRole('button', { name: '期初账龄设置' }).click()
  od = page.locator('dialog[aria-label="期初账龄设置"]')
  await od.waitFor()
  await od.getByLabel('华东机电有限公司 1年以内金额').fill('1')
  assert.ok((await od.innerText()).includes('各档合计'), '各档合计不等余额应提示')
  assert.equal(await od.getByRole('button', { name: '保存设置' }).isDisabled(), true, '非法总额不得保存')
  await od.getByLabel('华东机电有限公司 整户选档').selectOption({ label: '整户记入1–2年' })
  assert.equal(await od.getByLabel('华东机电有限公司 1年以内金额').inputValue(), '0')
  assert.equal(await od.getByLabel('华东机电有限公司 1–2年金额').inputValue(), '628400.0000')
  await od.locator('tbody tr', { hasText: '江城建设集团有限公司' }).getByRole('button', { name: '恢复默认' }).click()
  assert.ok((await od.locator('tbody tr', { hasText: '江城建设集团有限公司' }).innerText()).includes('恢复默认起算'))
  assert.equal(await od.getByRole('button', { name: '保存设置' }).isEnabled(), true)
  await od.getByRole('button', { name: '保存设置' }).click()
  await od.waitFor({ state: 'detached' })
  const p1 = (await lastAging('agingSettings')).a.opening
  const pHd1 = byParty(p1, '华东机电有限公司')
  assert.equal(pHd1.explicit, true)
  assert.equal(pHd1.touched, true)
  assert.deepEqual(pHd1.bands, ['0', '628400.0000', '0', '0', '0', '0'])
  assert.equal(pHd1.source, '手工')
  const pJc1 = byParty(p1, '江城建设集团有限公司')
  assert.equal(pJc1.restore, true)
  assert.equal(pJc1.explicit, undefined)
  assert.equal(pJc1.source, '默认起算')
  assert.deepEqual(pJc1.bands, ['456000.0000', '0', '0', '0', '0', '0'])
  const pHc1 = byParty(p1, '海川机械制造有限公司')
  assert.equal(pHc1.explicit, undefined, '编辑其他行时未动行不得被当成显式分配')
  assert.equal(pHc1.source, '默认起算')

  // 导入预览整表 + 分解身份必须显式确认 + 导入后修改保留来源
  await page.evaluate(() => {
    window.state.importDecomposed = true
  })
  await mainEl().getByRole('button', { name: '期初账龄设置' }).click()
  od = page.locator('dialog[aria-label="期初账龄设置"]')
  await od.waitFor()
  await od.getByRole('button', { name: '导入期初表' }).click()
  await page.waitForFunction(() =>
    (document.querySelector('dialog[aria-label="期初账龄设置"]')?.innerText ?? '').includes('整表 7 行'),
  )
  const impText = await od.innerText()
  assert.ok(impText.includes('其中分解行 1 行'), '导入预览应标明分解行数')
  assert.ok(impText.includes('分解身份须逐行勾选确认后才能保存'))
  assert.equal(await od.getByLabel('西岭贸易有限公司 确认分解身份').isChecked(), false, '导入预览的 confirmed 不能代替用户确认')
  assert.equal(await od.getByRole('button', { name: '保存设置' }).isDisabled(), true, '未确认分解身份不得保存')
  assert.ok((await od.innerText()).includes('分解身份尚未确认'))
  // 修改导入的华东行，来源和文件行号应保留
  await od.getByLabel('华东机电有限公司 1–2年金额').fill('0')
  await od.getByLabel('华东机电有限公司 1年以内金额').fill('628400')
  assert.ok((await od.locator('tbody tr', { hasText: '华东机电有限公司' }).innerText()).includes('期初导入'))
  await od.getByLabel('西岭贸易有限公司 确认分解身份').check()
  assert.equal(await od.getByRole('button', { name: '保存设置' }).isEnabled(), true)
  await od.getByRole('button', { name: '保存设置' }).click()
  await od.waitFor({ state: 'detached' })
  const p2 = (await lastAging('agingSettings')).a.opening
  assert.equal(p2.length, 7, '导入整表应提交全部行')
  const pHd2 = byParty(p2, '华东机电有限公司')
  assert.equal(pHd2.source, '期初导入')
  assert.equal(pHd2.explicit, true)
  assert.equal(pHd2.file, '期初表.xlsx')
  assert.equal(pHd2.sheet, '2023-01-01')
  assert.equal(pHd2.row, 2)
  assert.equal(pHd2.basis, '与日初分户余额核平')
  assert.deepEqual(pHd2.bands, ['628400', '0', '0', '0', '0', '0'])
  const pXl2 = byParty(p2, '西岭贸易有限公司')
  assert.equal(pXl2.confirmed, true)
  assert.equal(pXl2.partyKey, '2025:客户:西岭贸易')
  assert.equal(pXl2.extra, true)
  assert.equal(pXl2.decomposed, true)
  assert.equal(pXl2.source, '期初导入')
  assert.equal(pXl2.file, '期初表.xlsx')
  assert.equal(pXl2.row, 99)
  const openingSaveCall = (await lastAging('agingSettings')).a
  assert.ok(
    !('startDate' in openingSaveCall) && !('cutoffDate' in openingSaveCall),
    '保存期初设置不得提交或固化起止日期：' + JSON.stringify(openingSaveCall),
  )
  step('期初设置：未动行保留、恢复默认、拆分/整户选档、导入整表保留来源并显式确认分解身份')

  // ---- 6. 计算规则：动态档位增/减与年365/月30/天换算、单档、纳入科目确认 ----
  await resetWorld()
  await emitChanged()
  await gotoAgingTab()
  await mainEl().getByText('尚未计算账龄').waitFor()
  await mainEl().getByRole('button', { name: '计算规则' }).click()
  let rule = page.locator('dialog[aria-label="计算规则"]')
  await rule.waitFor()
  for (let i = 0; i < 5; i++) await rule.getByRole('button', { name: '减少档位' }).click()
  assert.ok((await rule.innerText()).includes('当前只有一档'), '删空上限后应为一档不限账龄')
  assert.equal(await rule.getByLabel('第1档上限').count(), 0)
  await rule.getByRole('button', { name: '增加档位' }).click()
  assert.equal(await rule.getByLabel('第1档上限').inputValue(), '365')
  await rule.getByLabel('第1档单位').selectOption('年')
  assert.equal(await rule.getByLabel('第1档上限').inputValue(), '1')
  await rule.getByLabel('第1档上限').fill('2')
  await rule.getByLabel('第1档单位').selectOption('月')
  assert.equal(await rule.getByLabel('第1档上限').inputValue(), '24.3333', '切换单位只换算显示，730天=24.3333月')
  await rule.getByLabel('第1档单位').selectOption('天')
  assert.equal(await rule.getByLabel('第1档上限').inputValue(), '730', '切换回天后应仍为730天')
  await rule.getByRole('button', { name: '移除' }).click()
  assert.ok((await rule.innerText()).includes('当前只有一档'))
  await rule.getByRole('button', { name: '保存' }).click()
  await mainEl().getByText('尚未计算账龄').waitFor()
  assert.deepEqual((await lastAging('agingSettings')).a.limitsDays, [], '一档不限账龄应提交空上限')
  await calcAndWait()
  const head1 = await mainEl().locator('.age table thead').innerText()
  assert.ok(head1.includes('不限账龄'), '单档表头应显示不限账龄')
  assert.ok(!head1.includes('1年以内'), '单档不应残留旧分档列')
  step('计算规则删空为单档可保存计算；年/月/天换算切显示单位不改变天数')

  await resetWorld()
  await emitChanged()
  await mainEl().getByText('尚未计算账龄').waitFor()
  await mainEl().getByRole('button', { name: '计算规则' }).click()
  rule = page.locator('dialog[aria-label="计算规则"]')
  await rule.waitFor()
  assert.equal(await rule.getByLabel('第5档上限').count(), 1)
  await rule.getByRole('button', { name: '增加档位' }).click()
  assert.equal(await rule.getByLabel('第6档上限').count(), 1)
  assert.equal(await rule.getByLabel('第5档上限').inputValue(), '1643')
  assert.equal(await rule.getByLabel('第6档上限').inputValue(), '1825')
  await rule.getByRole('button', { name: '减少档位' }).click()
  assert.equal(await rule.getByLabel('第6档上限').count(), 0)
  // 方案：增加档位在末档前补一个上限（1643），减少档位撤掉最后一个上限（1825）。
  assert.equal(await rule.getByLabel('第5档上限').inputValue(), '1643')
  // 纳入科目：非标科目需选类别并显式勾选确认
  await rule.getByLabel('添加非标科目').selectOption('6001')
  const scopeSel = rule.getByLabel('6001 纳入类别')
  await scopeSel.waitFor()
  assert.equal(await rule.getByRole('button', { name: '保存' }).isDisabled(), true, '非标科目未选类别不可保存')
  assert.ok((await rule.innerText()).includes('请为非标科目选择纳入类别'))
  await scopeSel.selectOption('其他应收款')
  assert.equal(await rule.getByRole('button', { name: '保存' }).isDisabled(), true, '未勾选确认不可保存')
  assert.ok((await rule.innerText()).includes('请先勾选确认非标科目纳入'))
  await rule.getByLabel('确认以上非标一级科目按所选类别纳入账龄').check()
  await rule.getByLabel('纳入应收票据（1121），单独列示').uncheck()
  assert.equal(await rule.getByRole('button', { name: '保存' }).isEnabled(), true)
  await rule.getByRole('button', { name: '保存' }).click()
  await mainEl().getByText('尚未计算账龄').waitFor()
  const ruleSave = (await lastAging('agingSettings')).a
  assert.deepEqual(ruleSave.subjectScope, [{ level: '6001', category: '其他应收款' }])
  assert.equal(ruleSave.includeBills, false)
  assert.ok(
    !('startDate' in ruleSave) && !('cutoffDate' in ruleSave),
    '保存规则不得提交或固化起止日期：' + JSON.stringify(ruleSave),
  )
  step('档位动态增/减；非标一级科目须选类别并显式确认后才可保存')

  // ---- 7. all:true 一次取全校验：超总行数、缺页元数据、重复身份、截断、金额非法、结果变化 ----
  await resetWorld({ calculated: true, resultId: 'r-def', completedAt: '2027-01-02 11:00:00', pending: [], records: [] })
  await emitChanged('calculate')
  await waitRows()
  const switchSheets = async () => {
    await mainEl().getByRole('button', { name: '按科目汇总' }).click()
    await mainEl().getByRole('button', { name: '按单位明细' }).click()
  }
  const defectCases = [
    ['rowId-dup', '重复行身份'],
    ['truncate', '与总数'],
    ['pages-overshoot', '超出总行数'],
    ['pages-gap', '分页元数据不连续'],
    ['pages-missing', '缺少 pages'],
    ['hasMore', '仍标记还有未返回行'],
    ['resultId', '结果编号已变化'],
    ['cutoff', '截止日不符'],
    ['count', '总数不一致'],
    ['amount-bad', '金额 closing'],
    ['key-empty', '缺少 key'],
  ]
  for (const [defect, expect] of defectCases) {
    await page.evaluate((d) => {
      window.state.defect = d
      window.state.defectView = 'parties'
    }, defect)
    await switchSheets()
    const fault = mainEl().locator('.age .fault')
    await fault.waitFor()
    const msg = await fault.innerText()
    assert.ok(msg.includes(expect), defect + ' 应报错包含“' + expect + '”，实际：' + msg)
    assert.ok(!(await mainEl().locator('.age table tbody').innerText()).includes('628,400'), '出错时不得残留旧行')
    await page.evaluate(() => {
      window.state.defect = ''
      window.state.defectView = ''
    })
    await fault.getByRole('button', { name: '知道了' }).click()
    await switchSheets()
    await waitRows()
  }
  // 大于 512 行的真实分页元数据应一次取全并接受（520 行 → 512 + 8）
  await page.evaluate(() => {
    window.state.partyCount = 520
  })
  await resetCalls()
  await switchSheets()
  await mainEl().locator('.age table tbody tr').first().waitFor()
  await page.waitForFunction(
    () => document.querySelectorAll('main.front .age table tbody tr').length === 520,
  )
  const bigCall = (await agingCalls()).filter((c) => c.op === 'aging' && c.a.view === 'parties').at(-1)
  assert.equal(bigCall.a.all, true, '应使用 all:true 一次请求整页集合')
  assert.equal(await mainEl().locator('.age .fault').count(), 0, '520行合法分页不应报错')
  assert.ok((await mainEl().locator('.age table tfoot').innerText()).includes('520 户'))
  await page.evaluate(() => {
    window.state.partyCount = 0
  })
  await switchSheets()
  await waitRows()
  step('all:true取全校验：拒绝重复行身份、截断、页间不连续、超总行数、缺元数据、金额/键异常与结果编号/截止日变化，520行合法分页通过')

  // ---- 8. 多截止日结果段切换与旧栏/原财务分析切换（历史结果保留） ----
  await resetWorld({ calculated: true, resultId: 'seg-dec', cutoff: '2026-12-31', completedAt: '2027-01-02 12:00:00' })
  await page.evaluate(() => {
    const base = {
      state: 'ready', startDate: '2023-01-01', completedAt: '2027-01-02 12:00:00',
      limitsDays: window.state.limits, includeBills: true,
      subjects: ['1122', '2202'], preview: false, pendingCount: 0, pendingAmount: '0.0000',
      exportable: true, rows: 6,
    }
    window.state.segments = {
      '2026-12-31': { ...base, resultId: 'seg-dec', cutoffDate: '2026-12-31' },
      '2026-06-30': { ...base, resultId: 'seg-jun', cutoffDate: '2026-06-30', completedAt: '2027-01-02 11:30:00' },
    }
  })
  await emitChanged('calculate')
  const segSel = mainEl().locator('.ss[data-label="结果截止日"] select')
  await segSel.waitFor()
  assert.deepEqual(await segSel.locator('option').allInnerTexts(), ['2026-12-31', '2026-06-30'])
  await resetCalls()
  await segSel.selectOption('2026-06-30')
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'aging' && c.a.view === 'status' && c.a.cutoffDate === '2026-06-30'),
  )
  await page.waitForFunction(() => window.state.cutoff === '2026-06-30' && window.state.resultId === 'seg-jun')
  await page.waitForFunction(() =>
    window.calls.some(
      (c) => c.op === 'aging' && c.a.view === 'parties' && c.a.resultId === 'seg-jun' && c.a.cutoffDate === '2026-06-30',
    ),
  )
  assert.equal(await mainEl().locator('.ss[data-label="结果截止日"] select').inputValue(), '2026-06-30')
  assert.equal(await mainEl().getByLabel('截止日', { exact: true }).inputValue(), '2026-06-30')
  assert.ok((await ageEl().innerText()).includes('已切换到截止日 2026-06-30 的结果段'))
  assert.ok(!(await calls()).includes('agingCalculate') && !(await calls()).includes('agingSettings'), '切换结果段不应重算或改动设置')
  await waitRows()
  await mainEl().locator('.ss[data-label="结果截止日"] select').selectOption('2026-12-31')
  await page.waitForFunction(() => window.state.cutoff === '2026-12-31' && window.state.resultId === 'seg-dec')
  await waitRows()
  step('多截止日结果段可切换，按段读取结果编号且不触发重算')

  // ================= 五阶桌面补正验收（真实样式、模态报错、非标回显、迟到响应与改判份额） =================
  const setViewport = async (w, h) => {
    await page.setViewportSize({ width: w, height: h })
    await page.waitForFunction(
      ([ww, hh]) => window.innerWidth === ww && window.innerHeight === hh,
      [w, h],
    )
  }
  const shotBoth = async (name, locator) => {
    if (locator) await locator.waitFor()
    // 等抽屉滑入动画结束，再截取稳定画面。
    await page.waitForTimeout(260)
    await shot(name + '_1000x640')
    await setViewport(1366, 768)
    if (locator) await locator.waitFor()
    await page.waitForTimeout(80)
    await shot(name + '_1366x768')
    await setViewport(1000, 640)
  }

  // ---- 补正1. 展开子行、来源页与南湖借/贷两行分别按方向查来源 ----
  await resetWorld({
    calculated: true, resultId: 'r-dir', completedAt: '2027-01-02 10:00:00',
    pending: [], records: [],
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await waitRows()
  const dirFoot = await mainEl().locator('.age table tfoot').innerText()
  assert.ok(
    dirFoot.includes('5 户') &&
      dirFoot.includes('借 1,546,640.00') &&
      dirFoot.includes('贷 402,000.00') &&
      !dirFoot.includes('1,948,640.00'),
    '页脚须按真实单位计 5 户且借贷分列：' + dirFoot,
  )
  const hdFold2 = mainEl()
    .locator('.age table tbody tr', { hasText: '华东机电有限公司' })
    .first()
    .locator('button.fold')
  await hdFold2.click()
  await mainEl().locator('.age table tbody tr.child').first().waitFor()
  const dirFootExpanded = await mainEl().locator('.age table tfoot').innerText()
  assert.equal(
    dirFootExpanded.replace(/\s+/g, ' ').trim(),
    dirFoot.replace(/\s+/g, ' ').trim(),
    '展开子行不得改变合计与户数',
  )
  await shotBoth('12_展开', mainEl().locator('.age table tbody tr.child').first())
  await hdFold2.click()
  await page.waitForFunction(
    () => !document.querySelector('main.front .age table tbody tr.child'),
  )
  const nhBorrow = mainEl()
    .locator('.age table tbody tr')
    .filter({ hasText: '南湖商贸有限公司' })
    .filter({ hasText: '（借）' })
  const nhCredit = mainEl()
    .locator('.age table tbody tr')
    .filter({ hasText: '南湖商贸有限公司' })
    .filter({ hasText: '（贷）' })
  assert.equal(await nhBorrow.count(), 1, '南湖借方应独立一行')
  assert.equal(await nhCredit.count(), 1, '南湖贷方应独立一行')
  await nhBorrow.locator('td.num.live').first().dblclick()
  await tab('余额来源').first().waitFor()
  await page.waitForFunction(
    () => document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent === '余额来源',
  )
  const dirCallBorrow = (await agingCalls()).filter((c) => c.op === 'aging' && c.a.view === 'sources').at(-1).a
  assert.equal(dirCallBorrow.party, '南湖商贸有限公司')
  assert.equal(dirCallBorrow.direction, '借', '借方行查来源应只带借方方向')
  assert.equal(dirCallBorrow.band, -1)
  await page.waitForFunction(
    () => (document.querySelector('main.front .aging-sub')?.innerText ?? '').includes('273,600'),
  )
  const borrowSrcText = await mainEl().locator('.aging-sub').first().innerText()
  assert.ok(
    borrowSrcText.includes('1460') &&
      borrowSrcText.includes('3–4年') &&
      !borrowSrcText.includes('1–2年'),
    '期初带入 1460 天应按与后端同口径落入 3–4 年，不得错写成 1–2 年：' +
      borrowSrcText.slice(0, 500),
  )
  await shotBoth('13_来源页', mainEl().locator('.aging-sub').first())
  await page.keyboard.press('Escape')
  await page.waitForFunction(
    () => document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent?.includes('账龄分析'),
  )
  await nhCredit.locator('td.num.live').first().dblclick()
  await tab('余额来源').first().waitFor()
  await page.waitForFunction(
    () => document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent === '余额来源',
  )
  const dirCallCredit = (await agingCalls()).filter((c) => c.op === 'aging' && c.a.view === 'sources').at(-1).a
  assert.equal(dirCallCredit.party, '南湖商贸有限公司')
  assert.equal(dirCallCredit.direction, '贷', '贷方行查来源应只带贷方方向')
  await page.waitForFunction(
    () => (document.querySelector('main.front .aging-sub')?.innerText ?? '').includes('86,000'),
  )
  await page.keyboard.press('Escape')
  await waitRows()
  const bothRowsText = await mainEl().locator('.age table tbody').innerText()
  assert.ok(
    bothRowsText.includes('（借）') &&
      bothRowsText.includes('273,600.00') &&
      bothRowsText.includes('（贷）') &&
      bothRowsText.includes('86,000.00'),
    '分别查来源返回后借贷两行仍完整保留整行余额',
  )
  step('按单位展开与来源页截图；南湖借/贷两行分别按方向查来源且整行保留')

  // ---- 补正2. 结果被新结果替换时关闭旧余额来源页签 ----
  await resetWorld({
    calculated: true, resultId: 'r-old-src', completedAt: '2027-01-02 10:00:00',
    pending: [], records: [],
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await waitRows()
  await mainEl()
    .locator('.age table tbody tr', { hasText: '华东机电有限公司' })
    .first()
    .locator('button.name')
    .dblclick()
  await tab('余额来源').first().waitFor()
  await page.waitForFunction(
    () =>
      document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent === '余额来源' &&
      window.calls.some((c) => c.op === 'aging' && c.a.view === 'sources' && c.a.resultId === 'r-old-src'),
  )
  await resetCalls()
  await tab('账龄分析').first().click()
  await mainEl().getByRole('button', { name: '重新计算' }).click()
  await page.waitForFunction(
    () => ![...document.querySelectorAll('.book-tabs [role="tab"]')].some((t) => t.textContent === '余额来源'),
    undefined,
    { timeout: 8000 },
  )
  await page.waitForFunction(
    () => document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent?.includes('账龄分析'),
  )
  const replacedId = await page.evaluate(() => window.state.resultId)
  assert.ok(replacedId && replacedId !== 'r-old-src', '同条件重算应产生新结果编号')
  await waitRows()
  const staleSourceCalls = (await agingCalls()).filter(
    (c) => c.op === 'aging' && c.a.view === 'sources' && c.a.resultId === replacedId,
  )
  assert.equal(staleSourceCalls.length, 0, '结果替换后不得用旧来源载荷查询新结果')
  step('结果被新结果替换时关闭旧余额来源页签且不再用旧载荷查询')

  // ---- 补正3. 迟到状态与迟到子行不得覆盖新状态/新筛选 ----
  await resetWorld({
    calculated: true, resultId: 'r-stale', completedAt: '旧完成时间 08:00:00',
    pending: [], records: [],
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await waitRows()
  await resetCalls()
  await page.evaluate(() => window.holdAfter('aging:status'))
  await emitChanged('settings')
  await page.waitForFunction(() => window.afterGates['aging:status']?.used === true)
  await page.evaluate(() => {
    window.state.resultId = 'r-fresh'
    window.state.completedAt = '新完成时间 09:00:00'
  })
  await resetCalls()
  await emitChanged('calculate')
  await page.waitForFunction(
    () => (document.querySelector('main.front .age')?.innerText ?? '').includes('新完成时间 09:00:00'),
  )
  await page.evaluate(() => window.releaseAfter('aging:status'))
  await page.waitForTimeout(150)
  const staleText = await mainEl().innerText()
  assert.ok(
    staleText.includes('新完成时间 09:00:00') && !staleText.includes('旧完成时间'),
    '较早发出的旧状态迟到后不得覆盖新状态',
  )
  assert.ok(staleText.includes('华东机电有限公司'), '迟到旧状态不得清掉当前有效行')

  await resetWorld({
    calculated: true, resultId: 'r-kids', completedAt: '2027-01-02 10:00:00',
    pending: [], records: [],
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await waitRows()
  await resetCalls()
  await page.evaluate(() => window.holdAfter('aging:subjects'))
  const nhFold2 = mainEl()
    .locator('.age table tbody tr', { hasText: '南湖商贸有限公司' })
    .first()
    .locator('button.fold')
  await nhFold2.click()
  await page.waitForFunction(() => window.afterGates['aging:subjects']?.used === true)
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('1122')
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'aging' && c.a.view === 'parties' && c.a.code === '1122'),
  )
  await page.waitForFunction(() => {
    const t = document.querySelector('main.front .age table tbody')
    return t && t.innerText.includes('华东机电有限公司') && t.innerText.includes('南湖商贸有限公司')
  })
  await page.evaluate(() => window.releaseAfter('aging:subjects'))
  await page.waitForTimeout(200)
  const lateKids = await page.evaluate(() => ({
    childRows: document.querySelectorAll('main.front .age table tbody tr.child').length,
    childText: [...document.querySelectorAll('main.front .age table tbody tr.child')].map((e) => e.innerText).join('|'),
    expanded: [...document.querySelectorAll('main.front .age table tbody button.fold')].map((e) => e.getAttribute('aria-expanded')),
  }))
  assert.equal(lateKids.childRows, 0, '迟到的旧子行响应不得写入新筛选：' + JSON.stringify(lateKids))
  assert.ok(lateKids.expanded.length > 0 && lateKids.expanded.every((v) => v === 'false'), '迟到子行不得把新视图的行展开')
  step('旧状态与旧子行响应迟到均被丢弃，不覆盖新状态、不清掉新行、不污染新筛选')

  // ---- 补正4. 多截止日分段预览/可导出标志与界面提示随结果段切换 ----
  await resetWorld({
    calculated: true, resultId: 'seg-prev-dec', cutoff: '2026-12-31',
    completedAt: '2027-01-02 12:00:00', pending: [pTransfer], records: [],
  })
  await page.evaluate(() => {
    const base = {
      state: 'ready', startDate: '2023-01-01', completedAt: '2027-01-02 12:00:00',
      limitsDays: window.state.limits, includeBills: true, subjects: ['1122', '2202'],
      preview: false, pendingCount: 0, pendingAmount: '0.0000', exportable: true, rows: 6,
    }
    window.state.segments = {
      '2026-12-31': {
        ...base, resultId: 'seg-prev-dec', cutoffDate: '2026-12-31',
        preview: true, pendingCount: 1, pendingAmount: '86000.0000', exportable: false,
      },
      '2026-06-30': {
        ...base, resultId: 'seg-prev-jun', cutoffDate: '2026-06-30',
        completedAt: '2027-01-02 11:30:00',
      },
    }
  })
  await emitChanged('calculate')
  await waitRows()
  const segPreviewText = await ageEl().innerText()
  assert.ok(
    segPreviewText.includes('核查预览 · 待核实影响金额') && segPreviewText.includes('86,000.00'),
    '后段为核查预览时应显示待核实影响金额：' + segPreviewText.slice(0, 240),
  )
  const segSel2 = mainEl().locator('.ss[data-label="结果截止日"] select')
  assert.deepEqual(await segSel2.locator('option').allInnerTexts(), ['2026-12-31', '2026-06-30'])
  await segSel2.selectOption('2026-06-30')
  await page.waitForFunction(
    () => window.state.resultId === 'seg-prev-jun' && window.state.cutoff === '2026-06-30',
  )
  await page.waitForFunction(
    () => !(document.querySelector('main.front .age .band')?.innerText ?? '').includes('核查预览'),
  )
  assert.ok(
    !(await mainEl().innerText()).includes('核查预览 · 待核实影响金额'),
    '前段已可导出时不应显示核查预览提示',
  )
  await waitRows()
  await segSel2.selectOption('2026-12-31')
  await page.waitForFunction(() => window.state.resultId === 'seg-prev-dec')
  await page.waitForFunction(
    () => (document.querySelector('main.front .age .band')?.innerText ?? '').includes('核查预览'),
  )
  assert.equal(await mainEl().getByLabel('截止日', { exact: true }).inputValue(), '2026-12-31')
  step('多截止日分段真实预览/可导出标志生效，切换结果段时核查预览提示随之切换')

  // ---- 补正4b. 导出范围提示、筛选无关、一次点击导出与无待核阻断预览提示 ----
  await resetWorld({
    calculated: true, resultId: 'scope-dec', cutoff: '2026-12-31', startDate: '2023-01-01',
    completedAt: '2027-01-02 12:00:00', pending: [], records: [], bills: true,
    scope: [{ level: '1122', category: '应收账款' }],
  })
  await page.evaluate(() => {
    const base = {
      state: 'ready', startDate: '2023-01-01', completedAt: '2027-01-02 12:00:00',
      limitsDays: window.state.limits, includeBills: true, subjects: ['1122', '2202'],
      subjectScope: [{ level: '1122', category: '应收账款' }],
      preview: false, pendingCount: 0, pendingAmount: '0.0000', exportable: true, rows: 6,
    }
    window.state.segments = {
      '2026-06-30': { ...base, resultId: 'scope-jun', cutoffDate: '2026-06-30' },
      '2026-12-31': { ...base, resultId: 'scope-dec', cutoffDate: '2026-12-31' },
    }
  })
  await emitChanged('calculate')
  await page.waitForFunction(() => {
    const t = document.querySelector('main.front .age [aria-label="导出范围"]')?.innerText ?? ''
    return t.includes('2026-06-30') && t.includes('2026-12-31') && t.includes('每期一张结果页')
  })
  if ((await mainEl().getByRole('button', { name: '按单位明细' }).getAttribute('aria-pressed')) !== 'true')
    await mainEl().getByRole('button', { name: '按单位明细' }).click()
  await waitRows()
  const scopeHintText = await mainEl().locator('[aria-label="导出范围"]').innerText()
  for (const part of [
    '整份已保存结果', '不随当前筛选或搜索缩小', '与筛选无关',
    '起止日：2023-01-01 至 2026-12-31',
    '截止日列表（共 2 期）：', '2026-06-30', '2026-12-31', '每期一张结果页',
    '期初依据：指定日期', '科目范围：1122 应收账款',
    '含票据：是（含应收票据）', '预览状态：正式结果',
  ]) assert.ok(scopeHintText.includes(part), '导出范围提示缺少“' + part + '”：' + scopeHintText)
  // 当前筛选（科目与搜索）不改变导出范围提示，也不进入导出请求参数。
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('1122')
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'aging' && c.a.view === 'parties' && c.a.code === '1122'),
  )
  await mainEl().getByLabel('搜索往来单位').fill('华东')
  await page.waitForFunction(() =>
    (document.querySelector('main.front .age table tbody')?.innerText ?? '').includes('华东'),
  )
  const filteredScopeHint = await mainEl().locator('[aria-label="导出范围"]').innerText()
  assert.equal(filteredScopeHint, scopeHintText, '筛选/搜索不应缩小或改写导出范围提示')
  await resetCalls()
  await mainEl().getByRole('button', { name: '导出 XLSX' }).click()
  await page.waitForFunction(() => window.calls.some((c) => c.op === 'agingExport'))
  const scopeExports = (await agingCalls()).filter((c) => c.op === 'agingExport')
  assert.equal(scopeExports.length, 1, '一次点击直接发起导出，不增加额外确认步骤')
  assert.equal(scopeExports[0].a.resultId, 'scope-dec')
  assert.equal(scopeExports[0].a.cutoffDate, '2026-12-31')
  assert.equal(scopeExports[0].a.code, undefined)
  assert.equal(scopeExports[0].a.search, undefined)
  step('导出前明确完整范围（多截止日列表/含票据/预览/期初依据/起止日/科目范围/与筛选无关），一次点击直接导出')

  // 无待核但存在预览阻断项：如实提示阻断，不显示误导的“待核实影响金额 0”。
  await resetWorld({
    calculated: true, resultId: 'block-1', cutoff: '2026-01-31', startDate: '2026-01-01',
    completedAt: '2027-01-02 12:00:00', pending: [], records: [], blockPreview: true, bills: false,
  })
  await emitChanged('calculate')
  await page.waitForFunction(() => {
    const t = document.querySelector('main.front .age [aria-label="导出范围"]')?.innerText ?? ''
    return t.includes('存在核对阻断项') && t.includes('2026-01-31')
  })
  const blockHint = await mainEl().locator('[aria-label="导出范围"]').innerText()
  const blockBand = await ageEl().locator('.band').first().innerText()
  assert.ok(blockHint.includes('预览状态：核查预览（存在核对阻断项，仅作预览稿，非正式结果）'), blockHint)
  assert.ok(blockHint.includes('不含应收票据'), blockHint)
  assert.ok(!blockHint.includes('影响金额') && !blockHint.includes('待核实影响金额'), blockHint)
  assert.ok(blockBand.includes('核查预览 · 存在核对阻断项'), blockBand)
  assert.ok(!blockBand.includes('待核实影响金额'), '无待核阻断时不得显示待核实影响金额：' + blockBand)
  const blockAll = await ageEl().innerText()
  assert.ok(!/待核(?:实)?影响(?:金)?额\s*0/.test(blockAll), '不得显示误导的待核影响额 0：' + blockAll.slice(0, 300))
  await resetCalls()
  await mainEl().getByRole('button', { name: '导出 XLSX' }).click()
  await page.waitForFunction(() => window.calls.some((c) => c.op === 'agingExport'))
  const blockExports = (await agingCalls()).filter((c) => c.op === 'agingExport')
  assert.equal(blockExports.length, 1, '预览阻断结果仍可一次点击导出预览稿')
  assert.equal(blockExports[0].a.resultId, 'block-1')
  step('无待核但存在预览阻断项时如实提示阻断，不显示待核实影响金额 0，仍可导出预览稿')

  // ---- 补正5. 模态内报错：规则、期初、核实均提示失败且不丢已填输入 ----
  await resetWorld({ startDate: '2024-01-01', cutoff: '2026-02-20' })
  await emitChanged()
  await gotoAgingTab()
  await mainEl().getByText('尚未计算账龄').waitFor()
  assert.ok(
    (await mainEl().innerText()).includes('按 2024-01-01 日初余额起算，截止 2026-02-20'),
    '未手选日期应跟随最新默认起止',
  )
  assert.equal(await mainEl().getByLabel('起算日', { exact: true }).inputValue(), '2024-01-01')
  assert.equal(await mainEl().getByLabel('截止日', { exact: true }).inputValue(), '2026-02-20')
  await mainEl().getByRole('button', { name: '计算规则' }).click()
  let rule2 = page.locator('dialog[aria-label="计算规则"]')
  await rule2.waitFor()
  await shotBoth('16_规则', rule2)
  await rule2.getByLabel('添加非标科目').selectOption('6001')
  await rule2.getByLabel('6001 纳入类别').selectOption('其他应收款')
  await rule2.getByLabel('确认以上非标一级科目按所选类别纳入账龄').check()
  await rule2.getByLabel('第2档上限').fill('700')
  await page.evaluate(() => {
    window.state.settingsError = '规则保存失败：模拟只读'
  })
  await rule2.getByRole('button', { name: '保存' }).click()
  await rule2.locator('.fault[role="alert"]').waitFor()
  assert.ok((await rule2.locator('.fault[role="alert"]').innerText()).includes('规则保存失败'))
  assert.equal(await rule2.isVisible(), true, '规则保存失败后抽屉应保持打开')
  assert.equal(await rule2.getByLabel('第2档上限').inputValue(), '700', '失败后档位输入应保留')
  assert.equal(await rule2.getByLabel('6001 纳入类别').inputValue(), '其他应收款', '失败后非标类别应保留')
  assert.equal(
    await rule2.getByLabel('确认以上非标一级科目按所选类别纳入账龄').isChecked(),
    true,
    '失败后非标确认勾选应保留',
  )
  await page.evaluate(() => {
    window.state.settingsError = ''
  })
  await rule2.getByRole('button', { name: '保存' }).click()
  await mainEl().getByText('尚未计算账龄').waitFor()
  const saveR1 = (await lastAging('agingSettings')).a
  assert.deepEqual(saveR1.limitsDays, [365, 700, 1095, 1460, 1825])
  assert.deepEqual(saveR1.subjectScope, [{ level: '6001', category: '其他应收款' }])
  assert.ok(!('startDate' in saveR1) && !('cutoffDate' in saveR1), '保存规则不应固化日期')
  assert.equal(await mainEl().getByLabel('起算日', { exact: true }).inputValue(), '2024-01-01')
  assert.equal(await mainEl().getByLabel('截止日', { exact: true }).inputValue(), '2026-02-20')
  // 已保存非标科目回显；追加另一非标科目不得覆盖原范围
  await mainEl().getByRole('button', { name: '计算规则' }).click()
  rule2 = page.locator('dialog[aria-label="计算规则"]')
  await rule2.waitFor()
  assert.equal(await rule2.getByLabel('6001 纳入类别').inputValue(), '其他应收款', '已保存非标科目应回显类别')
  const addOpts = await rule2
    .getByLabel('添加非标科目')
    .locator('option')
    .evaluateAll((opts) => opts.map((o) => o.value))
  assert.ok(addOpts.includes('1002'), '未纳入的 1002 应可继续追加：' + addOpts.join(','))
  await rule2.getByLabel('添加非标科目').selectOption('1002')
  await rule2.getByLabel('1002 纳入类别').selectOption('其他应付款')
  await rule2.getByLabel('确认以上非标一级科目按所选类别纳入账龄').check()
  assert.equal(await rule2.getByLabel('6001 纳入类别').inputValue(), '其他应收款', '追加时原非标科目不得丢失')
  await rule2.getByRole('button', { name: '保存' }).click()
  await mainEl().getByText('尚未计算账龄').waitFor()
  const saveR2 = (await lastAging('agingSettings')).a
  assert.deepEqual(
    saveR2.subjectScope,
    [
      { level: '6001', category: '其他应收款' },
      { level: '1002', category: '其他应付款' },
    ],
    '追加非标科目应按完整名单保存，不丢已选范围',
  )
  assert.ok(!('startDate' in saveR2) && !('cutoffDate' in saveR2), '追加非标后保存仍不得固化日期')
  await calcAndWait()
  const subjOpts = await mainEl()
    .locator('.ss[data-label="科目范围"] select')
    .locator('option')
    .evaluateAll((opts) => opts.map((o) => o.value))
  assert.ok(
    subjOpts.includes('6001') && subjOpts.includes('1002'),
    '科目范围下拉应含已保存非标科目：' + subjOpts.join(','),
  )
  step('规则/非标：失败提示留在抽屉且输入不丢，已选范围回显、追加不覆盖，科目范围含非标码')

  await ageEl().getByLabel('搜索往来单位').fill('')
  await ageEl().getByLabel('科目范围').selectOption('')
  await resetWorld({worldLines:[
    {name:'往来甲',code:'1221',rawCode:'113101',rawName:'往来明细',dir:'借',closing:'80',bands:['80','0','0','0','0','0'],opening:'0'},
    {name:'往来甲',code:'1221',rawCode:'122101',rawName:'其他保证金',dir:'借',closing:'30',bands:['30','0','0','0','0','0'],opening:'0'},
  ]})
  await emitChanged()
  await ageEl().getByText('尚未计算账龄').waitFor()
  await ageEl().getByRole('button', { name: '计算规则' }).click()
  const scopeRule = page.locator('dialog[aria-label="计算规则"]')
  await scopeRule.getByLabel('添加非标科目').selectOption('1131')
  await scopeRule.getByLabel('1131 纳入类别').selectOption('其他应收款')
  await scopeRule.getByLabel('确认以上非标一级科目按所选类别纳入账龄').check()
  await scopeRule.getByRole('button', { name: '保存' }).click()
  await scopeRule.waitFor({state:'hidden'})
  assert.deepEqual((await lastAging('agingSettings')).a.subjectScope, [{level:'1131',category:'其他应收款'}])
  await ageEl().getByRole('button', {name:'计算账龄',exact:true}).first().click()
  await waitRows('往来甲')
  await resetCalls()
  const scopeSelect = ageEl().getByLabel('科目范围')
  await scopeSelect.selectOption('1131')
  await ageEl().locator('tbody td.num').filter({hasText:/^80\.00$/}).first().waitFor()
  await ageEl().getByRole('button',{name:'展开 往来甲 借'}).click()
  const scopeChild = ageEl().locator('tr.child')
  await scopeChild.waitFor()
  assert.match(await scopeChild.innerText(), /1221\s+其他应收款/)
  assert.equal(await scopeSelect.inputValue(), '1131')
  assert.equal(await ageEl().locator('.fault').count(), 0)
  await scopeChild.locator('button.name').dblclick()
  const scopeSource = mainEl().locator('.aging-sub')
  await page.waitForFunction(() => window.calls.some(c => c.op === 'aging' && c.a.view === 'sources'))
  for (const view of ['parties','subjects','sources']) {
    const requests = (await agingCalls()).filter(c => c.op === 'aging' && c.a.view === view)
    assert.ok(requests.length && requests.every(c => c.a.code === '1131'), view + ' 必须保留非标一级码 1131')
  }
  await scopeSource.locator('tbody tr').first().waitFor()
  assert.equal(await scopeSource.locator('tbody tr').count(), 1)
  assert.match(await scopeSource.locator('tbody').innerText(), /113101\s+往来明细/)
  assert.equal(await scopeSource.locator('.fault').count(), 0)
  await scopeSource.getByRole('button', {name:'返回账龄分析'}).click()
  assert.equal(await scopeSelect.inputValue(), '1131')
  await scopeSelect.selectOption('')
  step('声明非标 1131 后按单位、展开科目及联查来源均保留原筛选，不混入同类其他余额')

  // ---- 补正6. 手选日期仅提交该日期；默认日期不因保存规则或期初被固化 ----
  await resetWorld({ startDate: '2024-01-01', cutoff: '2026-02-20' })
  await emitChanged()
  await gotoAgingTab()
  await mainEl().getByText('尚未计算账龄').waitFor()
  await resetCalls()
  await mainEl().getByLabel('起算日', { exact: true }).fill('2025-01-01')
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'agingSettings' && c.a.startDate === '2025-01-01'),
  )
  const pickStart = (await lastAging('agingSettings')).a
  assert.equal(pickStart.save, true)
  assert.equal(pickStart.startDate, '2025-01-01')
  assert.ok(!('cutoffDate' in pickStart), '手选起算日不得连带提交截止日')
  await page.waitForFunction(() =>
    (document.querySelector('main.front .age')?.innerText ?? '').includes('按 2025-01-01 日初余额起算，截止 2026-02-20'),
  )
  assert.equal(await mainEl().getByLabel('起算日', { exact: true }).inputValue(), '2025-01-01')
  assert.equal(await mainEl().getByLabel('截止日', { exact: true }).inputValue(), '2026-02-20')
  step('手选起算日仅提交起算日，截止日保持默认；默认日期不被规则/期初保存固化')

  // ---- 补正7. 期初未套用原因可见；保存/导入失败在模态内提示且保留已填分档 ----
  await resetWorld({
    openingWarnings: ['期初分配 1122 华东机电有限公司 属起算日 2026-01-01，当前查看 2026-02-01，未套用'],
  })
  await emitChanged()
  await gotoAgingTab()
  await mainEl().getByText('尚未计算账龄').waitFor()
  await mainEl().getByRole('button', { name: '期初账龄设置' }).click()
  let od3 = page.locator('dialog[aria-label="期初账龄设置"]')
  await od3.waitFor()
  await page.waitForFunction(() =>
    (document.querySelector('dialog[aria-label="期初账龄设置"]')?.innerText ?? '').includes('未套用'),
  )
  assert.ok(
    (await od3.innerText()).includes('期初分配 1122 华东机电有限公司 属起算日 2026-01-01，当前查看 2026-02-01，未套用'),
    '期初条件不一致时应显示未套用原因',
  )
  await shotBoth('17_期初', od3)
  const odButtons = await page.evaluate(() => {
    const dlg = document.querySelector('dialog[aria-label="期初账龄设置"]')
    if (!dlg) return null
    const r = dlg.getBoundingClientRect()
    const out = {}
    for (const btn of dlg.querySelectorAll('.operations button')) {
      const name = btn.textContent.replace(/\s+/g, ' ').trim()
      const b = btn.getBoundingClientRect()
      out[name] = {
        top: Math.round(b.top), bottom: Math.round(b.bottom), left: Math.round(b.left), right: Math.round(b.right),
        visible:
          b.width > 0 && b.height > 0 && b.top >= 0 && b.left >= 0 &&
          b.bottom <= window.innerHeight + 0.5 && b.right <= window.innerWidth + 0.5,
        disabled: btn.disabled,
      }
    }
    return {
      viewport: [window.innerWidth, window.innerHeight],
      dialog: { top: Math.round(r.top), bottom: Math.round(r.bottom) },
      buttons: out,
    }
  })
  for (const name of ['下载 Excel 示例', '导入期初表', '取消', '保存设置']) {
    assert.ok(
      odButtons?.buttons?.[name]?.visible,
      '1000×640 下期初弹窗底部按钮「' + name + '」须完整可见可用：' + JSON.stringify(odButtons),
    )
  }
  assert.equal(odButtons?.buttons?.['保存设置']?.disabled, false, '期初弹窗保存按钮在按钮可见时应可用')
  await od3.getByLabel('华东机电有限公司 1年以内金额').fill('400000')
  await od3.getByLabel('华东机电有限公司 1–2年金额').fill('228400')
  assert.equal(await od3.getByRole('button', { name: '保存设置' }).isEnabled(), true)
  await page.evaluate(() => {
    window.state.settingsError = '期初保存失败：模拟只读'
  })
  await od3.getByRole('button', { name: '保存设置' }).click()
  const odFault = od3.locator('.fault[role="alert"]').filter({ hasText: '期初保存失败' })
  await odFault.waitFor()
  assert.equal(await od3.isVisible(), true, '期初保存失败后弹窗应保持打开')
  assert.equal(await od3.getByLabel('华东机电有限公司 1年以内金额').inputValue(), '400000', '失败后已填分档应保留')
  assert.equal(await od3.getByLabel('华东机电有限公司 1–2年金额').inputValue(), '228400', '失败后已填分档应保留')
  await page.evaluate(() => {
    window.state.settingsError = ''
    window.state.importError = '导入失败：期初表.xlsx 第3行 日期无法识别'
  })
  await od3.getByRole('button', { name: '导入期初表' }).click()
  await od3.locator('.fault[role="alert"]').filter({ hasText: '导入失败' }).waitFor()
  assert.ok((await od3.innerText()).includes('导入失败：期初表.xlsx 第3行 日期无法识别'))
  assert.equal(await od3.getByLabel('华东机电有限公司 1年以内金额').inputValue(), '400000', '导入失败不得清掉已填分档')
  assert.equal(await od3.getByLabel('华东机电有限公司 1–2年金额').inputValue(), '228400')
  await page.evaluate(() => {
    window.state.importError = ''
  })
  await od3.getByRole('button', { name: '保存设置' }).click()
  await od3.waitFor({ state: 'detached' })
  const saveOpening3 = (await lastAging('agingSettings')).a
  const hdSent3 = saveOpening3.opening.find((r) => r.party === '华东机电有限公司')
  assert.deepEqual(hdSent3.bands, ['400000', '228400', '0', '0', '0', '0'])
  assert.ok(!('startDate' in saveOpening3) && !('cutoffDate' in saveOpening3), '期初保存不得固化日期')
  step('期初显示未套用原因；保存/导入失败在模态内提示且不丢已填分档')

  // ---- 补正8. 无结果仍可回看原记录双方凭证/原额度并改判；失败提示留在核实抽屉且输入不丢 ----
  await resetWorld({
    calculated: true, resultId: 'r-rfail', completedAt: '2027-01-02 10:00:00',
    pending: [{
      id: 't-fail', from: '东润商贸有限公司', to: '南湖商贸有限公司', code: '1122', codeName: '应收账款',
      amount: '5000', date: '2026-07-06', voucherTo: '转-026', voucherToKey: '[202607,"转","026"]',
      originalDate: '2024-04-22', originalVoucher: '记-102', originalKey: '[202404,"记","102"]',
      share: '5000', basis: '保存失败测试事项',
    }],
    records: [],
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await waitRows()
  await mainEl().getByRole('button', { name: '待核实 1' }).click()
  const rvFail = page.locator('dialog[aria-label="核对转户"]')
  await rvFail.waitFor()
  const fFail = rvFail.locator('fieldset[data-kind="转户确认"]')
  await fFail.locator('label.choice', { hasText: '按新款计龄' }).locator('input[type=radio]').check()
  await fFail.getByLabel('依据').fill('失败前的依据')
  await fFail.getByLabel('核实金额').fill('1234')
  await page.evaluate(() => {
    window.state.reviewError = '保存核实失败：模拟写入失败'
  })
  await fFail.getByRole('button', { name: '保存判断' }).click()
  await rvFail.locator('.fault[role="alert"]').waitFor()
  assert.ok((await rvFail.locator('.fault[role="alert"]').innerText()).includes('保存核实失败'))
  assert.equal(await rvFail.isVisible(), true, '核实保存失败后抽屉应保持打开')
  assert.equal(await fFail.getByLabel('依据').inputValue(), '失败前的依据', '失败后依据应保留')
  assert.equal(await fFail.getByLabel('核实金额').inputValue(), '1234', '失败后金额应保留')
  assert.equal(
    await fFail.locator('label.choice', { hasText: '按新款计龄' }).locator('input[type=radio]').isChecked(),
    true,
    '失败后判断选择应保留',
  )
  assert.equal(await page.evaluate(() => window.state.pending.length), 1, '保存失败不得移除待办')
  assert.equal(await page.evaluate(() => window.state.calculated), true, '保存失败不得清空原结果')
  await page.evaluate(() => {
    window.state.reviewError = ''
  })
  await fFail.getByRole('button', { name: '保存判断' }).click()
  await page.waitForFunction(() => window.state.pending.length === 0)
  await page.waitForFunction(() => !document.querySelector('dialog[aria-label="核对转户"]'))
  const callFail2 = (await lastAging('agingReview')).a
  assert.equal(callFail2.decision, '按新款计龄')
  assert.equal(callFail2.amount, '1234')

  const recU = {
    id: 't-100', time: '2027-01-02 09:00:00', object: '东润商贸有限公司',
    from: '东润商贸有限公司', to: '南湖商贸有限公司', code: '1122', codeName: '应收账款',
    amount: '40.0000', originalAmount: '100.0000', share: '100.0000',
    date: '2025-06-01', voucherTo: '转-026', voucherToKey: '[202506,"转","026"]',
    originalDate: '2025-06-01', originalVoucher: '记-102', originalKey: '[202506,"记","102"]',
    decision: '承接原款', basis: '首次核实依据', status: '有效',
  }
  await resetWorld({ calculated: false, resultId: null, pending: [], records: [recU], completedAt: '' })
  await emitChanged()
  await nav('账龄核实记录').click()
  await tab('账龄核实记录').first().click()
  const recordRow = mainEl()
    .locator('table')
    .first()
    .locator('tbody tr', { hasText: '东润商贸有限公司' })
    .first()
  await recordRow.waitFor()
  const recPageText = await mainEl().innerText()
  assert.ok(recPageText.includes('待核实 0 项') && recPageText.includes('记录 1 条'), '无结果时核实记录仍可回看')
  assert.ok(recPageText.includes('40.00') && recPageText.includes('承接原款'), '记录应显示已确认额度与原判断')
  await shotBoth('14_核实记录_无结果', mainEl().locator('.aging-sub').first())
  await recordRow.getByRole('button', { name: '改判' }).click()
  const rvU = page.locator('dialog[aria-label="改判"]')
  await rvU.waitFor()
  const rvUText = await rvU.innerText()
  for (const [frag, label] of [
    ['东润商贸有限公司', '原记录对象'],
    ['南湖商贸有限公司', '转入方'],
    ['转-026', '转入凭证'],
    ['记-102', '原始凭证'],
    ['原判断：承接原款', '原判断'],
    ['原依据：首次核实依据', '原依据'],
    ['本次确认 40.0000 元，原始可承接份额 100.0000 元（改判仍按原份额核对）', '原份额提示'],
    ['沿用原挂账日 2025-06-01', '原挂账日'],
  ])
    assert.ok(rvUText.includes(frag), '改判模态应显示' + label + '：' + frag)
  await shotBoth('15_核实改判_无结果', rvU)
  await rvU.getByLabel('核实金额').fill('120')
  assert.equal(await rvU.getByRole('button', { name: '保存判断' }).isDisabled(), true, '超过原始份额 120 不得保存')
  assert.ok((await rvU.innerText()).includes('核实金额不能超过可承接份额 100.0000'))
  await rvU.getByLabel('核实金额').fill('60')
  assert.equal(await rvU.getByRole('button', { name: '保存判断' }).isEnabled(), true, '按原始份额 100 核，改 60 应可保存')
  await rvU.locator('label.choice', { hasText: '按新款计龄' }).locator('input[type=radio]').check()
  await rvU.getByLabel('依据').fill('二次核实按转入日计龄')
  await resetCalls()
  await rvU.getByRole('button', { name: '保存判断' }).click()
  await page.waitForFunction(() =>
    window.state.records.some((r) => r.amount === '60' && r.decision === '按新款计龄'),
  )
  await page.waitForFunction(() => !document.querySelector('dialog[aria-label="改判"]'))
  await page.waitForFunction(() =>
    (document.querySelector('main.front')?.innerText ?? '').includes('上次：承接原款'),
  )
  const callReU = (await lastAging('agingReview')).a
  assert.equal(callReU.id, 't-100')
  assert.equal(callReU.amount, '60')
  assert.equal(callReU.decision, '按新款计龄')
  const recAfterText = await mainEl().innerText()
  assert.ok(
    recAfterText.includes('60.00') && recAfterText.includes('上次：承接原款'),
    '改判后记录应显示 60 元与上次判断：' + recAfterText.slice(0, 260),
  )
  assert.equal(await page.evaluate(() => window.state.calculated), false, '无结果改判不应伪造已计算状态')
  assert.ok(!(await calls()).includes('agingCalculate'), '无结果改判不应触发计算')
  step('核实模态失败保留输入；无结果可回看原记录双方凭证/原额度，100 中已确认 40 改 60 按原份额核并留上次判断')

  // ---- 补正9. 多行候选不默认取前两行、不消失；旧 meta 失效提示不冒充 0 待办 ----
  const pMulti = {
    id: '凭证:2026-07-06:2:12', from: '', to: '', code: '1221', codeName: '', amount: '600.00',
    date: '', voucherTo: '', voucherToKey: '', originalDate: '', originalVoucher: '', originalKey: '',
    share: '600.00', basis: '债权转让多行候选需核实', rowCount: 3, needsPair: true,
    rows: [
      { row: 11, date: '2026-07-06', voucher: '记-2', voucherKey: '[202607,"记","2"]', party: '甲', code: '1122', codeName: '应收账款', direction: '贷', amount: '600.0000' },
      { row: 12, date: '2026-07-06', voucher: '记-2', voucherKey: '[202607,"记","2"]', party: '乙', code: '1221', codeName: '其他应收款', direction: '借', amount: '400.0000' },
      { row: 13, date: '2026-07-06', voucher: '记-2', voucherKey: '[202607,"记","2"]', party: '丙', code: '1221', codeName: '其他应收款', direction: '借', amount: '200.0000' },
    ],
  }
  const pTwo = {
    id: 't-two', from: '东润商贸有限公司', to: '南湖商贸有限公司', code: '1122', codeName: '应收账款',
    amount: '500', date: '2026-07-06', voucherTo: '转-026', voucherToKey: '[202607,"转","026"]',
    originalDate: '2024-04-22', originalVoucher: '记-102', originalKey: '[202404,"记","102"]',
    share: '500', basis: '两行候选保留测试', rowCount: 2, needsPair: false,
  }
  await resetWorld({
    calculated: true, resultId: 'r-multi', completedAt: '2027-01-02 10:00:00',
    pending: [pMulti, pTwo], records: [], pendingAmount: '1100.00',
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await waitRows()
  await mainEl().getByRole('button', { name: '待核实 2' }).click()
  const rvMulti = page.locator('dialog[aria-label="核对转户"]')
  await rvMulti.waitFor()
  const fsMulti = rvMulti.locator('fieldset', { has: page.locator('.pair-rows') })
  assert.equal(await fsMulti.count(), 1, '多行候选应展示逐行原始凭证与明确选择区域')
  const multiText = await fsMulti.innerText()
  assert.ok(multiText.includes('多行候选（共 3 行原始账行，需核实）'), '多行候选须标注共 3 行并标记需核实：' + multiText)
  assert.equal(await fsMulti.locator('.candidate-row').count(), 3, '三行候选应逐行列出全部原始账行')
  const candTexts = await fsMulti.locator('.candidate-row').allInnerTexts()
  for (const [frag, why] of [
    ['需核实', '需核实标记'],
    ['记-2', '原始凭证'],
    ['2026-07-06', '日期'],
    ['甲', '转出方'],
    ['丙', '转入方'],
    ['贷', '借方/贷方方向'],
  ])
    assert.ok(candTexts.some((t) => t.includes(frag)), '多行候选逐行原始凭证应含' + why + '：' + frag + ' / ' + JSON.stringify(candTexts))
  assert.equal(await fsMulti.getByLabel('转出原账行').locator('option').count(), 4, '转出原账行选择须含占位与 3 行原始行')
  assert.equal(await fsMulti.getByLabel('转入原账行').locator('option').count(), 4, '转入原账行选择须含占位与 3 行原始行')
  await fsMulti.locator('label.choice', { hasText: '承接原款' }).locator('input[type=radio]').check()
  await fsMulti.getByLabel('依据').fill('核对原始凭证后承接')
  assert.equal(await fsMulti.getByRole('button', { name: '保存判断' }).isDisabled(), true, '未选真实来源与目标行不得保存')
  assert.ok((await fsMulti.innerText()).includes('不能默认取前两行'), '未选行应提示不能默认取前两行')
  await fsMulti.getByLabel('转出原账行').selectOption('11')
  await fsMulti.getByLabel('转入原账行').selectOption('11')
  assert.equal(await fsMulti.getByRole('button', { name: '保存判断' }).isDisabled(), true, '转出与转入同一行不得保存')
  assert.ok((await fsMulti.innerText()).includes('不能相同'), '同行选择应提示不能相同')
  await fsMulti.getByLabel('转入原账行').selectOption('12')
  await fsMulti.getByLabel('核实金额').fill('600.00')
  assert.equal(await fsMulti.getByRole('button', { name: '保存判断' }).isEnabled(), true, '明确选择真实来源/目标后应可保存')
  await shotBoth('18_核实_多行候选', rvMulti)
  await fsMulti.getByRole('button', { name: '保存判断' }).click()
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'agingReview' && c.a.id === '凭证:2026-07-06:2:12'),
  )
  const callMulti = (await lastAging('agingReview')).a
  assert.equal(callMulti.decision, '承接原款')
  assert.equal(callMulti.sourceRow, 11, '保存须提交用户选择的转出原账行')
  assert.equal(callMulti.targetRow, 12, '保存须提交用户选择的转入原账行')
  assert.equal(callMulti.amount, '600.00')
  await page.waitForFunction(() => window.state.pending.length === 1)
  assert.equal(await page.evaluate(() => window.state.pending[0].id), 't-two', '两行候选仍保留在同批')
  await page.waitForFunction(
    () => document.querySelectorAll('dialog[aria-label="核对转户"] fieldset').length === 1,
  )
  assert.equal(await rvMulti.locator('.pair-rows').count(), 0, '普通两行候选不显示多行选择区')
  await rvMulti.getByRole('button', { name: '取消' }).click()
  await rvMulti.waitFor({ state: 'detached' })

  // 旧 meta 残留：提示失效需重算、保留历史、不冒充 0 待办；多行候选仍可见。
  await resetWorld({
    calculated: true, resultId: 'r-stale', completedAt: '2027-01-02 10:00:00',
    staleResult: true,
    staleMessage: '旧账龄计算结果已失效，需重新计算：账龄结果与当前导入历史不符（模拟残留）',
    pending: [pMulti], records: [recU], pendingAmount: '600.00',
  })
  await emitChanged('settings')
  await nav('账龄核实记录').click()
  await tab('账龄核实记录').first().click()
  await mainEl().locator('.aging-sub').first().waitFor()
  await mainEl().getByText('旧账龄结果已失效需重算', { exact: false }).first().waitFor()
  const staleRecText = await mainEl().innerText()
  assert.ok(
    staleRecText.includes('旧账龄结果已失效需重算') &&
      staleRecText.includes('可继续核对待办 1 项') &&
      staleRecText.includes('记录 1 条'),
    '失效残留标题应提示需重算并保留可续处待办与记录：' + staleRecText.slice(0, 240),
  )
  assert.ok(
    staleRecText.includes('以下 1 项为按原始凭证核对后仍可继续处理的同批待办'),
    '失效提示应说明有效待办可继续处理：' + staleRecText.slice(0, 300),
  )
  assert.ok(!staleRecText.includes('待核实 0 项'), '旧 meta 残留不得冒充 0 待办：' + staleRecText.slice(0, 240))
  assert.ok(
    staleRecText.includes('多行候选') && staleRecText.includes('共 3 行') && staleRecText.includes('需核实·多行候选'),
    '核实记录页应保留多行候选的原始凭证与需核实标记：' + staleRecText.slice(0, 600),
  )
  const staleLines = await mainEl().locator('.cand-line').allInnerTexts()
  assert.equal(staleLines.length, 3, '多行候选应逐行显示 3 条原始账行')
  assert.ok(
    staleLines.some((t) => t.includes('记-2') && t.includes('甲') && t.includes('贷')) &&
      staleLines.some((t) => t.includes('丙') && t.includes('借')),
    '多行候选逐行应保留凭证、单位与方向：' + JSON.stringify(staleLines),
  )
  assert.ok(
    staleRecText.includes('东润商贸有限公司') && staleRecText.includes('首次核实依据') && staleRecText.includes('承接原款'),
    '旧 meta 残留时人工核实历史须保留：' + staleRecText.slice(0, 400),
  )
  await shotBoth('19_核实记录_旧meta过期', mainEl().locator('.aging-sub').first())

  // 旧 meta 残留且无有效待办时同样不得显示成正常的 0 待办。
  await resetWorld({
    calculated: true, resultId: 'r-stale', completedAt: '2027-01-02 10:00:00',
    staleResult: true,
    staleMessage: '旧账龄计算结果已失效，需重新计算：账龄结果与当前导入历史不符（模拟残留）',
    pending: [], records: [recU], pendingAmount: '0.00',
  })
  await emitChanged('settings')
  await mainEl().locator('.aging-sub').first().waitFor()
  await mainEl().getByText('旧账龄结果已失效需重算', { exact: false }).first().waitFor()
  const staleZero = await mainEl().innerText()
  assert.ok(
    staleZero.includes('旧账龄结果已失效需重算') &&
      staleZero.includes('当前不能把失效结果当作 0 待办，请先重新计算账龄'),
    '残留且无待办时须说明不能当作 0 待办：' + staleZero.slice(0, 300),
  )
  assert.ok(!staleZero.includes('待核实 0 项'), '无有效待办时也不得显示为正常的待核实 0 项')
  assert.ok(staleZero.includes('记录 1 条') && staleZero.includes('首次核实依据'), '残留时历史记录仍须保留')
  step('多行候选逐行保留并须明确选择真实来源/目标后保存；旧meta失效提示需重算、保留历史且不冒充0待办')

  // ---- 9. 真实 Rust 响应回放：1025 行 all 响应、真实期初与真实 01 来源页 ----
  const realDir = process.env.AGING_REAL_DIR
  const realStatus02File = realDir + '/02_status.json'
  if (realDir && fs.existsSync(realStatus02File)) {
    const readFixture = (name) => {
      const p = realDir + '/' + name
      return fs.existsSync(p) ? JSON.parse(fs.readFileSync(p, 'utf8')) : null
    }
    const fixtures = {
      status02: JSON.parse(fs.readFileSync(realDir + '/02_status.json', 'utf8')),
      parties02: JSON.parse(fs.readFileSync(realDir + '/02_parties_all.json', 'utf8')),
      status07: JSON.parse(fs.readFileSync(realDir + '/07_status.json', 'utf8')),
      opening07: JSON.parse(fs.readFileSync(realDir + '/07_opening.json', 'utf8')),
      status05: readFixture('05_status.json'),
      status01: readFixture('01_status.json'),
      parties01: readFixture('01_parties_all.json') ?? readFixture('01_parties.json'),
      sources01: readFixture('01_sources_all.json') ?? readFixture('01_sources.json'),
    }
    const page2 = await browser.newPage()
    page2.setDefaultTimeout(12000)
    page2.on('console', (m) => m.type() === 'error' && errors.push('真实响应页:' + m.text()))
    page2.on('pageerror', (e) => errors.push('真实响应页:' + String(e)))
    await page2.route('https://aging.test/', (route) =>
      route.fulfill({ contentType: 'text/html', body: pageHtml }),
    )
    await page2.goto('https://aging.test/')
    await page2.addStyleTag({ content: appCss })
    await page2.addScriptTag({ content: appJs })
    await page2.getByRole('button', { name: '账套菜单' }).waitFor()
    await page2.waitForFunction(() => !!document.querySelector('nav .group'), undefined, { timeout: 15000 })
    await page2.evaluate((fx) => {
      window.realFx = fx
      Object.assign(window.state, {
        calculated: true, resultId: fx.status02.resultId, cutoff: fx.status02.cutoffDate,
        startDate: fx.status02.startDate, completedAt: fx.status02.completedAt,
        limits: fx.status02.limitsDays, bills: fx.status02.includeBills,
        pending: [], records: [], pendingAmount: '0.0000', realStatus: '02', realOpening: false,
      })
    }, fixtures)
    const nav2 = (name) => page2.locator('nav').getByRole('button', { name, exact: true })
    await nav2('财务分析').click()
    await nav2('账龄分析').click()
    await page2.locator('.book-tabs [role="tab"]', { hasText: '账龄分析' }).first().click()
    await page2.waitForFunction(() => {
      const t = document.querySelector('main.front .age table tbody')
      return t && t.innerText.includes('客户0001')
    }, undefined, { timeout: 15000 })
    const realState = await page2.evaluate(() => ({
      rows: document.querySelectorAll('main.front .age table tbody tr').length,
      head: document.querySelector('main.front .age table thead')?.innerText ?? '',
      foot: document.querySelector('main.front .age table tfoot')?.innerText ?? '',
      fault: document.querySelector('main.front .age .fault')?.innerText ?? '',
      req: window.calls.filter((c) => c.op === 'aging' && c.a.view === 'parties').at(-1)?.a,
    }))
    assert.equal(realState.rows, 1025, '真实1025行响应应完整渲染，不截断')
    assert.ok(realState.head.includes('0–365天') && realState.head.includes('366天以上'), '真实分档表头应来自后端')
    assert.ok(realState.foot.includes('1025 户'), '真实响应合计户数应为1025')
    assert.equal(realState.fault, '', '真实响应不应触发校验错误')
    assert.equal(realState.req.all, true)
    if (shotDir) await page2.screenshot({ path: shotDir + '/06_真实响应_1025户.png' })

    // 真实 05 多截止日：状态含两期截止日列表，导出范围提示完整列示。
    if (fixtures.status05) {
      await page2.evaluate(() => {
        const fx = window.realFx
        Object.assign(window.state, {
          realStatus: '05', realOpening: false, calculated: true,
          resultId: fx.status05.resultId, cutoff: fx.status05.cutoffDate, startDate: fx.status05.startDate,
          completedAt: fx.status05.completedAt, limits: fx.status05.limitsDays, bills: fx.status05.includeBills,
          scope: fx.status05.subjectScope ?? [], pending: [], records: [], pendingAmount: '0.0000',
        })
        window.emitToFrontend('aging-changed', { path: window.bookPath, reason: 'calculate' })
      })
      await page2.waitForFunction(() => {
        const t = document.querySelector('main.front .age [aria-label="导出范围"]')?.innerText ?? ''
        return t.includes('截止日列表（共 2 期）') && t.includes('2026-06-30') && t.includes('2026-12-31')
      })
      const real05Hint = await page2.locator('main.front .age [aria-label="导出范围"]').innerText()
      for (const part of [
        '整份已保存结果', '与筛选无关', '起止日：2026-01-01 至 2026-12-31',
        '截止日列表（共 2 期）：2026-06-30、2026-12-31，每期一张结果页',
        '期初依据：指定日期', '科目范围：全部科目', '含票据：否（不含应收票据）', '预览状态：正式结果',
      ]) assert.ok(real05Hint.includes(part), '真实05多期导出提示缺少“' + part + '”：' + real05Hint)
      assert.ok(
        await page2.locator('main.front .age').locator('.ss[data-label="结果截止日"] select').isVisible(),
        '真实05多截止日应显示结果段选择',
      )
      if (shotDir) await page2.screenshot({ path: shotDir + '/06B_真实响应_05多期.png' })
    }

    // 真实 07 期初视图（3 档、控制数）
    await page2.evaluate(() => {
      const fx = window.realFx
      Object.assign(window.state, {
        realStatus: '07', realOpening: true, calculated: true,
        resultId: fx.status07.resultId, cutoff: fx.status07.cutoffDate, startDate: fx.status07.startDate,
        completedAt: fx.status07.completedAt, limits: fx.status07.limitsDays, bills: fx.status07.includeBills,
      })
      window.emitToFrontend('aging-changed', { path: window.bookPath, reason: 'settings' })
    })
    await page2.waitForFunction(() =>
      (document.querySelector('main.front .age table thead')?.innerText ?? '').includes('0–30天'),
    )
    const real07Hint = await page2.locator('main.front .age [aria-label="导出范围"]').innerText()
    const real07Band = await page2.locator('main.front .age .band').first().innerText()
    assert.ok(real07Hint.includes('预览状态：核查预览（存在核对阻断项，仅作预览稿，非正式结果）'), real07Hint)
    assert.ok(
      real07Hint.includes('起止日：2026-01-01 至 2026-01-31') &&
        real07Hint.includes('期初依据：指定日期') &&
        real07Hint.includes('不含应收票据'),
      '真实07导出提示应含起止日/期初依据/票据：' + real07Hint,
    )
    assert.ok(real07Band.includes('核查预览 · 存在核对阻断项'), '真实07无待核阻断应如实提示：' + real07Band)
    assert.ok(
      !real07Band.includes('待核实影响金额') && !real07Hint.includes('影响金额 0'),
      '真实07无待核阻断不得显示待核实影响金额 0：' + real07Band,
    )
    await page2.locator('main.front').getByRole('button', { name: '期初账龄设置' }).click()
    const od2 = page2.locator('dialog[aria-label="期初账龄设置"]')
    await od2.waitFor()
    await page2.waitForFunction(() =>
      (document.querySelector('dialog[aria-label="期初账龄设置"]')?.innerText ?? '').includes('客户甲'),
    )
    const od2Text = await od2.innerText()
    assert.ok(od2Text.includes('客户甲') && od2Text.includes('期初控制数核对') && od2Text.includes('核平'), '真实现金期初视图应可展示')
    assert.ok(od2Text.includes('0–30天') && od2Text.includes('31–60天') && od2Text.includes('61天以上'), '期初三档应来自真实响应')
    if (shotDir) await page2.screenshot({ path: shotDir + '/07_真实响应_期初.png' })
    await od2.getByRole('button', { name: '取消' }).click()
    // 真实 01 响应回放：余额表与独立来源页直接使用桌面同版本后台响应。
    if (fixtures.status01 && fixtures.parties01 && fixtures.sources01) {
      await page2.evaluate(() => {
        const fx = window.realFx
        Object.assign(window.state, {
          realStatus: '01', realOpening: false, calculated: true,
          resultId: fx.status01.resultId, cutoff: fx.status01.cutoffDate, startDate: fx.status01.startDate,
          completedAt: fx.status01.completedAt, limits: fx.status01.limitsDays, bills: fx.status01.includeBills,
          scope: fx.status01.subjectScope ?? [], pending: [], records: [], pendingAmount: '0.0000',
        })
        window.emitToFrontend('aging-changed', { path: window.bookPath, reason: 'calculate' })
      })
      await page2.waitForFunction(() => {
        const t = document.querySelector('main.front .age table tbody')
        return t && t.innerText.includes('客户甲') && t.innerText.includes('客户乙')
      })
      const real01 = await page2.evaluate(() => ({
        rows: [...document.querySelectorAll('main.front .age table tbody tr')].map((tr) =>
          tr.innerText.replace(/\s+/g, ' ').trim(),
        ),
        head: document.querySelector('main.front .age table thead')?.innerText ?? '',
        foot: document.querySelector('main.front .age table tfoot')?.innerText ?? '',
        fault: document.querySelector('main.front .age .fault')?.innerText ?? '',
      }))
      assert.equal(real01.rows.length, 2, '真实 01 响应应渲染 2 户：' + JSON.stringify(real01.rows))
      assert.ok(
        real01.head.includes('0–180天') && real01.head.includes('181–365天') &&
          real01.head.includes('366–730天') && real01.head.includes('731天以上'),
        '真实 01 分档表头应来自后端：' + real01.head,
      )
      assert.ok(real01.foot.includes('2 户'), '真实 01 合计应按真实单位计 2 户：' + real01.foot)
      assert.equal(real01.fault, '', '真实 01 响应不应有校验错误')
      const real01Hint = await page2.locator('main.front .age [aria-label="导出范围"]').innerText()
      for (const part of [
        '整份已保存结果', '与筛选无关', '起止日：2026-01-01 至 2026-12-31',
        '截止日：2026-12-31', '期初依据：指定日期', '科目范围：全部科目',
        '含票据：否（不含应收票据）', '预览状态：正式结果',
      ]) assert.ok(real01Hint.includes(part), '真实01导出提示缺少“' + part + '”：' + real01Hint)
      if (shotDir) await page2.screenshot({ path: shotDir + '/08_真实响应_01_余额.png' })
      const row01 = page2
        .locator('main.front .age table tbody tr', { hasText: '客户甲' })
        .first()
      await row01.locator('td.num.live').first().dblclick()
      await page2.locator('.book-tabs [role="tab"]', { hasText: '余额来源' }).first().waitFor()
      await page2.waitForFunction(
        () =>
          document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent?.includes('余额来源') &&
          (document.querySelector('main.front .aging-sub')?.innerText ?? '').includes('181–365天'),
      )
      const src01Text = await page2.locator('main.front .aging-sub').innerText()
      assert.ok(
        src01Text.includes('客户甲') && src01Text.includes('记-1') && src01Text.includes('记-3') &&
          src01Text.includes('296') && src01Text.includes('11') &&
          src01Text.includes('181–365天') && src01Text.includes('0–180天'),
        '真实 01 来源页应展示真实行项目与账龄档：' + src01Text.slice(0, 500),
      )
      assert.ok(
        !src01Text.includes('1–2年') && !src01Text.includes('1460'),
        '真实来源页不得出现模拟口径的 1460 天/1–2年：' + src01Text.slice(0, 400),
      )
      const src01Call = await page2.evaluate(() =>
        window.calls.filter((c) => c.op === 'aging' && c.a.view === 'sources').at(-1)?.a,
      )
      assert.equal(src01Call.resultId, fixtures.status01.resultId, '来源页查询须带真实结果编号')
      assert.equal(src01Call.band, -1)
      if (shotDir) await page2.screenshot({ path: shotDir + '/09_真实响应_01_来源页.png' })
    }
    await page2.close()
    step('真实Rust响应回放：1025行all响应、三档期初控制数与真实01来源页可正常展示')
  } else {
    console.log('跳过真实响应回放：未找到', realStatus02File)
  }

  // ---- 10. 余额来源分页：512、513、12万大户逐页读取，每页最多 512 行 ----
  const srcLastReq = () =>
    page.evaluate(() => window.calls.filter((c) => c.op === 'aging' && c.a.view === 'sources').at(-1)?.a ?? null)
  const closeSourceTabIfAny = async () => {
    if (!(await tab('余额来源').count())) return
    await tab('余额来源').first().click()
    await page.locator('.book-tabs .chosen button[aria-label^="关闭"]').click()
    await page.waitForFunction(
      () => ![...document.querySelectorAll('.book-tabs [role="tab"]')].some((t) => t.textContent?.includes('余额来源')),
    )
  }
  const ensureUnitSheet = async () => {
    const unitBtn = mainEl().getByRole('button', { name: '按单位明细' })
    if (await unitBtn.count()) {
      if ((await unitBtn.getAttribute('aria-pressed')) !== 'true') await unitBtn.click()
    }
  }
  const openBigSource = async (unit, resultId, count, amount) => {
    await closeSourceTabIfAny()
    await resetWorld({
      calculated: true, resultId, completedAt: '2027-01-02 13:00:00', pending: [], records: [],
      bigParty: { unit, count, amount },
    })
    await emitChanged('calculate')
    await gotoAgingTab()
    await ensureUnitSheet()
    await waitRows(unit)
    await mainEl().getByText(unit).first().dblclick()
    await page.waitForFunction(
      () =>
        document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent?.includes('余额来源') &&
        document.querySelectorAll('main.front .aging-sub table tbody tr').length > 0,
    )
  }

  // 512 行：一页放下，小户界面不变（不出现分页条），请求不带 all。
  const unit512 = '大户模拟512有限公司'
  await openBigSource(unit512, 'r-src-512', 512, '512.0000')
  await page.waitForFunction(() => document.querySelectorAll('main.front .aging-sub table tbody tr').length === 512)
  const req512 = await srcLastReq()
  assert.equal(req512.index, 0, '大户口径第一页行偏移应为 0')
  assert.notEqual(req512.all, true, '余额来源页不得再带 all:true 一次取全')
  assert.equal(await mainEl().locator('[aria-label="余额来源分页"]').count(), 0, '512 行单页不应显示分页条')
  const text512 = await mainEl().locator('.aging-sub').innerText()
  assert.ok(text512.includes(unit512) && text512.includes('512 笔'), '512 行来源页应显示对象与 512 笔总数')
  step('余额来源512行单页展示，不带all且不出现分页条')

  // 513 行：首页 512、次页 1 行，翻页保留表头总金额与总笔数；第二页凭证联查后切回保留当前页。
  const unit513 = '大户模拟513有限公司'
  await openBigSource(unit513, 'r-src-513', 513, '513.0000')
  await page.waitForFunction(() => document.querySelectorAll('main.front .aging-sub table tbody tr').length === 512)
  const pager513 = mainEl().locator('[aria-label="余额来源分页"]')
  await pager513.waitFor()
  assert.ok((await pager513.innerText()).includes('第 1–512 笔 / 共 513 笔'), '513 行首页区间与总数：' + (await pager513.innerText()))
  assert.equal(await pager513.getByRole('button', { name: '上一页' }).isDisabled(), true)
  assert.equal(await pager513.getByRole('button', { name: '下一页' }).isEnabled(), true)
  const head513 = await mainEl().locator('.aging-sub .band').first().innerText()
  await pager513.getByRole('button', { name: '下一页' }).click()
  await page.waitForFunction(() => {
    const trs = document.querySelectorAll('main.front .aging-sub table tbody tr')
    const p = document.querySelector('main.front [aria-label="余额来源分页"]')
    return trs.length === 1 && p && p.innerText.includes('第 513–513 笔 / 共 513 笔')
  })
  const req513 = await srcLastReq()
  assert.equal(req513.index, 512, '第二页请求行偏移应为 512')
  assert.notEqual(req513.all, true, '翻页请求仍不得带 all:true')
  const row513Text = await mainEl().locator('.aging-sub table tbody tr').first().innerText()
  assert.ok(row513Text.includes('记-000513') && row513Text.includes('大户模拟第513笔'), '513 行末页应为第 513 笔：' + row513Text)
  assert.equal(await mainEl().locator('.aging-sub .band').first().innerText(), head513, '翻页后表头总金额与总笔数必须不变')
  assert.equal(await pager513.getByRole('button', { name: '下一页' }).isDisabled(), true)
  assert.equal(await pager513.getByRole('button', { name: '上一页' }).isEnabled(), true)
  await mainEl().locator('.aging-sub table tbody tr button.link').first().click()
  await tab('记-000513').waitFor()
  await tab('余额来源').first().click()
  await page.waitForFunction(() => {
    const trs = document.querySelectorAll('main.front .aging-sub table tbody tr')
    const p = document.querySelector('main.front [aria-label="余额来源分页"]')
    return trs.length === 1 && trs[0].innerText.includes('记-000513') && p?.innerText.includes('第 513–513 笔')
  })
  step('余额来源513行分页：首页512、次页1行，总额总数不变且凭证联查后切回保留当前页')

  // 切换对象：旧页偏移不沿用；切回 513 大户回到第 1 页。
  await gotoAgingTab()
  await ensureUnitSheet()
  await waitRows('华东机电有限公司')
  await mainEl().getByText('华东机电有限公司').first().dblclick()
  await page.waitForFunction(
    () =>
      document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent?.includes('余额来源') &&
      document.querySelectorAll('main.front .aging-sub table tbody tr').length > 0 &&
      !document.querySelector('main.front [aria-label="余额来源分页"]'),
  )
  await gotoAgingTab()
  await ensureUnitSheet()
  await waitRows(unit513)
  await mainEl().getByText(unit513).first().dblclick()
  await page.waitForFunction(() => document.querySelectorAll('main.front .aging-sub table tbody tr').length === 512)
  const reqBack513 = await srcLastReq()
  assert.equal(reqBack513.index, 0, '切换对象后旧页偏移不得沿用')
  assert.ok(
    (await mainEl().locator('[aria-label="余额来源分页"]').innerText()).includes('第 1–512 笔 / 共 513 笔'),
    '切回 513 大户应回到第 1 页',
  )
  step('余额来源切换对象清旧页并回到第1页')

  // 来源单页校验：继续拒绝重复行身份、截断、错页、行数/下一页/表头/总数不符、金额键异常与结果编号/截止日变化。
  const srcDefectCases = [
    ['rowId-dup', '重复行身份'],
    ['truncate', '与本页标记'],
    ['index', '页起点'],
    ['returned', '返回行数标记异常'],
    ['hasMore', '下一页标记'],
    ['header-count', '表头笔数'],
    ['resultId', '结果编号已变化'],
    ['cutoff', '截止日不符'],
    ['count', '总数不一致'],
    ['amount-bad', '金额 amount'],
    ['key-empty', '缺少 unit'],
  ]
  await closeSourceTabIfAny()
  for (const [i, [defect, expect]] of srcDefectCases.entries()) {
    await resetWorld({
      calculated: true, resultId: 'r-src-def-' + i, completedAt: '2027-01-02 13:20:00', pending: [], records: [],
      bigParty: { unit: unit513, count: 513, amount: '513.0000' }, defect, defectView: 'sources',
    })
    await emitChanged('calculate')
    await gotoAgingTab()
    await ensureUnitSheet()
    await waitRows(unit513)
    await mainEl().getByText(unit513).first().dblclick()
    const fault = mainEl().locator('.aging-sub .fault')
    await fault.waitFor()
    const msg = await fault.innerText()
    assert.ok(msg.includes(expect), defect + ' 应报错包含“' + expect + '”，实际：' + msg)
    assert.equal(await mainEl().locator('.aging-sub table tbody tr').count(), 0, defect + ' 出错时不得残留旧行')
    await closeSourceTabIfAny()
  }
  await resetWorld()
  step('来源单页校验拒绝重复行身份、截断、错页、标记/表头/总数不符、金额键异常与结果编号/截止日变化')

  // 12 万行大户：每页最多 512 行、DOM 不超过 512×9 格，翻至末页 192 行再回上一页。
  const unit120k = '大户模拟12万有限公司'
  await openBigSource(unit120k, 'r-src-120k', 120000, '120000.0000')
  await page.waitForFunction(() => document.querySelectorAll('main.front .aging-sub table tbody tr').length === 512)
  const pager120k = mainEl().locator('[aria-label="余额来源分页"]')
  await pager120k.waitFor()
  assert.ok(
    (await pager120k.innerText()).includes('第 1–512 笔 / 共 120000 笔'),
    '12万行首页区间：' + (await pager120k.innerText()),
  )
  assert.equal(
    await page.evaluate(() => document.querySelectorAll('main.front .aging-sub table tbody td').length),
    512 * 9,
    '12万行首页最多渲染 512 行 × 9 列',
  )
  const req120k0 = await srcLastReq()
  assert.equal(req120k0.index, 0)
  assert.notEqual(req120k0.all, true, '12万行来源页不得一次取全')
  const head120k = await mainEl().locator('.aging-sub .band').first().innerText()
  assert.ok(head120k.includes('120000 笔'), '12万行表头应显示总笔数 120000')
  await pager120k.getByRole('button', { name: '下一页' }).click()
  await page.waitForFunction(() =>
    document.querySelector('main.front [aria-label="余额来源分页"]')?.innerText.includes('第 513–1024 笔 / 共 120000 笔'),
  )
  assert.equal((await srcLastReq()).index, 512)
  const next120k = pager120k.getByRole('button', { name: '下一页' })
  for (let pageNo = 3; pageNo <= 235; pageNo += 1) {
    const expectIndex = (pageNo - 1) * 512
    const expectRows = pageNo === 235 ? 192 : 512
    await next120k.click()
    await page.waitForFunction(
      ({ index, rows }) => {
        const trs = document.querySelectorAll('main.front .aging-sub table tbody tr')
        const p = document.querySelector('main.front [aria-label="余额来源分页"]')
        return trs.length === rows && p && p.innerText.includes('第 ' + (index + 1) + '–')
      },
      { index: expectIndex, rows: expectRows },
    )
  }
  assert.ok(
    (await pager120k.innerText()).includes('第 119809–120000 笔 / 共 120000 笔'),
    '12万行末页区间：' + (await pager120k.innerText()),
  )
  assert.equal(await next120k.isDisabled(), true, '12万行末页下一页应禁用')
  assert.equal(
    await page.evaluate(() => document.querySelectorAll('main.front .aging-sub table tbody tr').length),
    192,
    '12万行末页应渲染 192 行',
  )
  assert.equal(await mainEl().locator('.aging-sub .band').first().innerText(), head120k, '12万行翻页后表头总金额与总笔数不变')
  assert.equal((await srcLastReq()).index, 119808, '12万行末页请求行偏移应为 119808')
  assert.equal((await srcLastReq()).all, undefined, '12万行翻页请求不带 all')
  await pager120k.getByRole('button', { name: '上一页' }).click()
  await page.waitForFunction(
    () =>
      document.querySelectorAll('main.front .aging-sub table tbody tr').length === 512 &&
      document.querySelector('main.front [aria-label="余额来源分页"]')?.innerText.includes('第 119297–119808 笔 / 共 120000 笔'),
  )
  assert.equal((await srcLastReq()).index, 119296, '末页上一页请求行偏移应为 119296')
  step('余额来源12万大户分页：每页≤512行、末页192行、总金额总笔数不变且可回上一页')

  // ---- 11. 联查上下文修复（先加反例，再修 UI） ----
  const dualUnit = '同户双科目有限公司'
  const dualWorld = [
    { name: dualUnit, code: '1122', dir: '借', closing: '100', bands: ['60', '0', '0', '40', '0', '0'], opening: '40' },
    { name: dualUnit, code: '1221', dir: '借', closing: '300', bands: ['300', '0', '0', '0', '0', '0'], opening: '0' },
  ]
  const clearMainFilters = async () => {
    await ensureUnitSheet()
    await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
    await mainEl().getByLabel('搜索往来单位').fill('')
  }
  const waitSourceHeader = async (bandName, token, cutoff) => {
    await page.waitForFunction(
      ({ bandName, token, cutoff }) => {
        const active =
          document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent ?? ''
        if (!active.includes('余额来源')) return false
        const h = document.querySelector('main.front .aging-sub .band')
        if (!h) return false
        const text = h.innerText
        return (
          text.includes(bandName) &&
          text.includes(token) &&
          (!cutoff || text.includes(cutoff))
        )
      },
      { bandName, token, cutoff: cutoff ?? '' },
    )
  }

  // 11.1 同户同向双科目：按单位明细单选 1122 后，父行名称/期末金额/档位/期初带入都只能查 1122。
  await closeSourceTabIfAny()
  await resetWorld({
    calculated: true, resultId: 'r-src-filter', completedAt: '2027-01-02 14:00:00',
    pending: [], records: [], worldLines: dualWorld,
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await clearMainFilters()
  await waitRows(dualUnit)
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('1122')
  await page.waitForFunction(
    ({ unit, rid }) => {
      const last = window.calls.filter((c) => c.op === 'aging' && c.a.view === 'parties').at(-1)?.a
      const tr = [...document.querySelectorAll('main.front .age table tbody tr')].find((x) =>
        x.innerText.includes(unit),
      )
      return (
        last && last.resultId === rid && last.code === '1122' && last.cutoffDate === '2026-12-31' &&
        tr && tr.innerText.includes('100') && !tr.innerText.includes('300')
      )
    },
    { unit: dualUnit, rid: 'r-src-filter' },
  )
  const assertOnly1122 = async (req, band, bandName, token, label) => {
    assert.equal(req.code, '1122', label + ' 来源查询必须带当前科目 1122：' + JSON.stringify(req))
    assert.equal(req.party, dualUnit, label + ' 来源查询单位')
    assert.equal(req.resultId, 'r-src-filter', label + ' 来源查询结果编号')
    assert.equal(req.cutoffDate, '2026-12-31', label + ' 来源查询截止日')
    assert.equal(req.band, band, label + ' 来源查询档位')
    assert.equal(req.all, undefined, label + ' 来源查询仍为单页')
    const text = await mainEl().locator('.aging-sub').innerText()
    assert.ok(
      text.includes('1122') && text.includes(token) && !text.includes('1221') && !text.includes('300.00'),
      label + ' 来源页只能展示 1122 且不得混入 1221/300：' + text.slice(0, 420),
    )
  }
  await resetCalls()
  await mainEl().locator('.age table tbody tr', { hasText: dualUnit }).first().locator('button.name').dblclick()
  await waitSourceHeader('期末余额', '100', '2026-12-31')
  await assertOnly1122(await srcLastReq(), -1, '期末余额', '100', '父行名称')

  await gotoAgingTab()
  await waitRows(dualUnit)
  await resetCalls()
  await mainEl()
    .locator('.age table tbody tr', { hasText: dualUnit })
    .first()
    .locator('td.num.live')
    .nth(0)
    .dblclick()
  await waitSourceHeader('期末余额', '100', '2026-12-31')
  await assertOnly1122(await srcLastReq(), -1, '期末余额', '100', '父行期末金额')

  await gotoAgingTab()
  await waitRows(dualUnit)
  await resetCalls()
  await mainEl()
    .locator('.age table tbody tr', { hasText: dualUnit })
    .first()
    .locator('td.num.live')
    .nth(1)
    .dblclick()
  await waitSourceHeader('第1档', '60', '2026-12-31')
  await assertOnly1122(await srcLastReq(), 0, '第1档', '60', '父行单档')

  await gotoAgingTab()
  await waitRows(dualUnit)
  await resetCalls()
  await mainEl()
    .locator('.age table tbody tr', { hasText: dualUnit })
    .first()
    .getByRole('button', { name: '期初带入' })
    .click()
  await waitSourceHeader('其中期初带入', '40', '2026-12-31')
  await assertOnly1122(await srcLastReq(), -2, '其中期初带入', '40', '父行期初带入')

  await gotoAgingTab()
  await waitRows(dualUnit)
  await resetCalls()
  await mainEl()
    .locator('.age table tbody tr', { hasText: dualUnit })
    .first()
    .locator('td.num.live')
    .nth(2)
    .dblclick()
  await waitSourceHeader('第4档', '40', '2026-12-31')
  await assertOnly1122(await srcLastReq(), 3, '第4档', '40', '父行任意分档')
  step('按单位明细单科目筛选后，父行名称/期末金额/分档/期初带入联查均只查所选科目')

  // 11.2 全部科目仍可汇总，展开子行与子行联查照旧。
  await gotoAgingTab()
  await waitRows(dualUnit)
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await page.waitForFunction(
    ({ unit, rid }) => {
      const last = window.calls.filter((c) => c.op === 'aging' && c.a.view === 'parties').at(-1)?.a
      const tr = [...document.querySelectorAll('main.front .age table tbody tr')].find((x) =>
        x.innerText.includes(unit),
      )
      return (
        last && last.resultId === rid && last.code === undefined && last.cutoffDate === '2026-12-31' &&
        tr && tr.innerText.includes('400') && tr.innerText.includes('360')
      )
    },
    { unit: dualUnit, rid: 'r-src-filter' },
  )
  await resetCalls()
  await mainEl().locator('.age table tbody tr', { hasText: dualUnit }).first().locator('button.name').dblclick()
  await waitSourceHeader('期末余额', '400', '2026-12-31')
  const allReq = await srcLastReq()
  assert.equal(allReq.resultId, 'r-src-filter')
  assert.equal(allReq.cutoffDate, '2026-12-31')
  assert.equal(allReq.code, undefined, '全部科目时父行联查不应带单科目筛选：' + JSON.stringify(allReq))
  const allSrcText = await mainEl().locator('.aging-sub').innerText()
  assert.ok(allSrcText.includes('1122') && allSrcText.includes('1221') && allSrcText.includes('300'), allSrcText.slice(0, 500))

  await page.getByRole('button', { name: '返回账龄分析' }).first().click()
  await waitRows(dualUnit)
  const foldDual = mainEl()
    .locator('.age table tbody tr', { hasText: dualUnit })
    .first()
    .locator('button.fold')
  await foldDual.click()
  await page.waitForFunction(
    (unit) => document.querySelectorAll('main.front .age table tbody tr.child').length === 2,
    dualUnit,
  )
  const childRowsAll = await mainEl().locator('.age table tbody tr.child').allInnerTexts()
  assert.ok(
    childRowsAll.some((t) => t.includes('1122')) && childRowsAll.some((t) => t.includes('1221')),
    '全部科目展开应同时显示 1122 与 1221 子行：' + JSON.stringify(childRowsAll),
  )
  await resetCalls()
  await mainEl().locator('.age table tbody tr.child', { hasText: '1221' }).locator('button.name').dblclick()
  await waitSourceHeader('期末余额', '300', '2026-12-31')
  const childReq = await srcLastReq()
  assert.equal(childReq.code, '1221')
  assert.equal(childReq.party, dualUnit)
  assert.equal(childReq.resultId, 'r-src-filter')
  assert.equal(childReq.cutoffDate, '2026-12-31')
  const childSrcText = await mainEl().locator('.aging-sub').innerText()
  assert.ok(childSrcText.includes('1221') && childSrcText.includes('300') && !childSrcText.includes('1122'), childSrcText.slice(0, 420))

  await page.getByRole('button', { name: '返回账龄分析' }).first().click()
  await waitRows(dualUnit)
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('1122')
  await page.waitForFunction(
    () =>
      window.calls.some(
        (c) => c.op === 'aging' && c.a.view === 'parties' && c.a.code === '1122' && c.a.resultId === 'r-src-filter',
      ),
  )
  await page.waitForFunction(() => {
    const tr = [...document.querySelectorAll('main.front .age table tbody tr')].find((x) =>
      x.innerText.includes('同户双科目有限公司'),
    )
    return tr && tr.innerText.includes('100') && !tr.innerText.includes('300')
  })
  await mainEl().locator('.age table tbody tr', { hasText: dualUnit }).first().locator('button.fold').click()
  await page.waitForFunction(() => document.querySelectorAll('main.front .age table tbody tr.child').length === 1)
  const childRowsOne = await mainEl().locator('.age table tbody tr.child').allInnerTexts()
  assert.ok(
    childRowsOne.length === 1 && childRowsOne[0].includes('1122') && !childRowsOne[0].includes('1221'),
    '单科目筛选展开只应出现 1122 子行：' + JSON.stringify(childRowsOne),
  )
  await resetCalls()
  await mainEl().locator('.age table tbody tr.child').first().locator('button.name').dblclick()
  await waitSourceHeader('期末余额', '100', '2026-12-31')
  await assertOnly1122(await srcLastReq(), -1, '期末余额', '100', '单科目展开子行')
  step('全部科目汇总与展开子行口径不变，单科目展开与子行联查仍只看 1122')

  // 11.3 界面已切筛选但旧行还在（搜索请求未返回）时不得用错位行发起联查。
  await closeSourceTabIfAny()
  await gotoAgingTab()
  await clearMainFilters()
  await page.waitForFunction(
    (unit) => {
      const tr = [...document.querySelectorAll('main.front .age table tbody tr')].find((x) =>
        x.innerText.includes(unit),
      )
      return tr && tr.innerText.includes('400') && tr.innerText.includes('360')
    },
    dualUnit,
  )
  await page.evaluate(() => window.holdAfter('aging:parties'))
  await mainEl().getByLabel('搜索往来单位').fill('双科目')
  await page.waitForFunction(() => window.afterGates['aging:parties']?.used === true)
  assert.equal(
    await mainEl().locator('.age table tbody tr', { hasText: dualUnit }).count(),
    1,
    '搜索请求未返回时旧行应仍在，供反例验证',
  )
  await resetCalls()
  await mainEl().locator('.age table tbody tr', { hasText: dualUnit }).first().locator('button.name').dblclick()
  await mainEl().locator('.age .feedback').waitFor()
  assert.ok(
    (await mainEl().locator('.age .feedback').innerText()).includes('筛选结果正在更新'),
    '旧行仍在时双击应提示等待筛选更新',
  )
  assert.equal(
    (await agingCalls()).filter((c) => c.op === 'aging' && c.a.view === 'sources').length,
    0,
    '筛选更新中不得使用旧行发起来源查询',
  )
  assert.equal(await tab('余额来源').count(), 0, '筛选更新中不得打开余额来源页签')
  await page.evaluate(() => window.releaseAfter('aging:parties'))
  await waitRows(dualUnit)
  step('用户已切搜索筛选但旧行仍在时，拒绝错位行联查且不打开旧上下文来源页')

  // 11.4 多截止日（同一结果编号）主表切到 06-30：来源按当前截止日查 status、查询并保留所选日期与筛选。
  const sharedMultiId = 'shared-multi'
  const multiUnit = '多期联查有限公司'
  const multiUnitB = '多期联查乙有限公司'
  const multiBig = '多期大户有限公司'
  const multiLines0630 = [
    { name: multiUnit, code: '1122', dir: '借', closing: '100', bands: ['60', '0', '0', '40', '0', '0'], opening: '40' },
    { name: multiUnitB, code: '1122', dir: '借', closing: '30', bands: ['30', '0', '0', '0', '0', '0'], opening: '0' },
    { name: multiBig, code: '1122', dir: '借', closing: '513.0000', bands: ['513.0000', '0', '0', '0', '0', '0'], opening: '0.0000' },
  ]
  const multiLines1231 = [
    { name: multiUnit, code: '1122', dir: '借', closing: '900', bands: ['500', '0', '0', '400', '0', '0'], opening: '400' },
    { name: multiUnitB, code: '1122', dir: '借', closing: '70', bands: ['70', '0', '0', '0', '0', '0'], opening: '0' },
    { name: multiBig, code: '1122', dir: '借', closing: '520.0000', bands: ['520.0000', '0', '0', '0', '0', '0'], opening: '0.0000' },
  ]
  const multiCutoffBig = {
    '2026-06-30': { unit: multiBig, count: 513, amount: '513.0000' },
    '2026-12-31': { unit: multiBig, count: 520, amount: '520.0000' },
  }
  const installMultiSegments = async (rid) => {
    await page.evaluate((rid) => {
      const base = {
        state: 'ready', startDate: '2023-01-01', completedAt: '2027-01-02 14:30:00',
        limitsDays: window.state.limits, includeBills: true, subjects: ['1122', '1221', '2202'],
        preview: false, pendingCount: 0, pendingAmount: '0.0000', exportable: true, rows: 2,
      }
      window.state.segments = {
        '2026-06-30': { ...base, resultId: rid, cutoffDate: '2026-06-30' },
        '2026-12-31': { ...base, resultId: rid, cutoffDate: '2026-12-31' },
      }
      window.state.segmentDefault = '2026-12-31'
    }, rid)
  }
  await closeSourceTabIfAny()
  await resetWorld({
    calculated: true, resultId: sharedMultiId, completedAt: '2027-01-02 14:30:00',
    cutoff: '2026-12-31', startDate: '2023-01-01', pending: [], records: [],
    cutoffLines: { '2026-06-30': multiLines0630, '2026-12-31': multiLines1231 },
    cutoffBig: multiCutoffBig,
  })
  await installMultiSegments(sharedMultiId)
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows(multiUnit)
  await resetCalls()
  await mainEl().locator('.ss[data-label="结果截止日"] select').selectOption('2026-06-30')
  await page.waitForFunction(
    (rid) => {
      const sel = document.querySelector('main.front [aria-label="结果截止日"]')
      const tr = [...document.querySelectorAll('main.front .age table tbody tr')].find((x) =>
        x.innerText.includes('多期联查有限公司'),
      )
      return (
        sel && sel.value === '2026-06-30' && tr && tr.innerText.includes('100') && !tr.innerText.includes('900') &&
        window.calls.some(
          (c) => c.op === 'aging' && c.a.view === 'parties' &&
            c.a.resultId === rid && c.a.cutoffDate === '2026-06-30',
        )
      )
    },
    sharedMultiId,
  )
  assert.ok(!(await calls()).includes('agingCalculate') && !(await calls()).includes('agingSettings'))
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('1122')
  await mainEl().getByLabel('搜索往来单位').fill('联查')
  await page.waitForFunction(
    (rid) => {
      const last = window.calls.filter((c) => c.op === 'aging' && c.a.view === 'parties').at(-1)?.a
      const t = document.querySelector('main.front .age table tbody')
      return (
        last && last.resultId === rid && last.cutoffDate === '2026-06-30' &&
        last.code === '1122' && last.search === '联查' &&
        t && t.innerText.includes('多期联查有限公司') && t.innerText.includes('多期联查乙有限公司')
      )
    },
    sharedMultiId,
  )
  await resetCalls()
  await mainEl().locator('.age table tbody tr', { hasText: multiUnit }).first().locator('button.name').dblclick()
  await waitSourceHeader('期末余额', '100', '截止日 2026-06-30')
  const srcMultiReq = await srcLastReq()
  assert.equal(srcMultiReq.resultId, sharedMultiId)
  assert.equal(srcMultiReq.cutoffDate, '2026-06-30')
  assert.equal(srcMultiReq.code, '1122')
  assert.equal(srcMultiReq.band, -1)
  const srcMultiStatusCalls = (await agingCalls()).filter((c) => c.op === 'aging' && c.a.view === 'status')
  assert.ok(
    srcMultiStatusCalls.length >= 1 &&
      srcMultiStatusCalls.every((c) => c.a.cutoffDate === '2026-06-30'),
    '来源页 status 必须带当前截止日 2026-06-30：' + JSON.stringify(srcMultiStatusCalls.map((c) => c.a)),
  )
  const srcMultiText = await mainEl().locator('.aging-sub').innerText()
  assert.ok(
    srcMultiText.includes('2026-06-30') && srcMultiText.includes('100') &&
      !srcMultiText.includes('2026-12-31') && !srcMultiText.includes('900'),
    '06-30 来源不得出现 12-31 金额：' + srcMultiText.slice(0, 420),
  )
  await resetCalls()
  await gotoAgingTab()
  await page.waitForFunction(
    (rid) => {
      const sel = document.querySelector('main.front [aria-label="结果截止日"]')
      const last = window.calls.filter((c) => c.op === 'aging' && c.a.view === 'parties').at(-1)?.a
      return (
        sel && sel.value === '2026-06-30' &&
        document.querySelector('main.front [aria-label="截止日"]')?.value === '2026-06-30' &&
        last && last.resultId === rid && last.cutoffDate === '2026-06-30' &&
        last.code === '1122' && last.search === '联查'
      )
    },
    sharedMultiId,
  )
  const backStatusCalls = (await agingCalls()).filter((c) => c.op === 'aging' && c.a.view === 'status')
  assert.ok(
    backStatusCalls.length >= 1 && backStatusCalls.every((c) => c.a.cutoffDate === '2026-06-30'),
    '返回主表按当前截止日查 status，不可无参回到默认日：' + JSON.stringify(backStatusCalls.map((c) => c.a)),
  )
  assert.equal(await mainEl().locator('.ss[data-label="科目范围"] select').inputValue(), '1122')
  assert.equal(await mainEl().getByLabel('搜索往来单位').inputValue(), '联查')
  assert.equal(await tab('余额来源').count(), 1, '同一结果上下文返回主表不应误关来源页签')
  step('多截止日06-30来源按当前日期查status并保留结果编号/截止日，返回主表保留日期与筛选且不误关来源页')

  // 11.5 多截止日 06-30 下期初带入、单档与按科目汇总联查都取当前日期口径。
  await page.waitForFunction(() => {
    const tr = [...document.querySelectorAll('main.front .age table tbody tr')].find((x) =>
      x.innerText.includes('多期联查有限公司'),
    )
    return tr && tr.innerText.includes('100')
  })
  await resetCalls()
  await mainEl()
    .locator('.age table tbody tr', { hasText: multiUnit })
    .first()
    .getByRole('button', { name: '期初带入' })
    .click()
  await waitSourceHeader('其中期初带入', '40', '截止日 2026-06-30')
  const openReq = await srcLastReq()
  assert.equal(openReq.resultId, sharedMultiId)
  assert.equal(openReq.cutoffDate, '2026-06-30')
  assert.equal(openReq.code, '1122')
  assert.equal(openReq.band, -2)
  const openText = await mainEl().locator('.aging-sub').innerText()
  assert.ok(openText.includes('40') && !openText.includes('400'), '06-30期初带入应为40而非12-31的400：' + openText.slice(0, 420))

  await gotoAgingTab()
  await waitRows(multiUnit)
  await resetCalls()
  await mainEl()
    .locator('.age table tbody tr', { hasText: multiUnit })
    .first()
    .locator('td.num.live')
    .nth(1)
    .dblclick()
  await waitSourceHeader('第1档', '60', '截止日 2026-06-30')
  const bandReq = await srcLastReq()
  assert.equal(bandReq.resultId, sharedMultiId)
  assert.equal(bandReq.cutoffDate, '2026-06-30')
  assert.equal(bandReq.code, '1122')
  assert.equal(bandReq.band, 0)
  const bandText = await mainEl().locator('.aging-sub').innerText()
  assert.ok(bandText.includes('60') && !bandText.includes('500'), '06-30档位金额应为60而非12-31的500：' + bandText.slice(0, 420))

  await gotoAgingTab()
  await waitRows(multiUnit)
  await mainEl().getByRole('button', { name: '按科目汇总' }).click()
  await page.waitForFunction(
    (rid) => {
      const last = window.calls.filter((c) => c.op === 'aging' && c.a.view === 'subjects').at(-1)?.a
      const t = document.querySelector('main.front .age table tbody')
      return (
        last && last.resultId === rid && last.cutoffDate === '2026-06-30' &&
        t && t.innerText.includes('应收账款') && t.innerText.includes('643')
      )
    },
    sharedMultiId,
  )
  await resetCalls()
  await mainEl().locator('.age table tbody tr', { hasText: '应收账款' }).first().locator('td.num.live').first().dblclick()
  await waitSourceHeader('期末余额', '643', '截止日 2026-06-30')
  const subjReq = await srcLastReq()
  assert.equal(subjReq.resultId, sharedMultiId)
  assert.equal(subjReq.cutoffDate, '2026-06-30')
  assert.equal(subjReq.code, '1122')
  assert.equal(subjReq.party, undefined)
  const subjText = await mainEl().locator('.aging-sub').innerText()
  assert.ok(subjText.includes('2026-06-30') && subjText.includes('643') && !subjText.includes('2120'), subjText.slice(0, 420))
  step('多截止日06-30下期初带入/档位/按科目汇总联查均使用当前日期金额与结果上下文')

  // 11.6 多截止日来源分页、凭证联查返回、返回主表保留页码/日期/筛选；改选期或换对象重新打开不误关。
  await closeSourceTabIfAny()
  await resetWorld({
    calculated: true, resultId: sharedMultiId, completedAt: '2027-01-02 14:30:00',
    cutoff: '2026-12-31', startDate: '2023-01-01', pending: [], records: [],
    cutoffLines: { '2026-06-30': multiLines0630, '2026-12-31': multiLines1231 },
    cutoffBig: multiCutoffBig,
  })
  await installMultiSegments(sharedMultiId)
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows(multiBig)
  await mainEl().locator('.ss[data-label="结果截止日"] select').selectOption('2026-06-30')
  await page.waitForFunction(
    (rid) => {
      const sel = document.querySelector('main.front [aria-label="结果截止日"]')
      const tr = [...document.querySelectorAll('main.front .age table tbody tr')].find((x) =>
        x.innerText.includes('多期大户有限公司'),
      )
      return (
        sel && sel.value === '2026-06-30' && tr && tr.innerText.includes('513') && !tr.innerText.includes('520') &&
        window.calls.some(
          (c) => c.op === 'aging' && c.a.view === 'parties' &&
            c.a.resultId === rid && c.a.cutoffDate === '2026-06-30',
        )
      )
    },
    sharedMultiId,
  )
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('1122')
  await mainEl().getByLabel('搜索往来单位').fill('大户')
  await page.waitForFunction(
    (rid) => {
      const last = window.calls.filter((c) => c.op === 'aging' && c.a.view === 'parties').at(-1)?.a
      return (
        last && last.resultId === rid && last.cutoffDate === '2026-06-30' &&
        last.code === '1122' && last.search === '大户'
      )
    },
    sharedMultiId,
  )
  await resetCalls()
  await mainEl().locator('.age table tbody tr', { hasText: multiBig }).first().locator('button.name').dblclick()
  await page.waitForFunction(() => document.querySelectorAll('main.front .aging-sub table tbody tr').length === 512)
  const pagerMulti = mainEl().locator('[aria-label="余额来源分页"]')
  await pagerMulti.waitFor()
  await waitSourceHeader('期末余额', '513', '截止日 2026-06-30')
  assert.ok((await pagerMulti.innerText()).includes('第 1–512 笔 / 共 513 笔'), await pagerMulti.innerText())
  const pageReq0 = await srcLastReq()
  assert.equal(pageReq0.resultId, sharedMultiId)
  assert.equal(pageReq0.cutoffDate, '2026-06-30')
  assert.equal(pageReq0.party, multiBig)
  assert.equal(pageReq0.code, '1122')
  assert.equal(pageReq0.index, 0)
  await pagerMulti.getByRole('button', { name: '下一页' }).click()
  await page.waitForFunction(() => {
    const trs = document.querySelectorAll('main.front .aging-sub table tbody tr')
    const p = document.querySelector('main.front [aria-label="余额来源分页"]')
    return trs.length === 1 && p && p.innerText.includes('第 513–513 笔 / 共 513 笔')
  })
  const pageReq1 = await srcLastReq()
  assert.equal(pageReq1.resultId, sharedMultiId)
  assert.equal(pageReq1.cutoffDate, '2026-06-30')
  assert.equal(pageReq1.index, 512)
  const headMulti = await mainEl().locator('.aging-sub .band').first().innerText()
  assert.ok(headMulti.includes('2026-06-30') && headMulti.includes('513') && !headMulti.includes('520'), headMulti)
  await mainEl().locator('.aging-sub table tbody tr button.link').first().click()
  await page.waitForFunction(() =>
    document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent?.includes('记-000513'),
  )
  await tab('余额来源').first().click()
  await page.waitForFunction(() => {
    const trs = document.querySelectorAll('main.front .aging-sub table tbody tr')
    const p = document.querySelector('main.front [aria-label="余额来源分页"]')
    return trs.length === 1 && trs[0].innerText.includes('记-000513') && p?.innerText.includes('第 513–513 笔')
  })
  assert.equal(await mainEl().locator('.aging-sub .band').first().innerText(), headMulti, '凭证联查返回后表头日期/总额不变')
  assert.equal((await srcLastReq()).cutoffDate, '2026-06-30')
  assert.equal((await srcLastReq()).resultId, sharedMultiId)
  await resetCalls()
  await gotoAgingTab()
  await page.waitForFunction(
    (rid) => {
      const sel = document.querySelector('main.front [aria-label="结果截止日"]')
      const last = window.calls.filter((c) => c.op === 'aging' && c.a.view === 'parties').at(-1)?.a
      return (
        sel && sel.value === '2026-06-30' &&
        document.querySelector('main.front [aria-label="截止日"]')?.value === '2026-06-30' &&
        last && last.resultId === rid && last.cutoffDate === '2026-06-30' &&
        last.code === '1122' && last.search === '大户'
      )
    },
    sharedMultiId,
  )
  const multiBackStatus = (await agingCalls()).filter((c) => c.op === 'aging' && c.a.view === 'status')
  assert.ok(
    multiBackStatus.length >= 1 && multiBackStatus.every((c) => c.a.cutoffDate === '2026-06-30'),
    '多截止日返回主表仍须按当前截止日查status：' + JSON.stringify(multiBackStatus.map((c) => c.a)),
  )
  assert.equal(await tab('余额来源').count(), 1)
  // 改选期到 12-31：旧来源页随主表上下文变化关闭；重新打开后按新日期查询且不能被误关。
  await mainEl().locator('.ss[data-label="结果截止日"] select').selectOption('2026-12-31')
  await page.waitForFunction(
    () => {
      const sel = document.querySelector('main.front [aria-label="结果截止日"]')
      const tr = [...document.querySelectorAll('main.front .age table tbody tr')].find((x) =>
        x.innerText.includes('多期大户有限公司'),
      )
      return sel && sel.value === '2026-12-31' && tr && tr.innerText.includes('520') && !tr.innerText.includes('513')
    },
  )
  await page.waitForFunction(
    () => ![...document.querySelectorAll('.book-tabs [role="tab"]')].some((t) => t.textContent?.includes('余额来源')),
  )
  await resetCalls()
  await mainEl().locator('.age table tbody tr', { hasText: multiBig }).first().locator('button.name').dblclick()
  await page.waitForFunction(() => document.querySelectorAll('main.front .aging-sub table tbody tr').length === 512)
  await waitSourceHeader('期末余额', '520', '截止日 2026-12-31')
  assert.ok(
    (await mainEl().locator('[aria-label="余额来源分页"]').innerText()).includes('第 1–512 笔 / 共 520 笔'),
    '改选期重新打开应显示12-31的520笔',
  )
  const reopenReq = await srcLastReq()
  assert.equal(reopenReq.resultId, sharedMultiId)
  assert.equal(reopenReq.cutoffDate, '2026-12-31')
  assert.equal(await tab('余额来源').count(), 1, '同一结果改选期重新打开来源不得被误关')
  // 换对象重新打开同一来源页签：结果/日期不变，不误关并加载新对象。
  await gotoAgingTab()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await page.waitForFunction(() => {
    const t = document.querySelector('main.front .age table tbody')
    return t && t.innerText.includes('多期联查乙有限公司') && t.innerText.includes('70')
  })
  await resetCalls()
  await mainEl().locator('.age table tbody tr', { hasText: multiUnitB }).first().locator('button.name').dblclick()
  await page.waitForFunction(
    (unit) => {
      const h = document.querySelector('main.front .aging-sub .band')
      return h && h.innerText.includes(unit) && h.innerText.includes('截止日 2026-12-31') && h.innerText.includes('70')
    },
    multiUnitB,
  )
  const changeObjReq = await srcLastReq()
  assert.equal(changeObjReq.party, multiUnitB)
  assert.equal(changeObjReq.resultId, sharedMultiId)
  assert.equal(changeObjReq.cutoffDate, '2026-12-31')
  assert.equal(await tab('余额来源').count(), 1, '同一结果换对象重新打开来源不得被误关')
  const objText = await mainEl().locator('.aging-sub').innerText()
  assert.ok(objText.includes(multiUnitB) && objText.includes('70') && !objText.includes('520'), objText.slice(0, 420))
  step('多截止日来源分页/凭证返回/回主表均保留日期、页码与筛选；改选期或换对象重开来源按当前日期且不误关')

  // 11.7 关页、重算、重导、并排覆盖与迟到响应：拒绝旧结果且旧数据绝不复活。
  const lateUnit = '联查迟到有限公司'
  const lateLines = [
    { name: lateUnit, code: '1122', dir: '借', closing: '111', bands: ['111', '0', '0', '0', '0', '0'], opening: '0' },
  ]
  // 关页时旧请求仍挂起：释放后不得复活页签或旧数据。
  await closeSourceTabIfAny()
  await resetWorld({
    calculated: true, resultId: 'r-close-src', completedAt: '2027-01-02 15:00:00',
    cutoff: '2026-06-30', pending: [], records: [], worldLines: lateLines,
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows(lateUnit)
  await page.evaluate(() => window.holdAfter('aging:sources'))
  await mainEl().locator('.age table tbody tr', { hasText: lateUnit }).first().locator('button.name').dblclick()
  await page.waitForFunction(() => window.afterGates['aging:sources']?.used === true)
  await closeSourceTabIfAny()
  await page.evaluate(() => window.releaseAfter('aging:sources'))
  await page.waitForTimeout(200)
  assert.equal(await tab('余额来源').count(), 0, '关闭来源页后迟到响应不得复活页签')
  await gotoAgingTab()
  await waitRows(lateUnit)
  assert.ok((await mainEl().innerText()).includes(lateUnit), '关闭来源页后主表仍应正常显示')

  // 多截止日来源打开后回主表重算：按当前 06-30 重算，新结果替换时关闭旧来源且不用旧载荷查新结果。
  await closeSourceTabIfAny()
  await resetWorld({
    calculated: true, resultId: sharedMultiId, completedAt: '2027-01-02 15:00:00',
    cutoff: '2026-12-31', startDate: '2023-01-01', pending: [], records: [],
    cutoffLines: { '2026-06-30': multiLines0630, '2026-12-31': multiLines1231 },
    cutoffBig: multiCutoffBig,
  })
  await installMultiSegments(sharedMultiId)
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows(multiUnit)
  await mainEl().locator('.ss[data-label="结果截止日"] select').selectOption('2026-06-30')
  await page.waitForFunction(() => document.querySelector('main.front [aria-label="结果截止日"]')?.value === '2026-06-30')
  await mainEl().locator('.age table tbody tr', { hasText: multiUnit }).first().locator('button.name').dblclick()
  await page.waitForFunction(() => document.querySelectorAll('main.front .aging-sub table tbody tr').length > 0)
  await gotoAgingTab()
  await waitRows(multiUnit)
  await resetCalls()
  await mainEl().getByRole('button', { name: '重新计算' }).click()
  await page.waitForFunction(
    () => window.state.resultId !== 'shared-multi' && window.calls.some((c) => c.op === 'agingCalculate'),
  )
  await page.waitForFunction(
    () => ![...document.querySelectorAll('.book-tabs [role="tab"]')].some((t) => t.textContent?.includes('余额来源')),
  )
  const calcCall = (await agingCalls()).filter((c) => c.op === 'agingCalculate').at(-1)
  assert.equal(calcCall.a.cutoffDate, '2026-06-30', '从06-30返回主表重算仍须使用当前截止日：' + JSON.stringify(calcCall.a))
  const newResultId = await page.evaluate(() => window.state.resultId)
  assert.ok(newResultId && newResultId !== sharedMultiId)
  assert.equal(
    (await agingCalls()).filter((c) => c.op === 'aging' && c.a.view === 'sources' && c.a.resultId === newResultId).length,
    0,
    '新结果替换后不得用旧来源载荷查新结果',
  )

  // 重导/结果清空事件：关闭来源页并清掉旧表。
  await closeSourceTabIfAny()
  await resetWorld({
    calculated: true, resultId: 'r-import-src', completedAt: '2027-01-02 15:05:00',
    cutoff: '2026-06-30', pending: [], records: [], worldLines: lateLines,
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows(lateUnit)
  await mainEl().locator('.age table tbody tr', { hasText: lateUnit }).first().locator('button.name').dblclick()
  await page.waitForFunction(() => document.querySelectorAll('main.front .aging-sub table tbody tr').length > 0)
  await gotoAgingTab()
  await page.evaluate(() => {
    window.state.calculated = false
    window.state.resultId = null
    window.state.segments = null
  })
  await emitChanged('import')
  await page.waitForFunction(
    () => ![...document.querySelectorAll('.book-tabs [role="tab"]')].some((t) => t.textContent?.includes('余额来源')),
  )
  await mainEl().getByText('尚未计算账龄').waitFor()
  assert.ok(!(await mainEl().innerText()).includes('111'), '重导清空后不得残留旧来源/旧结果数字')

  // 并排显示账龄与来源时外部覆盖结果：来源页签关闭，旧数字不残留。
  await closeSourceTabIfAny()
  if ((await splitToggle.getAttribute('aria-pressed')) === 'true') await splitToggle.click()
  await resetWorld({
    calculated: true, resultId: 'r-side-old', completedAt: '2027-01-02 15:08:00',
    cutoff: '2026-06-30', pending: [], records: [], worldLines: lateLines,
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows(lateUnit)
  await mainEl().locator('.age table tbody tr', { hasText: lateUnit }).first().locator('button.name').dblclick()
  await page.waitForFunction(() => document.querySelectorAll('main.front .aging-sub table tbody tr').length > 0)
  await splitToggle.click()
  await page.waitForFunction(() => {
    const list = [...document.querySelectorAll('main:not([hidden])')]
    return (
      list.length === 2 &&
      list.some((m) => (m.innerText ?? '').includes('余额来源') && (m.innerText ?? '').includes('111')) &&
      list.some((m) => m.querySelector('.age') && (m.innerText ?? '').includes('111'))
    )
  })
  await page.evaluate(() => {
    window.state.resultId = 'r-side-new'
    window.state.completedAt = '2027-01-02 15:09:00'
    window.state.cutoff = '2026-06-30'
    window.state.worldLines = [
      { name: '联查迟到有限公司', code: '1122', dir: '借', closing: '333', bands: ['333', '0', '0', '0', '0', '0'], opening: '0' },
    ]
  })
  await emitChanged('calculate')
  await page.waitForFunction(
    () =>
      ![...document.querySelectorAll('.book-tabs [role="tab"]')].some((t) => t.textContent?.includes('余额来源')),
  )
  await gotoAgingTab()
  await page.waitForFunction(
    () => {
      const m = document.querySelector('main.front')
      return !!m?.querySelector('.age') && (m.innerText ?? '').includes('333') && !(m.innerText ?? '').includes('111')
    },
  )
  if ((await splitToggle.getAttribute('aria-pressed')) === 'true') await splitToggle.click()
  await page.waitForFunction(
    () =>
      [...document.querySelectorAll('button')].find((b) => b.textContent?.includes('并排对照'))?.getAttribute('aria-pressed') ===
      'false',
  )

  // 迟到的旧来源响应在结果被外部覆盖后返回：页签已关闭且旧数字不复活。
  await closeSourceTabIfAny()
  await resetWorld({
    calculated: true, resultId: 'r-late-old', completedAt: '2027-01-02 15:10:00',
    cutoff: '2026-06-30', pending: [], records: [], worldLines: lateLines,
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows(lateUnit)
  await page.evaluate(() => window.holdAfter('aging:sources'))
  await resetCalls()
  await mainEl().locator('.age table tbody tr', { hasText: lateUnit }).first().locator('button.name').dblclick()
  await page.waitForFunction(
    () =>
      window.afterGates['aging:sources']?.used === true &&
      document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent?.includes('余额来源'),
  )
  assert.equal(await mainEl().locator('.aging-sub table tbody tr').count(), 0, '来源响应未返回前不应有旧行')
  await page.evaluate(() => {
    window.state.resultId = 'r-late-new'
    window.state.completedAt = '2027-01-02 15:11:00'
    window.state.cutoff = '2026-06-30'
    window.state.worldLines = [
      { name: '联查迟到有限公司', code: '1122', dir: '借', closing: '222', bands: ['222', '0', '0', '0', '0', '0'], opening: '0' },
    ]
  })
  await emitChanged('calculate')
  await page.waitForFunction(
    () => ![...document.querySelectorAll('.book-tabs [role="tab"]')].some((t) => t.textContent?.includes('余额来源')),
  )
  await page.evaluate(() => window.releaseAfter('aging:sources'))
  await page.waitForTimeout(250)
  assert.equal(await tab('余额来源').count(), 0, '迟到旧来源响应不得复活已关闭页签')
  await gotoAgingTab()
  await page.waitForFunction(
    () => {
      const t = document.querySelector('main.front .age table tbody')
      return t && t.innerText.includes('222') && !t.innerText.includes('111')
    },
  )
  assert.equal(
    (await agingCalls()).filter((c) => c.op === 'aging' && c.a.view === 'sources' && c.a.resultId === 'r-late-new').length,
    0,
    '旧载荷不得查询新结果编号',
  )
  step('关页/重算/重导/并排覆盖均拒绝旧结果，迟到来源响应不复活旧数据或旧页签')

  // 11.8 verifySourcePage 按真实返回契约严格校验：页长必须等于 min(512,total-index)，并核对结果编号/截止日/总数/全量金额。
  const srcStrictDefectCases = [
    ['short-page', '本页行数'],
    ['header-amount', '金额口径'],
    ['header-cutoff', '表头截止日'],
    ['no-resultId', '缺少结果编号'],
    ['no-cutoff', '缺少截止日'],
    ['no-count', '总数无效'],
    ['no-total', '总数无效'],
  ]
  await closeSourceTabIfAny()
  for (const [i, [defect, expect]] of srcStrictDefectCases.entries()) {
    await resetWorld({
      calculated: true, resultId: 'r-src-strict-' + i, completedAt: '2027-01-02 15:20:00',
      pending: [], records: [], bigParty: { unit: unit513, count: 513, amount: '513.0000' },
      defect, defectView: 'sources',
    })
    await emitChanged('calculate')
    await gotoAgingTab()
    await ensureUnitSheet()
    await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
    await mainEl().getByLabel('搜索往来单位').fill('')
    await waitRows(unit513)
    await mainEl().getByText(unit513).first().dblclick()
    const fault = mainEl().locator('.aging-sub .fault')
    await fault.waitFor()
    const msg = await fault.innerText()
    assert.ok(msg.includes(expect), defect + ' 应报错包含“' + expect + '”，实际：' + msg)
    assert.equal(await mainEl().locator('.aging-sub table tbody tr').count(), 0, defect + ' 出错时不得残留旧行')
    await closeSourceTabIfAny()
  }
  await resetWorld()
  step('来源单页严格校验拒绝短页/表头金额与截止日不符/缺结果编号/缺截止日/缺总数，且不渲染残缺数据')

  // 新增用例结束后清理页面状态，最后断言无页面错误。
  // ---- 12. 第四阶段定向验收：方向子行、匿名分支、核查状态与一年以上后端口径 ----
  // 12.1 展开子行必须携带父行方向，单科目可展开且不重复总计，迟到旧子行不写入。
  await closeSourceTabIfAny()
  await resetWorld({
    calculated: true, resultId: 'r-p4-dir', completedAt: '2027-01-02 16:00:00',
    pending: [], records: [],
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows('南湖商贸有限公司')
  const p4NhBorrow = mainEl()
    .locator('.age table tbody tr')
    .filter({ hasText: '南湖商贸有限公司' })
    .filter({ hasText: '（借）' })
  await p4NhBorrow.locator('button.fold').click()
  await mainEl().locator('.age table tbody tr.child').first().waitFor()
  const p4NhKids = await mainEl().locator('.age table tbody tr.child').allInnerTexts()
  assert.equal(p4NhKids.length, 1, '南湖借方展开只应返回借方子行，不得混入贷方：' + JSON.stringify(p4NhKids))
  assert.ok(
    p4NhKids[0].includes('1122') && p4NhKids[0].includes('应收账款') &&
      !p4NhKids[0].includes('2202') && !p4NhKids[0].includes('应付账款'),
    '借方父行子行不得混入贷方科目：' + p4NhKids[0],
  )
  const p4ChildCall = (await agingCalls())
    .filter((c) => c.op === 'aging' && c.a.view === 'subjects' && c.a.party === '南湖商贸有限公司')
    .at(-1)
  assert.equal(p4ChildCall.a.direction, '借', '按单位展开子行必须携带父行方向：' + JSON.stringify(p4ChildCall.a))
  const p4ParentCells = (await p4NhBorrow.locator('td.num').allInnerTexts()).map((x) => x.trim())
  const p4ChildCells = (await mainEl().locator('.age table tbody tr.child td.num').allInnerTexts()).map((x) => x.trim())
  assert.deepEqual(p4ChildCells, p4ParentCells, '唯一子行必须逐档与父行一致')
  await p4NhBorrow.locator('button.fold').click()
  await page.waitForFunction(() => !document.querySelector('main.front .age table tbody tr.child'))

  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('1122')
  await page.waitForFunction(() =>
    window.calls.some((c) => c.op === 'aging' && c.a.view === 'parties' && c.a.code === '1122'),
  )
  await waitRows('华东机电有限公司')
  const p4BandBefore = await ageEl().locator('.band').first().innerText()
  const p4FootBefore = await mainEl().locator('.age table tfoot').innerText()
  const p4Hd = mainEl().locator('.age table tbody tr', { hasText: '华东机电有限公司' }).first()
  await p4Hd.locator('button.fold').click()
  await mainEl().locator('.age table tbody tr.child').first().waitFor()
  const p4OneKid = await mainEl().locator('.age table tbody tr.child').allInnerTexts()
  assert.equal(p4OneKid.length, 1, '单科目下单位仍可展开一个子行')
  assert.ok(p4OneKid[0].includes('1122') && p4OneKid[0].includes('应收账款'), p4OneKid[0])
  const p4OneCall = (await agingCalls())
    .filter((c) => c.op === 'aging' && c.a.view === 'subjects' && c.a.party === '华东机电有限公司')
    .at(-1)
  assert.equal(p4OneCall.a.code, '1122', '单科目展开子行须带当前科目条件')
  assert.equal(p4OneCall.a.direction, '借', '单科目展开子行须带父行方向')
  assert.equal(
    await ageEl().locator('.band').first().innerText(),
    p4BandBefore,
    '展开子行不得改变汇总条合计',
  )
  assert.equal(
    (await mainEl().locator('.age table tfoot').innerText()).replace(/\s+/g, ' ').trim(),
    p4FootBefore.replace(/\s+/g, ' ').trim(),
    '展开子行不得重复统计页脚合计与户数',
  )
  await p4Hd.locator('button.fold').click()
  await page.waitForFunction(() => !document.querySelector('main.front .age table tbody tr.child'))

  // 旧子行回调迟到：切筛选后释放，不得写入旧子行或抛错。
  await mainEl().getByLabel('搜索往来单位').fill('江城')
  await waitRows('江城建设集团有限公司')
  const p4Jc = mainEl().locator('.age table tbody tr', { hasText: '江城建设集团有限公司' }).first()
  await page.evaluate(() =>
    window.holdAfter('aging:subjects', (args) => args?.a?.party === '江城建设集团有限公司'),
  )
  await p4Jc.locator('button.fold').click()
  await page.waitForFunction(() => window.afterGates['aging:subjects']?.used === true)
  await mainEl().getByLabel('搜索往来单位').fill('华东')
  await page.waitForFunction(() => {
    const t = document.querySelector('main.front .age table tbody')
    return t && t.innerText.includes('华东机电有限公司') && !t.innerText.includes('江城建设')
  })
  await page.evaluate(() => window.releaseAfter('aging:subjects'))
  await page.waitForTimeout(250)
  assert.equal(await mainEl().locator('.age table tbody tr.child').count(), 0, '迟到旧子行不得写入当前筛选')
  const p4Faults = await mainEl().locator('.fault').allInnerTexts()
  assert.equal(p4Faults.length, 0, '迟到旧子行不得报错：' + JSON.stringify(p4Faults))
  await mainEl().getByLabel('搜索往来单位').fill('')
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  step('展开子行按父行方向筛选，单科目可展开且总计不重复，迟到子行不写入')

  // 12.2 匿名分支单列、真实户数与无辅助分支数区分、重名原码明确。
  const p4BranchLines = [
    { name: '真实客户甲有限公司', code: '1122', dir: '借', closing: '1000', bands: ['1000', '0', '0', '0', '0', '0'], opening: '0' },
    { name: '实名 · 无辅助 · 真实单位', code: '1122', dir: '借', closing: '500', bands: ['500', '0', '0', '0', '0', '0'], opening: '0' },
    { name: '无辅助 · 其他应收款（1121）', code: '1121', dir: '借', closing: '200', bands: ['200', '0', '0', '0', '0', '0'], opening: '0' },
    { name: '无辅助 · 其他应收款（1221）', code: '1221', dir: '借', closing: '300', bands: ['300', '0', '0', '0', '0', '0'], opening: '0' },
  ]
  await closeSourceTabIfAny()
  await resetWorld({
    calculated: true, resultId: 'r-p4-branch', completedAt: '2027-01-02 16:05:00',
    pending: [], records: [], worldLines: p4BranchLines,
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows('真实客户甲有限公司')
  const p4BranchBand = await ageEl().locator('.band').first().innerText()
  assert.ok(
    /(?:^|[^0-9])2 户/.test(p4BranchBand) && p4BranchBand.includes('无辅助分支 2 项'),
    '汇总条应区分 2 个真实户与 2 个无辅助分支：' + p4BranchBand,
  )
  assert.ok(!/(?:^|[^0-9])4 户/.test(p4BranchBand), '匿名分支不得冒充客户计入户数：' + p4BranchBand)
  const p4BranchFoot = await mainEl().locator('.age table tfoot').innerText()
  assert.ok(
    p4BranchFoot.includes('合计 · 2 户') && p4BranchFoot.includes('无辅助分支 2 项'),
    '页脚应区分真实户数与无辅助分支数：' + p4BranchFoot,
  )
  const p4BranchBody = await mainEl().locator('.age table tbody').innerText()
  assert.ok(
    p4BranchBody.includes('无辅助 · 其他应收款（1121）') &&
      p4BranchBody.includes('无辅助 · 其他应收款（1221）') &&
      p4BranchBody.includes('实名 · 无辅助 · 真实单位'),
    '匿名分支应保留后端名称与原码后缀，实名单位不误判为无辅助：' + p4BranchBody,
  )
  await mainEl()
    .locator('.age table tbody tr', { hasText: '（1121）' })
    .locator('button.name')
    .dblclick()
  await tab('余额来源').first().waitFor()
  const p4BranchReq = (await agingCalls())
    .filter((c) => c.op === 'aging' && c.a.view === 'sources')
    .at(-1).a
  assert.equal(p4BranchReq.party, '无辅助 · 其他应收款（1121）', '来源联查必须按后端完整匿名名称精确匹配')
  assert.equal(p4BranchReq.partyName, '无辅助 · 其他应收款（1121）')
  assert.equal(p4BranchReq.direction, '借')
  await page.keyboard.press('Escape')
  await page.waitForFunction(
    () => document.querySelector('.book-tabs [role="tab"][aria-selected="true"]')?.textContent?.includes('账龄分析'),
  )
  step('匿名分支单列显示原码后缀，真实户数与无辅助分支数分别统计，联查按完整名称')

  // 12.3 pending=0 且预览阻断不标已核实；核对通过不冒充人工；未算不显示已核；保存时间不变。
  await resetWorld({
    calculated: true, resultId: 'r-p4-preview', completedAt: '2027-01-02 16:10:00',
    pending: [], records: [], blockPreview: true,
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await waitRows()
  const p4DiffBtn = mainEl().getByRole('button', { name: '核查预览 · 查看核对差异', exact: true })
  await p4DiffBtn.waitFor()
  assert.equal(await mainEl().getByRole('button', { name: '已核实', exact: true }).count(), 0, '预览阻断不得标已核实')
  assert.ok(
    (await ageEl().innerText()).includes('已保存 · 完成于 2027-01-02 16:10:00'),
    '保存标记时间应保持原样',
  )
  await p4DiffBtn.click()
  await page.waitForFunction(() =>
    (document.querySelector('main.front .age table')?.innerText ?? '').includes('原账与列示差额'),
  )
  assert.equal(
    await mainEl().getByRole('button', { name: '原账核对', exact: true }).getAttribute('aria-pressed'),
    'true',
    '查看核对差异应可达原账核对',
  )
  const detailsText = await ageEl().innerText()
  assert.doesNotMatch(detailsText, /结果已清空，请重新计算/, '已取得新结果后不能残留清空提示')
  assert.doesNotMatch(await ageEl().locator('.band').first().innerText(), /0 个科目|双击金额查看来源/,
    '核对页面不能显示空主表的科目数或主表联查提示')
  for (const text of ['跨年分户核对未通过', '起算日余额缺少依据', '截止日余额缺少依据',
    '上年末', '本年初', '差额', '起算日原科目', '截止日原科目', '原表', '滚算', '112201', '112202', '-0.0001'])
    assert.ok(detailsText.includes(text), '原账核对缺少 ' + text)
  const bridge = ageEl().locator('tr', { hasText: '跨年甲户' })
  assert.match(await bridge.innerText(), /112201.*跨年甲户.*123[.]00.*100[.]00.*-23[.]00/)
  assert.match(await ageEl().locator('tr', { hasText: '跨年乙户' }).innerText(), /缺上年末.*无依据.*30[.]00.*无依据/)
  await shot('10_原账核对差异')
  step('核对差异展示起止控制数、滚算依据、跨年分户和缺失值，保留万分之一元差额')
  const p4PreviewHint = await mainEl().locator('[aria-label="导出范围"]').innerText()
  assert.ok(
    p4PreviewHint.includes('预览状态：核查预览（存在核对阻断项，仅作预览稿，非正式结果）'),
    '原预览导出提示应保持：' + p4PreviewHint,
  )

  await resetWorld({
    calculated: true, resultId: 'r-p4-pass', completedAt: '2027-01-02 16:20:00',
    pending: [], records: [], blockPreview: false,
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await waitRows()
  const p4Pass = mainEl().getByRole('button', { name: '核对通过', exact: true })
  await p4Pass.waitFor()
  assert.equal(await mainEl().getByRole('button', { name: '已核实', exact: true }).count(), 0, '均通过应显示核对通过而非已核实')
  assert.ok(
    (await ageEl().innerText()).includes('已保存 · 完成于 2027-01-02 16:20:00'),
    '核对通过状态不改变保存标记时间',
  )

  const p4Pending = {
    id: 't-p4', from: '东润商贸有限公司', to: '南湖商贸有限公司', code: '1122', codeName: '应收账款',
    amount: '86000', date: '2026-07-06', voucherTo: '转-026', voucherToKey: '[202607,"转","026"]',
    originalDate: '2024-04-22', originalVoucher: '记-102', originalKey: '[202404,"记","102"]',
    share: '86000', basis: '第四阶段核实明细查看',
  }
  await resetWorld({
    calculated: true, resultId: 'r-p4-pending', completedAt: '2027-01-02 16:25:00',
    pending: [p4Pending], records: [], pendingAmount: '86000',
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await waitRows()
  await mainEl().getByRole('button', { name: '待核实 1', exact: true }).click()
  const p4ReviewDlg = page.locator('dialog[aria-label="核对转户"]')
  await p4ReviewDlg.waitFor()
  const p4ReviewText = await p4ReviewDlg.innerText()
  assert.ok(
    p4ReviewText.includes('东润商贸有限公司') && p4ReviewText.includes('南湖商贸有限公司'),
    '有待核实应可查看核实明细：' + p4ReviewText.slice(0, 200),
  )
  await p4ReviewDlg.getByRole('button', { name: '取消' }).click()
  await p4ReviewDlg.waitFor({ state: 'detached' })

  await resetWorld({ calculated: false, pending: [], records: [] })
  await emitChanged('settings')
  await gotoAgingTab()
  await mainEl().getByText('尚未计算账龄').waitFor()
  const p4EmptyText = await ageEl().innerText()
  assert.ok(
    !p4EmptyText.includes('已核实') && !p4EmptyText.includes('核对通过') && !p4EmptyText.includes('查看核对差异'),
    '未算时不得显示已核或核对通过：' + p4EmptyText.slice(0, 300),
  )
  step('预览阻断显示查看核对差异可达原账核对，通过显示核对通过，待核可看明细，未算不标已核')

  // 上一场景确实联查过来源，从新场景开始独立记录全部请求。
  assert.ok((await agingCalls()).some(c => c.a.view === 'sources' && c.a.resultId === 'r-p4-branch'))
  await resetCalls()
  // 12.4 单科目“一年以上”走 query.rs olderThanDays=365：365 不算 366 算，跨界 spanned 单列，自定单档准确，切筛选晚回不覆盖。
  const p4OlderWorld = [
    {
      name: '甲客户有限公司', code: '1122', dir: '借', closing: '390',
      bands: ['340', '0', '50'], opening: '50',
      entries: [
        { amount: '100', days: 365, source: '', bucket: 0 },
        { amount: '200', days: 366, source: '', bucket: 0 },
        { amount: '40', days: 400, source: '期初余额(300-400天)', bucket: 0 },
        { amount: '50', days: 1000, source: '期初余额(900-1000天)', bucket: 2 },
      ],
    },
    {
      name: '丙分公司', code: '1122', dir: '借', closing: '80',
      bands: ['80', '0', '0'], opening: '0',
      entries: [{ amount: '80', days: 400, source: '', bucket: 0 }],
    },
    {
      name: '乙供应商有限公司', code: '2202', dir: '贷', closing: '70',
      bands: ['0', '0', '70'], opening: '0',
      entries: [{ amount: '70', days: 500, source: '', bucket: 2 }],
    },
  ]
  await closeSourceTabIfAny()
  await resetWorld({
    calculated: true, resultId: 'r-p4-old', completedAt: '2027-01-02 16:30:00',
    pending: [], records: [], limits: [400, 800], worldLines: p4OlderWorld,
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows('甲客户有限公司')
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('1122')
  await page.waitForFunction(() => {
    const band = document.querySelector('main.front .age .band')?.innerText ?? ''
    return /一年以上\s*330(?:\.0+)?/.test(band) && /期初区间跨阈值\s*40(?:\.0+)?/.test(band)
  })
  const p4OldCall = (await agingCalls())
    .filter((c) => c.op === 'aging' && c.a.view === 'parties' && c.a.olderThanDays === 365)
    .at(-1)
  assert.equal(p4OldCall.a.code, '1122', '一年以上查询应带当前科目条件')
  assert.equal(p4OldCall.a.cutoffDate, '2026-12-31', '一年以上查询应带当前截止日/结果上下文')
  assert.equal(p4OldCall.a.all, true, '一年以上查询取聚合结果集')
  assert.equal(p4OldCall.a.search, undefined, '空搜索不带搜索条件')
  assert.ok(
    (await agingCalls()).every((c) => !(c.op === 'aging' && c.a.view === 'sources')),
    '一年以上汇总不得借余额来源明细或前端重算',
  )
  const allBand = await ageEl().locator('.band').first().innerText()
  assert.match(allBand, /筛选合计.*借方[^0-9]+470[.]00/, '甲客户390加丙分公司80应为470：' + allBand)
  // 390 是甲户余额。分别检查全科目及仅甲户，不能把丙户的 80 从科目总额中扣掉。
  await mainEl().getByLabel('搜索往来单位').fill('甲')
  await page.waitForFunction(() => document.querySelector('main.front .age .band')?.innerText.includes('250.00'))
  const p4OldBand = await ageEl().locator('.band').first().innerText()
  assert.match(p4OldBand, /借方[^0-9]+390[.]00/)
  assert.ok(p4OldBand.includes('一年以上'), '保留一年以上提示')
  assert.ok(/筛选合计/.test(p4OldBand) && /390/.test(p4OldBand), '保留当前筛选总额：' + p4OldBand)
  await mainEl().getByLabel('搜索往来单位').fill('甲')
  await page.waitForFunction(() => {
    const band = document.querySelector('main.front .age .band')?.innerText ?? ''
    return /一年以上\s*250(?:\.0+)?/.test(band) && /期初区间跨阈值\s*40(?:\.0+)?/.test(band)
  })
  const p4OldSearchCall = (await agingCalls())
    .filter((c) => c.op === 'aging' && c.a.view === 'parties' && c.a.olderThanDays === 365)
    .at(-1)
  assert.equal(p4OldSearchCall.a.search, '甲', '一年以上查询应保留当前搜索条件')
  assert.equal(p4OldSearchCall.a.code, '1122')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await page.waitForFunction(() => {
    const band = document.querySelector('main.front .age .band')?.innerText ?? ''
    return /一年以上\s*330(?:\.0+)?/.test(band)
  })

  // 切筛选晚回：旧 1122 汇总不得覆盖新 2202 结果。
  await closeSourceTabIfAny()
  await resetWorld({
    calculated: true, resultId: 'r-p4-old-late', completedAt: '2027-01-02 16:35:00',
    pending: [], records: [], limits: [400, 800], worldLines: p4OlderWorld,
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows('甲客户有限公司')
  await page.evaluate(() =>
    window.holdAfter('aging:parties', (args) => args?.a?.view === 'parties' && args?.a?.olderThanDays === 365),
  )
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('1122')
  await page.waitForFunction(() => window.afterGates['aging:parties']?.used === true)
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('2202')
  await page.waitForFunction(() => {
    const band = document.querySelector('main.front .age .band')?.innerText ?? ''
    return /一年以上\s*70(?:\.0+)?/.test(band) && /期初区间跨阈值\s*0(?:\.0+)?/.test(band)
  })
  await page.evaluate(() => window.releaseAfter('aging:parties'))
  await page.waitForTimeout(300)
  const p4LateBand = await ageEl().locator('.band').first().innerText()
  assert.ok(!/一年以上\s*330/.test(p4LateBand) && !/一年以上\s*250/.test(p4LateBand), '迟到旧筛选汇总不得覆盖新筛选：' + p4LateBand)
  assert.match(p4LateBand, /一年以上\s*70(?:\.0+)?/)

  // 单档自定档（无上限一档）仍以批次天数判定，不依赖分档数组下标。
  await resetWorld({
    calculated: true, resultId: 'r-p4-old-one', completedAt: '2027-01-02 16:40:00',
    pending: [], records: [], limits: [], worldLines: p4OlderWorld,
  })
  await emitChanged('calculate')
  await gotoAgingTab()
  await ensureUnitSheet()
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('')
  await mainEl().getByLabel('搜索往来单位').fill('')
  await waitRows('甲客户有限公司')
  await mainEl().locator('.ss[data-label="科目范围"] select').selectOption('1122')
  await page.waitForFunction(() => {
    const band = document.querySelector('main.front .age .band')?.innerText ?? ''
    return /一年以上\s*330(?:\.0+)?/.test(band) && /期初区间跨阈值\s*40(?:\.0+)?/.test(band)
  })
  step('单科目一年以上按后端 olderThanDays=365 聚合，365不计366计、跨界spanned单列、自定档与晚回均正确')

  await resetWorld({
    calculated:true, resultId:'r-90', limits:[90], worldLines:[{
      name:'九十天测试户', code:'1122', dir:'借', closing:'135', bands:['0','135'], opening:'0',
      entries:[{days:120,amount:'120',bucket:1},{days:366,amount:'15',bucket:1}],
    }],
  })
  await emitChanged('calculate')
  await waitRows('九十天测试户')
  await page.waitForFunction(() => document.querySelector('main.front .age .band')?.innerText.includes('15.00'))
  assert.match(await ageEl().locator('.band').first().innerText(), /一年以上[^0-9]+15[.]00/)
  assert.ok((await agingCalls()).every(c => c.a.view !== 'sources'))
  step('首档90天时，120天款不计入一年以上，366天款计入')
  await ageEl().getByLabel('科目范围').selectOption('')
  await resetWorld()
  await emitChanged()
  step('五阶桌面联调补充验收完成')
  await checkExtra(page, step)

  await page.evaluate(() => { window.state.statusError = '账龄计算结果版本已过期，请重新计算' })
  await gotoAgingTab()
  await ageEl().locator('.fault').filter({hasText:'版本已过期'}).waitFor()
  assert.doesNotMatch(await ageEl().innerText(), /尚未计算账龄/)
  assert.match(await ageEl().locator('.empty').innerText(), /旧账龄结果已失效，请重新计算/)
  await page.evaluate(() => { window.state.statusError = '' })
  await resetCalls()
  await ageEl().locator('.empty').getByRole('button', {name:'重新计算'}).click()
  await waitRows()
  assert.deepEqual(Object.keys((await lastAging('agingCalculate')).a), ['jobId'])
  step('首次打开状态已过期，重算沿用后端保存的日期和规则并恢复主表')

  assert.deepEqual(errors, [], '不应有页面错误或外部请求：' + errors.join('\n'))
  console.log('账龄界面行为验收全部通过，共 ' + stepCount + ' 项')
} finally {
  await browser.close()
}
