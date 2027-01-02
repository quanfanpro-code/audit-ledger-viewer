import { call } from './Import'

// 账龄前端接口封装：全部走账套的 op 约定，金额为精确元字符串（后端按整数万分之一元计算）。
// 字段以 src-tauri/src/aging/query.rs 与 store.rs 的实际返回为准；汇总视图使用 all:true 一次取全并核对 pages 元数据，
// 余额来源页按行偏移逐页读取（每页最多 512 行）并核对本页契约。
// 日期一律 YYYY-MM-DD；limitsDays 为连续递增的分档上限（天），末档不封顶；空数组表示一档不限账龄。
// 已保存/试算结果一旦查询，所有明细视图都必须带 resultId 与 cutoffDate；分页 index 是
// 从 0 开始的行偏移（0、512、1024…），total/count 为筛选后的真实总行数。

export type AgingStatus = {
  view?: 'status'
  state: 'not_calculated' | 'ready'
  trial?: boolean
  resultId?: string
  startDate?: string
  cutoffDate?: string
  completedAt?: string
  defaultStart?: string
  defaultCutoff?: string
  limitsDays: number[]
  includeBills: boolean
  subjectScope?: { level: string; category: string }[]
  subjects?: string[]
  preview?: boolean
  pendingCount?: number
  pendingAmount?: string
  exportable?: boolean
  openingSource?: string
  rows?: number
  cutoffDates?: string[]
  sections?: AgingSection[]
}
export type AgingSection = {
  cutoffDate: string
  rows: number
  pendingCount: number
  pendingAmount: string
  preview: boolean
  exportable: boolean
}

// 一行 = 某对象（单位或科目）在某方向上的余额与分档；同一对象兼有借贷时后端返回两行。
// 字段与 query.rs 的 subjects/parties 行一致：key/rowId/direction/bands/units 等。
export type AgingRow = {
  key: string
  rowId?: string
  name: string
  dir?: '借' | '贷'
  direction?: 'debit' | 'credit'
  closing: string
  bands: string[]
  opening: string
  count?: number
  units?: number
  unit?: string
  code?: string
  codes?: string[]
  spanned?: string
  cells?: string[]
}

// 后端表头合计（筛选后全量；键为 closing、band0…bandN、opening、spanned）。
export type AgingTotals = Record<string, string | string[]>

export type AgingPageMeta = { index: number; returned: number }

export type AgingRows = {
  view?: string
  total: number
  count?: number
  rows: AgingRow[]
  totals?: AgingTotals
  index?: number
  returned?: number
  pages?: AgingPageMeta[]
  hasMore?: boolean
  rows_total?: number
  resultId?: string
  cutoffDate?: string
  startDate?: string
  limitsDays?: number[]
  bands?: string[]
  bandLabels?: string[]
  cols?: string[]
  colKeys?: string[]
  colTypes?: Record<string, string>
  preview?: boolean
  trial?: boolean
  openingSource?: string
}

// 每个结果查询必须携带的定位条件：当前结果编号与截止日。
export type AgingCtx = { resultId: string; cutoffDate: string }

export type AgingSourceQuery = {
  /** 发起联查时主表当前结果编号与截止日；来源页据此按当前日期查状态并核对上下文。 */
  resultId?: string
  cutoffDate?: string
  party?: string
  partyName?: string
  code?: string
  codeName?: string
  direction?: '借' | '贷'
  band?: number // -1 期末余额（全部未清批次）；0..n-1 单档；-2 其中期初带入
  olderThanDays?: number
}

export type AgingSourceRow = {
  unit: string
  code: string
  codeName: string
  rawCode?: string
  rawName?: string
  from: string
  voucher: string
  voucherKey: string
  memo: string
  amount: string
  days: number | string
  daysText?: string
  band: number
  bandName?: string
  note: string
  kind: '凭证' | '期初' | '承接'
  crossed?: boolean
  rowId?: string
}
export type AgingSources = Omit<AgingRows, 'rows'> & {
  header: {
    title: string
    startDate: string
    cutoffDate: string
    band: number
    bandName: string
    amount: string
    count: number
  }
  rows: AgingSourceRow[]
  total?: number
}

