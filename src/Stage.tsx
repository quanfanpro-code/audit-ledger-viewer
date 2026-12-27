import { useDisplay, amountText, monetary } from './偏好'
import { useState, useEffect, useRef } from 'react'
import { Finance } from './Finance'
import { Channel, invoke } from '@tauri-apps/api/core'
import { call } from './Import'
import { writeTable } from './ledger'
import './stage.css'
type Row = string[]
type Rule = {
  item: string
  kind: string
  side: number
  show: number
  add: number
}
type Group = {
  group: string
  source: string
  target: string
  dir: number
  on: boolean
}
type Settings = {
  disclosures: Record<string, string>
  enabled: boolean
  forms: Record<string, string>
  maps: Record<string, Rule>
  groups: Group[]
}
type Move = {
  origin?: [number, number]
  id: [number, string, string]
  point: number
  group: string
  source: string
  code: string
  object: string
  aux: string
  item: string
  target: string
  dir: number
  available: string
  tax: string | null
  amount: string
  pending: boolean
  include: boolean
  manual: boolean
}
type Report = {
  coverage: { ok: boolean; label: string }
  inputs: Record<string, string>
  version: string
  versions: Record<string, [number, number]>
  title: string
  settings: Settings
  names: Record<string, string>
  catalog: Record<string, Rule>
  accounts: Record<string, Rule>
  balance: Row[]
  income: Row[]
  trace: Row[]
  checks: Row[]
  detail: Move[]
  points: number[]
  warnings: string[]
}
const estimated = (r: Report) =>
  r.warnings.some((s) => s.includes('无余额表按期初为0推算'))
const estimateNote = '含假设期初为0由序时账推算的余额，请核实期初'
type Page = {
  rows: Row[]
  total: string
  debit: string
  credit: string
  auto: boolean
}
type Drill = {
  voucher?: string
  code?: string
  aux?: string
  from?: number
  to?: number
  side?: string
}
export type Props = {
  override?: boolean
  adjust: (v: boolean | undefined) => void
  range?: [number, number]
  setRange: (v: [number, number]) => void
  name: string
  start: number
  end: number
  source: (s: string, n: string) => void
  close: () => void
  drill: (v: Drill) => void
}
const unitNames = ['元', '万元', '百万元', '亿元'],
  scales = [1, 10000, 1000000, 100000000]
const fmt = (x: number) =>
  x.toLocaleString('zh-CN', { maximumFractionDigits: 12 })