export type AgingReconcileRow = {
  code: string
  name: string
  dir: string
  opening: string
  dr: string
  cr: string
  closing: string
  bands: string
  diff: string
  postClosing?: string
  adjust?: string
  control?: string | null
  controlGap?: string | null
  preOk?: boolean
  units?: number
  rowId?: string
  cells?: string[]
}
type SubjectCheck = {
  raw: string
  code: string
  top: boolean
  basis: string
  control: string
  parts: string
  gap: string
}
type YearBridge = {
  raw: string
  unit: string
  year: number
  status: string
  blocking: boolean
  previous: string | null
  opening: string | null
  gap: string | null
}
export type AgingReconcile = {
  subjectStart?: SubjectCheck[]
  subjectCutoff?: SubjectCheck[]
  yearBridges?: YearBridge[]
  yearObservations?: YearBridge[]
  startDetails?: string[]
  cutoffDetails?: string[]
  blockers?: string[]
  partyCutoff?: { raw: string; code: string; unit: string; eod: string; aged: string; gap: string }[]
  startGaps?: { code: string; gap: string; unknown: boolean }[]
  notes: string[]
  rows: AgingReconcileRow[]
  totals?: AgingTotals
  resultId?: string
  cutoffDate?: string
  cols?: string[]
  colKeys?: string[]
  offsets?: any[]
  reclass?: any[]
  [key: string]: unknown
}

export type AgingPendingRow = {
  row: number
  date: string
  voucher: string
  voucherKey?: string
  party: string
  code: string
  codeName: string
  direction: string
  amount: string
}

export type AgingPending = {
  id: string
  from: string
  to: string
  code: string
  codeName: string
  amount: string
  date: string
  voucherTo: string
  voucherToKey: string
  originalDate: string
  originalVoucher: string
  originalKey: string
  share: string
  basis: string
  keys?: [string, string][]
  closingKeys?: [string, string][]
  /** 原始候选账行（三行及以上不默认取前两行，须由用户明确选择转出/转入行）。 */
  rows?: AgingPendingRow[]
  rowCount?: number
  needsPair?: boolean
}
export type AgingRecord = {
  id: string
  time: string
  object: string
  from?: string
  to?: string
  code: string
  codeName?: string
  amount: string
  originalAmount?: string
  share?: string
  date?: string
  voucherTo?: string
  voucherToKey?: string
  originalDate?: string
  originalVoucher?: string
  originalKey?: string
  decision: string
  basis: string
  prior?: string
  status: string
  batch?: string
  reversal?: string
  orderBasis?: string
  originDirection?: string
  needsReverify?: boolean
}
export type AgingReviews = {
  view?: string
  pending: AgingPending[]
  records: AgingRecord[]
  pendingCount: number
  pendingAmount: string
  total?: number
  /** 旧计算结果已失效（清理残留、依据变化等）：页面须提示需重算，不得冒充 0 待办。 */
  staleResult?: boolean
  staleMessage?: string
}

export type AgingOpeningRow = {
  code: string
  name: string
  party: string
  dir: string
  balance: string
  bands: string[]
  source: string
  defaultBands?: string[]
  saved?: boolean
  leaves?: { code: string; name: string; dir: string; balance: string }[]
  extra?: boolean
  decomposed?: boolean
  partyKey?: string
  file?: string
  sheet?: string
  row?: number
  basis?: string
  confirmed?: boolean
  explicit?: boolean
  touched?: boolean
  restore?: boolean
}
export type AgingOpeningControl = {
  code: string
  name: string
  dir: string
  bookTotal: string
  controlTotal: string
  gap: string
  balanced: boolean
}
export type AgingOpening = {
  view?: string
  startDate: string
  bandCount?: number
  limitsDays?: number[]
  rows: AgingOpeningRow[]
  controls?: AgingOpeningControl[]
  gaps?: AgingOpeningControl[]
  warnings?: string[]
}

export type AgingImportPreview = {
  file: string
  sheet: string
  issues: string[]
  decomposed?: number
  rows: AgingOpeningRow[]
}

// ---- 精确十进制（万分之一元）运算：展示合计不用 JS 浮点，不产生 NaN ----

/** 元十进制字符串 → 万分之一元整数（最多 4 位小数；空值/非法按 0，绝不产生 NaN）。 */
export function dec4(v: string | number | undefined | null): bigint {
  if (v == null) return 0n
  let s = String(v).trim().replace(/,/g, '').replace(/，/g, '')
  if (!s || s === '-' || s === '+') return 0n
  let neg = false
  if (s.startsWith('-')) {
    neg = true
    s = s.slice(1)
  } else if (s.startsWith('+')) {
    s = s.slice(1)
  }
  if (!/^\d*(\.\d*)?$/.test(s) || s === '.' || s === '') return 0n
  const [whole, frac = ''] = s.split('.')
  let n = (whole ? BigInt(whole) : 0n) * 10000n + BigInt((frac + '0000').slice(0, 4))
  return neg ? -n : n
}

/** 万分之一元整数 → 精确四位小数字符串。 */
export function fmtDec4(v: bigint): string {
  const neg = v < 0n
  const a = neg ? -v : v
  const frac = (a % 10000n).toString().padStart(4, '0')
  return (neg ? '-' : '') + (a / 10000n).toString() + '.' + frac
}

/** 精确求和，返回四位小数字符串。 */
export function sumDec(list: (string | number | undefined | null)[]): string {
  let n = 0n
  for (const v of list) n += dec4(v)
  return fmtDec4(n)
}

export function addDec(a: string | number | undefined | null, b: string | number | undefined | null): string {
  return fmtDec4(dec4(a) + dec4(b))
}

/** 精确比较：a<b 返回负数，a>b 返回正数。 */
export function cmpDec(a: string | number | undefined | null, b: string | number | undefined | null): number {
  const x = dec4(a)
  const y = dec4(b)
  return x < y ? -1 : x > y ? 1 : 0
}

function needCtx(ctx: AgingCtx | undefined): AgingCtx {
  if (!ctx || !ctx.resultId || !ctx.cutoffDate)
    throw new Error('账龄结果尚未就绪或缺少结果编号，请刷新后重试')
  return ctx
}

// 后端每页 512 行；界面统一带 all:true 一次取全，但仍逐一核对 pages 元数据、
// 结果编号、截止日、总数、返回行数与行身份，任何不一致立即报错，不靠截断掩盖。
const PAGE = 512
const AMOUNT_RE = /^-?\d+(?:\.\d+)?$/
function verifyRow(r: any, index: number, keys: string[], requireAmounts: string[]): void {
  if (!r || typeof r !== 'object') throw new Error(`账龄第 ${index + 1} 行数据无效`)
  const id = r.rowId
  if (typeof id !== 'string' || !id.trim())
    throw new Error(`账龄第 ${index + 1} 行缺少行身份 rowId，无法核对分页`)
  for (const key of keys) {
    if (typeof r[key] !== 'string' || !r[key].trim())
      throw new Error(`账龄第 ${index + 1} 行缺少 ${key}`)
  }
  for (const key of requireAmounts) {
    if (r[key] == null) throw new Error(`账龄第 ${index + 1} 行缺少金额 ${key}`)
    if (!AMOUNT_RE.test(String(r[key])))
      throw new Error(`账龄第 ${index + 1} 行金额 ${key} 无法核对：${String(r[key])}`)
  }
  // 分户/科目/来源行的 bands 是各档金额数组；原账核对行的 bands 是“对抵后分档合计”单个金额（已在上面的金额校验中核对）。
  if (r.bands != null && !requireAmounts.includes('bands')) {
    if (!Array.isArray(r.bands)) throw new Error(`账龄第 ${index + 1} 行分档不是数组`)
    for (const v of r.bands)
      if (!AMOUNT_RE.test(String(v)))
        throw new Error(`账龄第 ${index + 1} 行分档金额无法核对：${String(v)}`)
  }
}