const dateStr = (p: number) => String(p).slice(0, 4) + '-' + String(p).slice(4)
const prev = (p: number) => (p % 100 === 1 ? p - 89 : p - 1)
const list = (v: string) => v.split(/[,，\s]+/).filter(Boolean)
function Chart({ data, bar }: { data: Row[]; bar: boolean }) {
  const series = new Map<string, Map<string, number>>()
  const times = [...new Set(data.map((r) => String(r[0])))].sort()
  for (const r of data) {
    const k = r[1] + ' ' + r[2] + ' ' + r[3]
    if (!series.has(k)) series.set(k, new Map())
    if (r[8] !== '')
      series.get(k)!.set(String(r[0]), Number(r[8].replaceAll(',', '')))
  }
  const values = [...series.values()].flatMap((m) => [...m.values()])
  const hi = values.reduce((a, b) => Math.max(a, b), 0),
    lo = values.reduce((a, b) => Math.min(a, b), 0)
  const y = (v: number) => 149 - ((v - lo) * 122) / (hi - lo || 1),
    step = 815 / Math.max(times.length, 1)
  const colors = [
    'var(--series-blue, #205fd0)',
    'var(--series-green, #009179)',
    'var(--series-gold, #c47a10)',
    'var(--series-purple, #9248b0)',
    'var(--series-red, #a84549)',
  ]
  return (
    <div className="plot">
      <div>
        净发生额　
        {[...series.keys()].map((k, i) => (
          <span key={k} style={{ color: colors[i % colors.length] }}>
            {k}　
          </span>
        ))}
      </div>
      <svg viewBox="0 0 960 180" role="img" aria-label="净发生额趋势">
        <path d={'M105 ' + y(0) + ' H945'} stroke="var(--connector, #a4b8d0)" />
        <text x="3" y="25">
          {fmt(hi)}
        </text>
        <text x="3" y="150">
          {fmt(lo)}
        </text>
        {times.map(
          (t, i) =>
            i % Math.ceil(times.length / 12) === 0 && (
              <text
                key={t}
                x={105 + (i + 0.5) * step}
                textAnchor="middle"
                y="171"
              >
                {t}
              </text>
            ),
        )}
        {[...series].map(([k, s], i) => {
          const color = colors[i % colors.length],
            w = (step * 0.72) / series.size
          return (
            <g key={k} fill={color}>
              {times.map((t, j) => {
                const v = s.get(t),
                  last = s.get(times[j - 1]),
                  x = 105 + (j + 0.5) * step
                if (v == null) return null
                return (
                  <g key={t}>
                    <title>
                      {k} {t} {fmt(v)}
                    </title>
                    {bar ? (
                      <rect
                        x={x - step * 0.36 + i * w}
                        width={w}
                        y={Math.min(y(v), y(0))}
                        height={Math.abs(y(v) - y(0))}
                      />
                    ) : (
                      <>
                        {last != null && (
                          <line
                            x1={x - step}
                            x2={x}
                            y1={y(last)}
                            y2={y(v)}
                            stroke={color}
                            strokeWidth={2}
                          />
                        )}
                        <circle cx={x} cy={y(v)} r={3} />
                      </>
                    )}
                  </g>
                )
              })}
            </g>
          )
        })}
      </svg>
    </div>
  )
}
export function Stage(props: Props) {
  const [operating, setOperating] = useState(false)
  if (props.name !== '月间分析') return <StageView {...props} />
  return (
    <>
      <div style={{ padding: '6px 12px', background: 'var(--surface, white)' }}>
        <button
          className={!operating ? 'active' : ''}
          onClick={() => setOperating(false)}
        >
          原账借贷（保留结转）
        </button>{' '}
        <button
          className={operating ? 'active' : ''}
          onClick={() => setOperating(true)}
        >
          经营分析（随报表结转及重分类）
        </button>
      </div>
      {operating ? <Finance {...props} /> : <StageView {...props} />}
    </>
  )
}
function StageView({
  name,
  start,
  end,
  source,
  close,
  drill,
  range,
  setRange,
  override,
  adjust: adjustAll,
}: Props) {
  const prefs = useDisplay()
  const monthly = name === '月间分析',
    pairs = name === '对方科目分析',
    report = !monthly && !pairs
  const [from, begin] = useState(
      range?.[0] ??
        (monthly ? start : Math.max(start, Math.floor(end / 100) * 100 + 1)),
    ),
    [to, finish] = useState(range?.[1] ?? end)
  const [tab, view] = useState(
    monthly
      ? '月间'
      : pairs
        ? '结转依据'
        : name === '往来重分类'
          ? '重分类明细'
          : '资产负债表',
  )
  const [res, set] = useState<Report>(),
    [months, setMonths] = useState<Row[]>([]),
    [page, setPage] = useState<Page>()
  const [busy, wait] = useState(false),
    [error, err] = useState(''),
    [message, msg] = useState(''),
    [status, state] = useState('')
  const [code, account] = useState(''),
    [aux, dimension] = useState(''),
    [other, opposite] = useState(''),
    [pending, review] = useState(false)
  const [localUnit, scale] = useState<number>(),
    unit = localUnit ?? unitNames.indexOf(prefs.金额单位),
    [bar, bars] = useState(false),
    [same, month] = useState(0),
    [wide, pivot] = useState(false)
  const [offset, skip] = useState(0),
    [checked, select] = useState<Set<string>>(new Set()),
    [groups, filter] = useState<string[]>([]),
    [only, included] = useState(false)
  const [item, focus] = useState(''),
    [target, aim] = useState(''),
    [amt, amount] = useState(''),
    [vat, tax] = useState(''),
    [ms, budget] = useState(500),
    [formula, expression] = useState(''),
    [field, label] = useState('')
  const [disclosure, showSub] = useState('')
  const [rule, choose] = useState<Rule>(),
    [src, origin] = useState(''),
    [dir, side] = useState(-1)
  const [key, voucher] = useState(''),
    [lines, original] = useState<[number, string, string][]>([]),
    [alloc, allocate] = useState<[number, number, string][]>([])
  const ticket = useRef(0)
  const pendingMaps = new Set(
    res?.warnings
      .filter((w) => w.endsWith(' 未映射') || w.endsWith(' 已取消映射'))
      .map((w) => w.split(' ')[0]),
  )
  const edits = tab === '重分类明细',
    mapping = tab === '科目映射',
    tags = tab === '结转依据'
  const [comp, compareYears] = useState<{
      header: string[]
      comparable: boolean
      metadata: object[]
      estimate: boolean
      warnings: string[]
      values: Map<string, string[]>
    }>(),
    [approval, confirmEdits] = useState('')
  const [direction, dirFilter] = useState(0)
  const reset = () => {
    compareYears(undefined)
    confirmEdits('')
    resetFields()
  }
  const resetFields = () => {
    skip(0)
    select(new Set())
    focus('')
    aim('')
    amount('')
    tax('')
    voucher('')
  }
  const request = { from, to, code, other, aux, pending, tags }
  async function run(fn: () => Promise<void>) {
    err('')
    msg('')
    wait(true)
    try {
      await fn()
    } catch (e) {
      err(String(e))
    } finally {
      wait(false)
    }
  }
  async function load(extra: object = {}) {
    const n = ++ticket.current
    await run(async () => {
      if (pairs) {
        const x = await call<Page>('pairs', { ...request, offset: 0, ...extra })
        if (n === ticket.current) setPage(x)
      } else if (monthly) {
        const x = await call<Row[]>('months', request)
        if (n === ticket.current) setMonths(x.map((r) => r.map(String)))
      } else {
        compareYears(undefined)
        const x = await call<Report>('reports', {
          from,
          to,
          reclass: override,
          ...extra,
        })
        if (n === ticket.current) {
          if (['利润表', '业务活动表', '收益及收益分配表'].includes(tab))
            view(x.title)
          set(x)
          if (x.settings.enabled)
            msg(
              '重分类已计算，共 ' +
                x.detail.length +
                ' 条，已纳入 ' +
                x.detail.filter((d) => d.include).length +
                ' 条',
            )
          else msg(estimated(x) ? '含推算余额 · 未重分类' : '原账口径')
        }
      }
    })
  }
  const save = (patch: Partial<Settings>, extra: object = {}) => {
    if (!res) return
    reset()
    void load({
      reclass: patch.enabled ?? override,
      version: res.version,
      settings: { ...res.settings, ...patch },
      save: true,
      ...extra,
    })
  }
  useEffect(() => {
    reset()
    set(undefined)
    setPage(undefined)
    setMonths([])
    filter([])
    choose(undefined)
    if (
      from &&
      to &&
      (!report || Math.floor(from / 100) === Math.floor(to / 100))
    )
      void load()
    else err('请选同一年度内的报表期间')
  }, [from, to, tags, pending])
  useEffect(() => {
    if (!pairs) return
    let active = true
    let prior = ''
    const refresh = async () => {
      try {
        const s = await call<string>('split')
        if (!active) return
        state(s)
        if (s.startsWith('已完成') && s !== prior) void load({ offset })
        prior = s
      } catch (e) {
        if (active) err(String(e))
      }
    }
    void refresh()
    const id = setInterval(refresh, 850)
    return () => {
      active = false
      clearInterval(id)
    }
  }, [pairs, tags, from, to, offset, code, other, aux, pending])
  const split = (data: object) =>
    run(async () => {
      state(await call<string>('split', data))
      if ('auto' in data)
        setPage((p) => p && { ...p, auto: Boolean(data.auto) })
    })
  const cfg = res?.settings
  const directions = new Map<string, bigint>()
  const amountInt = (s: string) => {
    const [whole, part = ''] = s.replace('-', '').split('.')
    return (
      (BigInt(whole) * 10000n + BigInt((part + '0000').slice(0, 4))) *
      (s.startsWith('-') ? -1n : 1n)
    )
  }
  for (const d of res?.detail ?? [])
    if (d.include) {
      const k = d.point + ' ' + d.source + ' → ' + d.item
      directions.set(k, (directions.get(k) ?? 0n) + amountInt(d.amount))
    }
  const details =
    res?.detail.filter(
      (d) =>
        (!groups.length || groups.includes(d.group)) &&
        (!only || d.include) &&
        (!direction || d.dir === direction),
    ) ?? []
  const selected = details.filter((d) => checked.has(JSON.stringify(d.id)))
  function adjust(include: boolean, change = false) {
    const approvalKey = JSON.stringify([
      selected.map((d) => d.id),
      include,
      change,
      target,
      amt,
      vat,
    ])
    if (
      selected.length > 1 &&
      selected.some((d) => d.manual) &&
      approval !== approvalKey
    ) {
      confirmEdits(approvalKey)
      return err(
        '将覆盖 ' +
          selected.filter((d) => d.manual).length +
          ' 条人工修改，核对后再次点击确认',
      )
    }
    const changes = selected.map((d) => ({
      id: d.id,
      include,
      target: (change && target) || d.target,
      amount: (change && amt) || (!d.pending ? d.amount : ''),
      tax: (change && vat) || d.tax,
    }))
    if (!selected.length || (change && !target && !amt && !vat))
      return err('请选择明细并填写修改内容')
    save({}, { edits: changes })
  }
  const selectedCodes = [...checked]
  function applyRule(mode: string) {
    if (!cfg || !res) return
    const maps = { ...cfg.maps }
    for (const k of selectedCodes) {
      if (mode === '恢复') delete maps[k]
      else if (mode === '取消')
        maps[k] = { kind: '取消', side: 1, show: 1, add: 0, item: '' }
      else if (rule) maps[k] = rule
    }
    const disclosures = { ...cfg.disclosures }
    for (const k of selectedCodes) {
      if (mode === '指定' && rule?.item === '财务费用' && disclosure)
        disclosures[k] = disclosure
      else delete disclosures[k]
    }
    save({ maps, disclosures })
  }
  let headers: string[] = [],
    rows: Row[] = [],
    link: (row: Row, j: number) => void = () => {}
  const monthlyData = months.filter((r) => !same || +r[0] % 100 === same)
  const vals = new Map(months.map((r) => [[r[1], r[3], r[0]].join('|'), r[8]]))
  const compare = (r: Row, p: number) => {
    const last = vals.get([r[1], r[3], p].join('|'))
    return !Number(last) || !r[8]
      ? ''
      : fmt(((+r[8] - Number(last)) / Math.abs(Number(last))) * 100) + '%'
  }
  const scaled = monthlyData.map((r) => [
    ...r.map((v, i) =>
      [5, 6, 7, 8, 10].includes(i) && v ? fmt(+v / scales[unit]) : v,
    ),
    compare(r, +r[0] - 100),
    compare(r, prev(+r[0])),
  ])
  const openMonth = (r: Row, j: number) =>
    drill({
      code: r[1],
      from: +r[0],
      to: +r[0],
      aux: r[3].replaceAll('；', ' '),
      side: j === 6 ? '借' : j === 7 ? '贷' : '',
    })
  if (monthly) {
    headers =
      '年月 科目编码 科目名称 辅助项目 方向 月初余额 借方发生 贷方发生 净发生额 方向 月末余额 余额来源 净额同比 净额环比'.split(
        ' ',
      )
    rows = scaled
    link = openMonth
    if (wide || same) {
      const by = new Map<string, Map<string, Row>>(),
        cols = new Set<string>()
      for (const r of scaled) {
        const k = same ? r[1] + ' ' + r[2] + ' ' + r[3] : r[0],
          col = same ? r[0].slice(0, 4) : r[1] + ' ' + r[2] + ' ' + r[3]
        if (!by.has(k)) by.set(k, new Map())
        by.get(k)!.set(col, r)
        cols.add(col)
      }
      headers = [
        same ? '科目及辅助' : '年月',
        ...[...cols].flatMap((s) =>
          ['借', '贷', '净'].map((x) => s + ' · ' + x),
        ),
      ]
      rows = [...by].map(([k, m]) => [
        k,
        ...[...cols].flatMap((c) => m.get(c)?.slice(6, 9) ?? ['', '', '']),
      ])
      link = (r, j) => {
        const v = by.get(r[0])?.get([...cols][Math.floor((j - 1) / 3)])
        if (v) openMonth(v, ((j - 1) % 3) + 6)
      }
    }
  } else if (pairs) {
    headers =
      '原始期间 凭证 原行ID 来源行 编码 科目 摘要 辅助 对方科目 对方ID 借方金额 贷方金额 结转净额 依据'.split(
        ' ',
      )
    if (!tags) headers.push('对方来源行')
    rows = (page?.rows ?? []).map((r) => [
      ...r.slice(0, 14),
      ...(!tags ? [r[15]] : []),
      r[14],
    ])
    link = (r) => drill({ voucher: r.at(-1) })
  } else if (res) {
    if (edits) {
      headers =
        '时点 科目对 编码 转出项目 往来对象或合同 方向 可转余额 转入目标 报表项目 增值税 转入金额 状态 来源'.split(
          ' ',
        )
      rows = details.map((d) => [
        String(d.point),
        d.group,
        d.code,
        d.source,
        d.object,
        d.dir === 1 ? '借' : '贷',
        d.available,
        d.target,
        d.item,
        d.tax ?? '待核',
        d.amount,
        d.pending ? '待核' : d.include ? '纳入' : '取消',
        d.manual ? '人工' : '自动',
        JSON.stringify(d.id),
      ])
      link = (r, j) => {
        const d = details[rows.indexOf(r)]
        if (d.origin && (j === 12 || +r[0] % 100 === 0))
          return source(String(d.origin[0]), String(d.origin[1]))
        drill({
          code: r[2],
          from: Math.floor(+r[0] / 100) * 100 + 1,
          to: Math.max(+r[0], Math.floor(+r[0] / 100) * 100 + 1),
          aux: d.aux,
        })
      }
    } else if (mapping) {
      headers = '编码 科目 项目 类别 取数方向 列示 参与父项 指定方式'.split(' ')
      rows = Object.entries(res.names)
        .sort(([a], [b]) => Number(pendingMaps.has(b)) - Number(pendingMaps.has(a)))
        .map(([k, n]) => {
          const x = res.settings.maps[k] ?? res.accounts[k]
          return [
            k,
            n,
            x?.item ?? '待映射',
            x?.kind ?? '',
            x ? (x.side === 1 ? '借减贷' : '贷减借') : '',
            x ? String(x.show) : '',
            x ? String(x.add) : '',
            pendingMaps.has(k) ? '待处理' : res.settings.maps[k] ? '人工' : '自动',
          ]
        })
      link = (r) => {
        choose(res.accounts[r[0]])
        select(new Set([r[0]]))
      }
    } else if (tab === '勾稽') {
      headers = '项目 期初 当期成果 其他直接变动 推算期末 余额取数 差额'.split(
        ' ',
      )
      rows = res.checks
    } else if (tab === '取数来源') {
      headers =
        '项目 科目编码 科目名称 取数金额 原账借减贷 排除结转 待核净额 期末借减贷 余额来源 源表号 来源行'.split(
          ' ',
        )
      rows = res.trace.filter(
        (r) =>
          !item ||
          r[0] === item ||
          (item.endsWith('利息收入') && r[2].includes('利息收入')) ||
          (item.endsWith('利息费用') && r[2].includes('利息费用')) ||
          res.settings.disclosures[r[1]] === item.slice(3) ||
          !res.catalog[item] ||
          ([
            '未分配利润',
            '未分配收益',
            '限定性净资产',
            '非限定性净资产',
          ].includes(item) &&
            res.accounts[r[1]]?.add),
      )
      link = (r, j) =>
        j >= 9 ? source(r[9], r[10]) : drill({ code: r[1], from, to })
    } else {
      const bs = tab === '资产负债表'
      headers = bs
        ? [
            '报表项目',
            ...res.points.map((p) => (p % 100 === 0 ? '年初' : String(p))),
          ]
        : ['报表项目', '本期金额']
      rows = bs ? res.balance : res.income
      link = (r) => {
        focus(r[0])
        view('取数来源')
        skip(0)
      }
    }
  }
  const size = pairs ? 500 : 60,
    total = pairs ? Number(page?.total ?? 0) : rows.length
  let shown = pairs ? rows : rows.slice(offset, offset + size)
  const rowKey = (r: Row) => (edits ? r.at(-1)! : mapping ? r[0] : r[2])
  const change = (r: Row, on: boolean) => {
    const x = new Set(checked)
    if (on) x.add(rowKey(r))
    else x.delete(rowKey(r))
    select(x)
  }
  const meta = (r: Report) => ({
    catalog: r.catalog,
    accounts: r.accounts,
    settings: r.settings,
    inputs: r.inputs,
  })
  async function comparison(expand: boolean) {
    if (!res) return
    const bs = tab === '资产负债表',
      y = Math.floor(to / 100)
    const periods: [string, number, number][] = []
    if (expand) {
      for (let i = from; i <= to; i++) periods.push([String(i), i, i])
    } else {
      if (!bs) {
        periods.push(['当月', to, to], ['本年累计', y * 100 + 1, to])
      }
      for (let i = y - 1; i >= Math.floor(start / 100); i--)
        periods.push([
          String(i) + '年同期',
          from - (y - i) * 100,
          to - (y - i) * 100,
        ])
    }
    const table = new Map<string, string[]>()
    for (const row of rows) table.set(row[0], [])
    const header: string[] = []
    const warnings: string[] = []
    const ticketAtStart = ticket.current
    let comparable = res.coverage.ok
    let estimate = estimated(res)
    const metadata: object[] = Array(bs ? res.points.length : 1).fill(meta(res))
    for (const [label, a, b] of periods) {
      const ref = await call<Report>('reports', {
        from: a,
        to: b,
        reclass: override,
        readOnly: true,
      })
      if (a === from - 100) comparable = comparable && ref.coverage.ok
      if (ticketAtStart !== ticket.current) return
      if (ref.warnings.length)
        warnings.push(label + ' 待核 ' + ref.warnings.length + ' 项 · ' + ref.warnings[0])
      metadata.push(meta(ref))
      estimate ||= estimated(ref)
      header.push(
        label +
          ' · ' +
          ref.coverage.label +
          ' · ' +
          ref.version +
          (ref.settings.enabled ? ' · 已重分类' : ''),
      )
      const items = bs ? ref.balance : ref.income
      for (const [k, vs] of table)
        vs.push(items.find((row) => row[0] === k)?.at(-1) ?? '')
    }
    if (!expand) {
      const idx = bs ? 1 : 3
      header.push(
        bs ? '比年初增减' : '同比增减',
        bs ? '比年初变动率' : '同比变动率',
      )
      for (const [k, vs] of table) {
        const r = (bs ? res.balance : res.income).find((r) => r[0] === k)!
        const a = bs ? r[idx] : comparable ? vs[idx - 1] : '',
          b = r.at(-1)!
        const delta = a && b ? amountInt(b) - amountInt(a) : null
        vs.push(
          delta == null ? '' : fmt(Number(delta) / 10000),
          delta == null || !Number(a)
            ? ''
            : fmt(Number(delta) / 100 / Math.abs(Number(a))) + '%',
        )
      }
    }
    compareYears({ header, values: table, metadata, comparable, estimate, warnings })
  }
  if (comp && res && (tab === res.title || tab === '资产负债表')) {
    headers.push(...comp.header)
    rows = rows.map((r) => [...r, ...(comp.values.get(r[0]) ?? [])])
    shown = rows.slice(offset, offset + size)
  }
  const hasEstimate = monthly
    ? monthlyData.some((r) => r[11].includes('假设期初为0由序时账推算'))
    : comp?.estimate || (res && estimated(res))
  const warnings = [...(res?.warnings ?? []), ...(comp?.warnings ?? [])]
  const note = [
    ...(warnings.length ? ['取数待核 ' + warnings.length + ' 项 · ' + warnings[0]] : []),
    name,
    tab,
    from + '–' + to,
    res?.version ?? '',
    monthly
      ? unitNames[unit]
      : cfg?.enabled
        ? '仅调整往来原值，不自动重算坏账准备'
        : hasEstimate
          ? '未重分类'
          : '原账口径',
    ...(hasEstimate ? [estimateNote] : []),
    (
      monthly
        ? monthlyData.some((r) => r[11].includes('含调整期'))
        : res?.coverage.label.includes('含调整期数据')
    )
      ? '含调整期数据'
      : '',
    monthly || comp ? '变动率＝变动额÷|上期数|，上期为零或缺失时留空' : '',
    pairs ? '借贷分别汇总，不合计双边' : '',
  ].join('　')
  const [exporting, progressText] = useState('')
  async function saveSnapshot(snapshot: object) {
    const progress = new Channel<number>()
    progress.onmessage = (n) => progressText('已处理 ' + n + ' 行')
    progressText('准备导出…')
    try {
      return (
        await invoke<{ path: string } | null>('save_table', {
          a: { snapshot },
          progress,
        })
      )?.path
    } finally {
      progressText('')
    }
  }
  async function output(copy: boolean) {
    if (pairs && !copy) {
      const progress = new Channel<number>()
      progress.onmessage = (n) => progressText('已处理 ' + n + ' 行')
      progressText('按已提交账套生成分表…')
      try {
        const format =
          total > 500000
            ? window.confirm(
                '超大 XLSX 在 Excel 中打开较慢。确定导出轻量 CSV，取消则继续 XLSX。导入 CSV 时请将编码列设为文本。',
              )
              ? 'csv'
              : 'xlsx'
            : 'xlsx'
        const v = await invoke<{ path: string } | null>('save_table', {
          a: { ...request, pairs: true, format },
          progress,
        })
        msg(v ? '已导出 ' + v.path : '取消导出')
      } finally {
        progressText('')
      }
      return
    }
    let data = rows
    if (pairs) {
      data = []
      for (let i = 0; i < total; i += 500) {
        const x = await call<Page>('pairs', { ...request, offset: i })
        data.push(
          ...x.rows.map((r) => [...r.slice(0, 14), ...(!tags ? [r[15]] : [])]),
        )
      }
    }
    const clean = data.map((r) => r.slice(0, headers.length))
    if (copy) {
      await writeTable([headers, ...clean])
      msg('已复制 ' + clean.length + ' 行')
    } else {
      const path = await saveSnapshot({
        headers,
        title: tab,
        rows: clean,
        ...(res
          ? {
              ...meta(res),
              metadata: comp?.metadata,
              comparable: comp?.comparable,
              current: tab === '资产负债表' ? res.points.length : 1,
            }
          : {}),
        note,
        ...(tab === res?.title
          ? { forms: cfg?.forms, inputs: res.inputs }
          : {}),
      })
      if (path) msg('已导出 ' + path)
    }
  }
  const targets = res && (
    <>
      <option value="">选择转入目标</option>
      {Object.values(res.catalog)
        .filter((x) => ['资产', '负债'].includes(x.kind))
        .map((x) => (
          <option key={x.item} value={'@' + x.item}>
            报表 · {x.item}
          </option>
        ))}
      {Object.entries(res.accounts)
        .filter(([, x]) => ['资产', '负债'].includes(x.kind))
        .map(([c, r]) => (
          <option key={c} value={c}>
            {c} {res.names[c]} → {r.item}
          </option>
        ))}
    </>
  )
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (
        e.ctrlKey &&
        e.key === 'c' &&
        !/INPUT|TEXTAREA/.test((e.target as HTMLElement).tagName) &&
        rows.length
      ) {
        e.preventDefault()
        void run(() => output(true))
      }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  })
  const current = rows.find((r) => checked.has(rowKey(r)))
  return (
    <section className="stage">
      <div className="line">
        <button onClick={close}>返回查账</button>
        <strong>{name}</strong>
        <input
          type="month"
          aria-label="起始月份"
          value={dateStr(from)}
          onChange={(e) => {
            const n = +e.target.value.replace('-', '')
            begin(n)
            setRange([n, to])
          }}
        />{' '}
        至{' '}
        <input
          aria-label="截止月份"
          type="month"
          value={dateStr(to)}
          onChange={(e) => {
            const n = +e.target.value.replace('-', '')
            finish(n)
            setRange([from, n])
          }}
        />
        {res && (
          <select
            aria-label="适用制度"
            value={res.version}
            onChange={(e) => {
              reset()
              choose(undefined)
              view('资产负债表')
              void load({ version: e.target.value, save: true })
            }}
          >
            {Object.entries(res.versions)
              .filter(
                ([, v]) => v[0] <= from / 100 && v[1] >= Math.floor(from / 100),
              )
              .map(([k]) => (
                <option key={k}>{k}</option>
              ))}
          </select>
        )}
        <button
          className="primary"
          disabled={busy}
          onClick={() => {
            reset()
            void load()
          }}
        >
          刷新
        </button>
        <div className="spacer" />
        <button
          disabled={!rows.length || busy}
          onClick={() => run(() => output(true))}
        >
          复制筛选结果
        </button>
        <button
          disabled={!rows.length || busy}
          onClick={() => run(() => output(false))}
        >
          导出 XLSX
        </button>
      </div>
      {res && (
        <div className="line">
          <button
            onClick={() =>
              run(async () => {
                const path = await saveSnapshot({
                  tables: [
                    {
                      ...meta(res),
                      title: '资产负债表',
                      headers: ['报表项目', ...res.points.map(String)],
                      rows: res.balance,
                      note,
                    },
                    {
                      ...meta(res),
                      title: res.title,
                      headers: ['报表项目', '本期金额'],
                      rows: res.income,
                      note,
                    },
                  ],
                })
                if (path) msg('已导出 ' + path)
              })
            }
          >
            两张报表合并导出
          </button>
        </div>
      )}
      {!monthly && (
        <div className="line secondary">
          {(pairs
            ? ['结转依据', '分配明细']
            : [
                '资产负债表',
                res?.title ?? '利润表',
                '勾稽',
                '取数来源',
                '科目映射',
                '重分类明细',
              ]
          ).map((k) => (
            <button
              className={tab === k ? 'active' : ''}
              key={k}
              onClick={() => {
                reset()
                view(k)
              }}
            >
              {k}
              {k === '科目映射' && pendingMaps.size > 0 && (
                <span className="warn"> · 待处理 {pendingMaps.size}</span>
              )}
            </button>
          ))}
          {res && (tab === res.title || tab === '资产负债表') && (
            <>
              <button onClick={() => run(() => comparison(false))}>
                多年比较
              </button>
              <button onClick={() => run(() => comparison(true))}>
                按月展开
              </button>
            </>
          )}
          {cfg && (
            <label>
              <input
                type="checkbox"
                disabled={busy}
                checked={cfg.enabled}
                onChange={(e) => {
                  adjustAll(e.target.checked)
                  save({ enabled: e.target.checked })
                }}
              />
              开启重分类
            </label>
          )}
        </div>
      )}
      {(monthly || pairs) && (
        <div className="line">
          <input
            aria-label={monthly ? '科目编码，逗号分隔' : '科目或编码'}
            placeholder={monthly ? '科目编码，逗号分隔' : '科目或编码'}
            value={code}
            onChange={(e) => account(e.target.value)}
          />
          {pairs && !tags && (
            <input
              placeholder="对方科目"
              value={other}
              onChange={(e) => opposite(e.target.value)}
            />
          )}
          <input
            placeholder="辅助项目"
            value={aux}
            onChange={(e) => dimension(e.target.value)}
          />
          <button
            onClick={() => {
              reset()
              void load()
            }}
          >
            筛选
          </button>
          {monthly ? (
            <>
              <select
                value={same}
                onChange={(e) => {
                  month(+e.target.value)
                  skip(0)
                }}
              >
                <option value={0}>连续趋势</option>
                {Array.from({ length: 12 }, (_, i) => (
                  <option value={i + 1} key={i}>
                    历年 {i + 1} 月
                  </option>
                ))}
              </select>
              <select value={unit} onChange={(e) => scale(+e.target.value)}>
                {unitNames.map((s, i) => (
                  <option value={i} key={s}>
                    {s}
                  </option>
                ))}
              </select>
              <button
                onClick={() => {
                  pivot(!wide)
                  skip(0)
                }}
              >
                {wide ? '逐月明细' : '横向对比'}
              </button>
              <button onClick={() => bars(!bar)}>
                {bar ? '折线图' : '柱状图'}
              </button>
            </>
          ) : (
            <>
              <label>
                <input
                  type="checkbox"
                  checked={pending}
                  onChange={(e) => review(e.target.checked)}
                />
                仅待核
              </label>
              <button onClick={() => split({ start: true })}>
                开始全量拆分
              </button>
              <button onClick={() => split({ stop: true })}>取消任务</button>
              <label>
                <input
                  type="checkbox"
                  checked={!!page?.auto}
                  onChange={(e) => split({ auto: e.target.checked })}
                />
                导入后后台运行
              </label>
              {status || '未开启'}
            </>
          )}
        </div>
      )}
      {pairs && (
        <div className="line">
          <b>
            借方 {page?.debit}　贷方 {page?.credit}
          </b>
          　{tags ? '选原行确认结转，填 0 取消' : '借贷分列，不重复相加'}
          {current &&
            (tags ? (
              <>
                <input
                  placeholder="确认金额（正数）"
                  value={amt}
                  onChange={(e) => amount(e.target.value)}
                />
                <button
                  onClick={() =>
                    run(async () => {
                      await call('tags', { id: +current[2], amount: amt })
                      await load({ offset })
                      msg('已更新结转口径')
                    })
                  }
                >
                  确认结转
                </button>
              </>
            ) : (
              <>
                <input
                  type="number"
                  aria-label="拆分计算时限（毫秒）"
                  min="200"
                  value={ms}
                  onChange={(e) => budget(+e.target.value)}
                />
                毫秒
                <button
                  onClick={() =>
                    split({ start: true, key: current.at(-1), ms })
                  }
                >
                  单张重算
                </button>
                <button
                  onClick={() =>
                    run(async () => {
                      const k = current.at(-1)!
                      original(await call('original', { key: k }))
                      voucher(k)
                      allocate([])
                    })
                  }
                >
                  人工拆分
                </button>
              </>
            ))}
        </div>
      )}
      {key && (
        <div className="line">
          {alloc.map(([a, b, x], i) => (
            <span key={i}>
              {[a, b].map((k, j) => (
                <select
                  key={j}
                  value={k}
                  onChange={(e) => {
                    const next = structuredClone(alloc)
                    next[i][j] = +e.target.value
                    allocate(next)
                  }}
                >
                  {lines.map(([id, n, v]) => (
                    <option key={id} value={id}>
                      {id} {n} {v}
                    </option>
                  ))}
                </select>
              ))}
              <input
                placeholder="金额"
                value={x}
                onChange={(e) => {
                  const n = structuredClone(alloc)
                  n[i][2] = e.target.value
                  allocate(n)
                }}
              />
              <button onClick={() => allocate(alloc.filter((_, j) => i !== j))}>
                撤行
              </button>
            </span>
          ))}
          <button
            onClick={() =>
              allocate([...alloc, [lines[0][0], lines.at(-1)![0], '']])
            }
          >
            添加分配
          </button>
          <button
            onClick={() =>
              run(async () => {
                await call('manual', { key, pairs: alloc })
                voucher('')
                await load({ offset })
              })
            }
          >
            核验并保存
          </button>
          <button onClick={() => voucher('')}>关闭</button>
        </div>
      )}
      {monthly && scaled.length > 0 && <Chart data={scaled} bar={bar} />}
      {cfg && res && (
        <>
          {cfg.enabled && (
            <div className="line hint">
              仅调整往来账面原值，不自动重算坏账准备
              <button
                onClick={() => {
                  reset()
                  view('重分类明细')
                }}
              >
                查看明细
              </button>
              <details>
                <summary>各方向金额 · {res.detail.length} 条</summary>
                {[...directions].map(([k, n]) => (
                  <div key={k}>
                    {k}　{n / 10000n}.{String(n % 10000n).padStart(4, '0')}
                  </div>
                ))}
              </details>
            </div>
          )}
          {warnings.length > 0 && (
            <details className="hint">
              <summary>
                待核 {warnings.length} 条 · {warnings[0]}
              </summary>
              {warnings.slice(1).join('　')}
            </details>
          )}
          {item && (
            <div className="line">
              取数来源 · {item}
              <button onClick={() => focus('')}>全部科目</button>
            </div>
          )}
          {mapping && (
            <>
              <div className="line secondary">
                <b>先勾选科目，再指定报表项目</b>
                <select
                  aria-label="指定报表项目"
                  value={rule?.item ?? ''}
                  onChange={(e) => choose(res.catalog[e.target.value])}
                >
                  <option value="">指定项目</option>
                  {Object.keys(res.catalog).map((k) => (
                    <option key={k}>{k}</option>
                  ))}
                </select>
                {rule?.item === '财务费用' && (
                  <select
                    aria-label="财务费用其中项"
                    value={disclosure}
                    onChange={(e) => showSub(e.target.value)}
                  >
                    <option value="">自动识别其中项</option>
                    <option>利息费用</option>
                    <option>利息收入</option>
                    <option>无其中项</option>
                  </select>
                )}
                {rule &&
                  (['side', 'show', 'add'] as const).map((k, i) => (
                    <label key={k}>
                      {['取数', '列示', '合计'][i]}
                      <select
                        value={rule[k]}
                        onChange={(e) =>
                          choose({ ...rule, [k]: +e.target.value })
                        }
                      >
                        <option value={1}>{i ? '+' : '借减贷'}</option>
                        <option value={-1}>{i ? '−' : '贷减借'}</option>
                        {i === 2 && <option value={0}>不参与</option>}
                      </select>
                    </label>
                  ))}
                <button
                  disabled={!rule || !checked.size}
                  onClick={() => applyRule('指定')}
                >
                  批量指定
                </button>
                <button onClick={() => applyRule('取消')}>取消映射</button>
                <button onClick={() => applyRule('恢复')}>恢复所选默认</button>
                <button onClick={() => save({})}>重匹配并保留人工项</button>
              </div>
              <div className="line">
                <input
                  placeholder="新增公式项目"
                  value={field}
                  onChange={(e) => label(e.target.value)}
                />
                <input
                  className="formula"
                  placeholder="如 营业收入-[科目:6401]"
                  value={formula}
                  onChange={(e) => expression(e.target.value)}
                />
                <button
                  disabled={!field || !formula}
                  onClick={() =>
                    save({ forms: { ...cfg.forms, [field]: formula } })
                  }
                >
                  保存公式
                </button>
                {Object.entries(cfg.forms).map(([k, v]) => (
                  <button
                    key={k}
                    onClick={() => {
                      label(k)
                      expression(v)
                    }}
                  >
                    {k} = {v}
                  </button>
                ))}
                {field in cfg.forms && (
                  <button
                    onClick={() => {
                      const forms = { ...cfg.forms }
                      delete forms[field]
                      save({ forms })
                    }}
                  >
                    撤销公式
                  </button>
                )}
              </div>
            </>
          )}
          {edits && (
            <>
              <div className="line">
                {[...new Set(cfg.groups.map((g) => g.group))].map((k) => (
                  <label key={k}>
                    <input
                      type="checkbox"
                      checked={cfg.groups.some((g) => g.group === k && g.on)}
                      onChange={(e) =>
                        save({
                          groups: cfg.groups.map((g) =>
                            g.group === k ? { ...g, on: e.target.checked } : g,
                          ),
                        })
                      }
                    />
                    {k}
                  </label>
                ))}
              </div>
              <div className="line">
                <select
                  aria-label="转出科目"
                  value={src}
                  onChange={(e) => origin(e.target.value)}
                >
                  <option value="">转出科目</option>
                  {Object.keys(res.accounts).map((k) => (
                    <option key={k} value={k}>
                      {k} {res.names[k]}
                    </option>
                  ))}
                </select>
                <select value={dir} onChange={(e) => side(+e.target.value)}>
                  <option value={-1}>贷方余额</option>
                  <option value={1}>借方余额</option>
                </select>
                <select
                  aria-label="转入目标"
                  value={target}
                  onChange={(e) => aim(e.target.value)}
                >
                  {targets}
                </select>
                <button
                  disabled={!src || !target}
                  onClick={() =>
                    save({
                      groups: [
                        ...cfg.groups,
                        {
                          group: src + ' → ' + target,
                          source: src,
                          target,
                          dir,
                          on: true,
                        },
                      ],
                    })
                  }
                >
                  新增方向
                </button>
                <select
                  aria-label="筛选余额方向"
                  value={direction}
                  onChange={(e) => {
                    dirFilter(+e.target.value)
                    skip(0)
                  }}
                >
                  <option value={0}>双向</option>
                  <option value={1}>借方</option>
                  <option value={-1}>贷方</option>
                </select>
                <details>
                  <summary>筛选科目对 {groups.length || '全部'}</summary>
                  {[...new Set(cfg.groups.map((g) => g.group))].map((k) => (
                    <label key={k}>
                      <input
                        type="checkbox"
                        checked={groups.includes(k)}
                        onChange={(e) => {
                          filter(
                            e.target.checked
                              ? [...groups, k]
                              : groups.filter((x) => x !== k),
                          )
                          skip(0)
                        }}
                      />
                      {k}
                    </label>
                  ))}
                </details>
                <label>
                  <input
                    type="checkbox"
                    checked={only}
                    onChange={(e) => {
                      included(e.target.checked)
                      skip(0)
                    }}
                  />
                  仅纳入
                </label>
              </div>
              <div className="line secondary batch-edits">
                <b>已选 {selected.length} 条</b>
                <label>
                  金额
                  <input
                    aria-invalid={
                      !!error && error.includes('金额') && !!selected.length
                    }
                    placeholder="批改金额"
                    value={amt}
                    onChange={(e) => amount(e.target.value)}
                  />
                </label>
                <label>
                  税额
                  <input
                    aria-invalid={
                      !!error && error.includes('税') && !!selected.length
                    }
                    placeholder="增值税（不含税填0）"
                    value={vat}
                    onChange={(e) => tax(e.target.value)}
                  />
                </label>
                <button onClick={() => adjust(true, true)}>
                  应用目标及金额
                </button>
                <button onClick={() => adjust(true)}>批量纳入</button>
                <button onClick={() => adjust(false)}>批量取消</button>
                <small>先勾选明细。只改纳入范围时，无需填金额和税额。</small>
              </div>
            </>
          )}
        </>
      )}
      {exporting && (
        <div className="feedback">
          {exporting}{' '}
          <button onClick={() => void invoke('stop_job')}>取消导出</button>
        </div>
      )}
      {(busy || message || error) && (
        <div className={error ? 'fault' : 'feedback'}>
          {error || (busy ? '正在处理…' : message)}
        </div>
      )}
      <div className="sheet">
        <table>
          <thead>
            <tr>
              {(mapping || edits || pairs) && (
                <th>
                  {pairs ? (
                    '选择'
                  ) : (
                    <input
                      type="checkbox"
                      aria-label="跨页全选"
                      checked={
                        !!rows.length &&
                        rows.every((x) => checked.has(rowKey(x)))
                      }
                      onChange={(e) =>
                        select(
                          new Set(e.target.checked ? rows.map(rowKey) : []),
                        )
                      }
                    />
                  )}
                </th>
              )}
              {headers.map((h, i) => (
                <th key={i}>{h}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {shown.map((r, i) => (
              <tr
                key={i}
                className={
                  (mapping || edits || pairs) && checked.has(rowKey(r))
                    ? 'picked'
                    : r[0].includes('合计') ||
                        ['净利润', '平衡差额', '营业利润'].includes(r[0])
                      ? 'summary'
                      : ''
                }
              >
                {(mapping || edits || pairs) && (
                  <td>
                    <input
                      type={pairs ? 'radio' : 'checkbox'}
                      checked={checked.has(rowKey(r))}
                      onChange={(e) =>
                        pairs
                          ? select(new Set([rowKey(r)]))
                          : change(r, e.target.checked)
                      }
                    />
                  </td>
                )}
                {r.slice(0, headers.length).map((x, j) => (
                  <td
                    key={j}
                    title={x}
                    className={/^-?[\d,]+\./.test(x) ? 'num' : ''}
                    onDoubleClick={() => link(r, j)}
                  >
                    {x &&
                    j > 0 &&
                    !x.endsWith('%') &&
                    (tab === '资产负债表' ||
                      tab === res?.title ||
                      tab === '勾稽' ||
                      (tab === '取数来源' && j >= 3 && j <= 7) ||
                      monetary.test(headers[j]) ||
                      (monthly && (wide || same)))
                      ? amountText(x, prefs, monthly ? '元' : prefs.金额单位)
                      : x || '—'}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
        {!rows.length && !busy && (
          <p>
            {pairs && !tags
              ? '尚无分配明细，可手动开始全量拆分'
              : edits && !cfg?.enabled
                ? '当前按原账展示，开启重分类后查看调整'
                : '当前条件无数据'}
          </p>
        )}
      </div>
      <div className="line secondary">
        <small>
          {prefs.操作提示 === '开启' ? '双击金额联查　' : ''}
          {note}
        </small>
        <div className="spacer" />
        {total} 条　{total ? offset + 1 : 0}–{Math.min(offset + size, total)}
        {[-1, 1].map((k) => (
          <button
            key={k}
            disabled={busy || (k < 0 ? !offset : offset + size >= total)}
            onClick={() => {
              skip(offset + k * size)
              if (pairs) void load({ offset: offset + k * size })
            }}
          >
            {k < 0 ? '上一页' : '下一页'}
          </button>
        ))}
      </div>
    </section>
  )
}