// 统一取全（汇总视图）：all:true 一次返回整页集合并带 pages 元数据；仍保留对结果编号、截止日、
// 总数、页间连续、超总行数、行身份和金额的校验。
export async function fetchAll(
  ctx: AgingCtx,
  base: Record<string, unknown>,
  check: { keys?: string[]; amounts?: string[] } = {},
): Promise<any> {
  const ask = { ...base, resultId: ctx.resultId, cutoffDate: ctx.cutoffDate, all: true }
  const first = await call<any>('aging', ask)
  if (!first || typeof first !== 'object') throw new Error('账龄接口返回为空，请刷新后重试')
  if (first.resultId && first.resultId !== ctx.resultId)
    throw new Error('账龄结果编号已变化，请刷新后重试')
  if (first.cutoffDate && first.cutoffDate !== ctx.cutoffDate)
    throw new Error(`账龄截止日不符（请求 ${ctx.cutoffDate}，返回 ${first.cutoffDate}），请刷新后重试`)
  const total = Number(first.total ?? first.count)
  if (!Number.isInteger(total) || total < 0) throw new Error('账龄分页总数无效')
  if (first.count != null && Number(first.count) !== total)
    throw new Error(`账龄总数不一致（total ${total} / count ${first.count}）`)
  if (Number(first.index ?? 0) !== 0) throw new Error('账龄取全响应起始位置不是 0')
  if (first.hasMore !== false) throw new Error('账龄取全响应仍标记还有未返回行，拒绝视为完整')
  if (!Array.isArray(first.rows)) throw new Error('账龄取全响应缺少行数组')
  if (first.rows.length !== total)
    throw new Error(`账龄返回行数（${first.rows.length}）与总数（${total}）不符，拒绝截断或补行`)
  if (first.returned != null && Number(first.returned) !== total)
    throw new Error(`账龄返回行数标记（${first.returned}）与总数（${total}）不符`)
  const pages: AgingPageMeta[] = first.pages
  if (!Array.isArray(pages)) throw new Error('账龄取全响应缺少 pages 分页元数据')
  let pos = 0
  for (const [i, p] of pages.entries()) {
    const index = Number(p?.index)
    const returned = Number(p?.returned)
    if (!Number.isInteger(index) || !Number.isInteger(returned))
      throw new Error(`账龄分页元数据第 ${i + 1} 段无效`)
    if (index !== pos)
      throw new Error(`账龄分页元数据不连续：第 ${i + 1} 段起点 ${index}，应为 ${pos}`)
    if (returned <= 0 || returned > PAGE)
      throw new Error(`账龄分页元数据段长度异常：${returned}`)
    pos += returned
    if (pos > total)
      throw new Error(`账龄分页元数据超出总行数（${pos} > ${total}），拒绝读取`)
  }
  if (pos !== total) throw new Error(`账龄分页元数据合计 ${pos} 与总数 ${total} 不符`)
  if (pages.length !== (total === 0 ? 0 : Math.ceil(total / PAGE)))
    throw new Error(`账龄分页元数据段数 ${pages.length} 与总数 ${total} 不符`)
  const seen = new Set<string>()
  const keys = check.keys ?? []
  const amounts = check.amounts ?? []
  first.rows.forEach((r: any, i: number) => {
    verifyRow(r, i, keys, amounts)
    if (seen.has(r.rowId)) throw new Error(`账龄分页出现重复行身份：${r.rowId}`)
    seen.add(r.rowId)
  })
  return { ...first, rows: first.rows, total, count: total }
}

// 余额来源单页读取：index 为行偏移（0、512…），不带 all；按真实后端返回契约逐项核对
// 结果编号、截止日（响应与表头）、总数、本页起点、严格页长（min(512, 总数-起点)）、
// 下一页标记、表头笔数与表头/全量合计金额口径、页内行身份唯一与金额格式，不靠截断掩盖。
function verifySourcePage(raw: any, ctx: AgingCtx, index: number): AgingSources {
  if (!raw || typeof raw !== 'object') throw new Error('账龄接口返回为空，请刷新后重试')
  if (typeof raw.resultId !== 'string' || !raw.resultId.trim())
    throw new Error('余额来源响应缺少结果编号，请刷新后重试')
  if (raw.resultId !== ctx.resultId)
    throw new Error('账龄结果编号已变化，请刷新后重试')
  if (typeof raw.cutoffDate !== 'string' || !raw.cutoffDate.trim())
    throw new Error('余额来源响应缺少截止日，请刷新后重试')
  if (raw.cutoffDate !== ctx.cutoffDate)
    throw new Error(`账龄截止日不符（请求 ${ctx.cutoffDate}，返回 ${raw.cutoffDate}），请刷新后重试`)
  if (raw.total == null || raw.count == null) throw new Error('账龄分页总数无效')
  const total = Number(raw.total)
  if (!Number.isInteger(total) || total < 0) throw new Error('账龄分页总数无效')
  if (Number(raw.count) !== total)
    throw new Error(`账龄总数不一致（total ${total} / count ${raw.count}）`)
  if (!Number.isInteger(Number(raw.index)) || Number(raw.index) !== index)
    throw new Error(`余额来源返回页起点 ${raw.index} 与请求 ${index} 不符，拒绝错页`)
  if (!Array.isArray(raw.rows)) throw new Error('余额来源响应缺少行数组')
  const returned = Number(raw.returned)
  if (!Number.isInteger(returned) || returned < 0 || returned > PAGE)
    throw new Error(`余额来源本页返回行数标记异常：${raw.returned}`)
  if (returned !== raw.rows.length)
    throw new Error(`余额来源返回行数（${raw.rows.length}）与本页标记（${returned}）不符，拒绝截断或补行`)
  const expect = Math.min(PAGE, Math.max(0, total - index))
  if (returned !== expect)
    throw new Error(
      `余额来源本页行数（${returned}）与真实分页约定不符（起点 ${index}、共 ${total} 笔应返回 ${expect} 行），拒绝截断或补行`,
    )
  if (raw.hasMore !== index + returned < total)
    throw new Error('余额来源是否还有下一页标记与总数不符')
  if (!raw.header || typeof raw.header !== 'object')
    throw new Error('余额来源响应缺少表头')
  if (Number(raw.header.count) !== total)
    throw new Error(`余额来源表头笔数（${raw.header.count}）与总数（${total}）不符`)
  if (raw.header.cutoffDate !== ctx.cutoffDate)
    throw new Error(
      `余额来源表头截止日（${raw.header.cutoffDate}）与请求截止日（${ctx.cutoffDate}）不符，请刷新后重试`,
    )
  if (!raw.totals || typeof raw.totals !== 'object' || typeof raw.totals.amount !== 'string' || !AMOUNT_RE.test(raw.totals.amount))
    throw new Error('余额来源全量金额合计无效')
  if (typeof raw.header.amount !== 'string' || !AMOUNT_RE.test(raw.header.amount))
    throw new Error('余额来源表头金额无效')
  if (dec4(raw.header.amount) !== dec4(raw.totals.amount))
    throw new Error(
      `余额来源全量金额口径不一致（表头 ${raw.header.amount} / 合计 ${raw.totals.amount}），拒绝错口径数据`,
    )
  const seen = new Set<string>()
  raw.rows.forEach((r: any, i: number) => {
    verifyRow(r, i, ['unit', 'code'], ['amount'])
    if (seen.has(r.rowId)) throw new Error(`账龄分页出现重复行身份：${r.rowId}`)
    seen.add(r.rowId)
  })
  return { ...raw, rows: raw.rows, total, count: total }
}

// 查询只读；save 的写操作在同一事务清空当前账龄结果。
export const aging = {
  status: (cutoffDate?: string) =>
    call<AgingStatus>('aging', { view: 'status', ...(cutoffDate ? { cutoffDate } : {}) }),
  parties: (
    ctx: AgingCtx | undefined,
    a: { code?: string; search?: string; direction?: string; olderThanDays?: number } = {},
  ) =>
    fetchAll(needCtx(ctx), { view: 'parties', ...a }, {
      keys: ['key', 'dir'],
      amounts: a.olderThanDays != null ? ['closing', 'opening', 'spanned'] : ['closing', 'opening'],
    }) as Promise<AgingRows>,
  subjects: (
    ctx: AgingCtx | undefined,
    a: { party?: string; code?: string; direction?: string; search?: string; olderThanDays?: number } = {},
  ) =>
    fetchAll(needCtx(ctx), { view: 'subjects', ...a }, {
      keys: ['key', 'code', 'dir'],
      amounts: a.olderThanDays != null ? ['closing', 'opening', 'spanned'] : ['closing', 'opening'],
    }) as Promise<AgingRows>,
  unitSubjects: (ctx: AgingCtx | undefined, party: string, code?: string, direction?: string) =>
    fetchAll(
      needCtx(ctx),
      { view: 'subjects', party, ...(code ? { code } : {}), ...(direction ? { direction } : {}) },
      { keys: ['key', 'code', 'dir'], amounts: ['closing', 'opening'] },
    ) as Promise<AgingRows>,
  subjectUnits: (ctx: AgingCtx | undefined, code: string, direction?: string) =>
    fetchAll(
      needCtx(ctx),
      { view: 'parties', code, ...(direction ? { direction } : {}) },
      { keys: ['key', 'dir'], amounts: ['closing', 'opening'] },
    ) as Promise<AgingRows>,
  sources: async (ctx: AgingCtx | undefined, q: AgingSourceQuery, index = 0) => {
    const c = needCtx(ctx)
    const raw = await call<any>('aging', {
      view: 'sources',
      ...q,
      resultId: c.resultId,
      cutoffDate: c.cutoffDate,
      index,
    })
    return verifySourcePage(raw, c, index)
  },
  reconcile: async (ctx: AgingCtx | undefined) =>
    (await fetchAll(needCtx(ctx), { view: 'reconcile' }, {
      keys: ['code', 'dir'],
      amounts: ['opening', 'dr', 'cr', 'closing', 'bands', 'diff', 'postClosing', 'adjust'],
    })) as AgingReconcile,
  reviews: () => call<AgingReviews>('aging', { view: 'reviews' }),
  opening: (startDate?: string) =>
    call<AgingOpening>('aging', { view: 'opening', ...(startDate ? { startDate } : {}) }),
  accounts: () => call<[string, string][]>('accountNames'),
}

export const agingCalculate = (a: {
  jobId: string
  startDate?: string
  cutoffDate?: string
  limitsDays?: number[]
  includeBills?: boolean
  subjectScope?: { level: string; category: string }[]
}) =>
  call<{
    saved: boolean
    resultId: string
    startDate: string
    cutoffDate: string
    cutoffDates: string[]
  }>('agingCalculate', a)

export const agingSettings = (a: {
  save?: boolean
  startDate?: string
  cutoffDate?: string
  limitsDays?: number[]
  includeBills?: boolean
  subjectScope?: { level: string; category: string }[]
  opening?: AgingOpeningRow[]
}) =>
  call<{ saved?: boolean; cleared?: boolean; revision?: number; validated?: boolean }>(
    'agingSettings',
    a,
  )

export const agingReview = (a: {
  id: string
  decision: '承接原款' | '按新款计龄' | '退回待核实' | '排除'
  basis?: string
  amount?: string
  cutoffDate?: string
  batch?: string
  reversal?: string
  orderBasis?: string
  originDirection?: string
  sourceRow?: number
  targetRow?: number
}) => call<{ ok: boolean; saved?: boolean; cleared?: boolean; revision?: number }>('agingReview', a)

export const agingImport = () =>
  call<AgingImportPreview | null>('agingImport', { preview: true })

export const agingTemplate = () =>
  call<{ path: string } | null>('agingTemplate', {})

export const agingExport = (a: { jobId: string; cutoffDate: string; resultId?: string }) =>
  call<{ path: string } | null>('agingExport', a)

// 默认六档（365 天一年）；自定义档位用天数标签，避免把估计天数说成确切天数；空上限为一档不限。
export const defaultLimits = [365, 730, 1095, 1460, 1825]
export function bandLabels(limits: number[]) {
  if (!Array.isArray(limits) || limits.length === 0) return ['不限账龄']
  const yearly =
    limits.length === defaultLimits.length &&
    limits.every((v, i) => v === defaultLimits[i])
  if (yearly) return ['1年以内', '1–2年', '2–3年', '3–4年', '4–5年', '5年以上'].slice(0, limits.length + 1)
  const labels = limits.map((n, i) => (i ? limits[i - 1] + 1 + '–' + n + '天' : '0–' + n + '天'))
  labels.push(limits.at(-1)! + 1 + '天以上')
  return labels
}
