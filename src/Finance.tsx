import { 搜索下拉框 } from './components/搜索下拉框'
import {
  Chart,
  DonutChart,
  colors,
  type Slice,
  Dupont,
  Ranking,
  type Node,
} from './components/Charts'
import { Money, exportSheet } from './components/报表归属'
import { useAccounts, percent, amount, twoDecimals as f } from './format'
import { useDisplay } from './偏好'
import { Fragment, useEffect, useRef, useState } from 'react'
import { Channel, invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { call } from './Import'
import { bounds, type Rect, writeTable } from './ledger'
import type { Props } from './Stage'

export const types =
  '报表结构分析 收入成本分析 期间费用分析 盈利能力分析 偿债能力分析 营运能力分析 成长能力分析 往来及集中度分析 趋势及异常波动分析 杜邦分析'.split(
    ' ',
  )
// 下拉等展示用列表：原类型与序号保持不变，仅在往来及集中度分析后展示账龄分析。
export const analysisChoices = [
  ...types.slice(0, 8),
  '账龄分析',
  ...types.slice(8),
]
type Cell = [number, number | null, boolean, string, string, Node['state']]
type Obj = {
  key: string
  year: number
  type: string
  code: string
  name: string
  raw: string
}
type Alias = Partial<Obj> & { id: string; label: string }
type Source = {
  from: number
  to: number
  item: string
  code: string
  name: string
  amount: string
  why: string
  aux?: string
  unassigned?: string
  auxKey?: string
  auxKeys?: string[]
  businessOnly?: boolean
  exactAux?: boolean
  dimFilters?: [string, string][]
  src: string
  line: string
}
type Data = {
  saveNotice?: string
  ticket: number
  columns: number[]
  roles: (
    'value' | 'delta' | 'rate' | 'ratio' | 'pp' | 'rank' | 'stat' | 'cagr'
  )[]
  baseStart: number | null
  categories: string[]
  ratioCols: number[]
  changeCols: (number | null)[]
  detailRows: number[]
  headers: string[]
  names: string[]
  rows: Cell[][]
  hits: Record<string, string>
  note: string
  periods: {
    ok: boolean
    label: string
    from: number
    to: number
    prior: number | null
  }[]
  options: {
    dupontWarnings?: string[]
    dupont?: Node[]
    annual?: Metric[]
    detailCodes?: Record<string, string[]>
    chartMetric?: [number, number | null][]
    rankings?: Rank[]
    concentration?: (number | null)[][]
    expenseBases: string[]
    structure?: {
      category: string
      base: string
      values?: (number | null)[]
      value?: number | null
      categories: Record<string, string[]>
      basis: string
    }
    notices: string[]
    objects?: Obj[]
    candidates?: string[]
  }
}
type Condition = { key: string; op: string; dir: string; value: number }
type Group = { join: string; items: Condition[] }
type Rule = { on: boolean; join: string; groups: Group[] }
const cond = (key = '变动额', value = 500000, dir = '绝对值'): Condition => ({
  key,
  value,
  op: '>',
  dir,
})
const initial: Rule = {
  on: true,
  join: '或',
  groups: [
    {
      join: '且',
      items: [cond(), cond('变动率', 20), cond('本期金额', 1000000, '原值')],
    },
    { join: '且', items: [cond('新增', 0, '原值')] },
  ],
}
const fmt = (cell: Cell, copy = false) => {
  const [, v, p, , raw] = cell
  if (raw) return raw
  if (v == null) return copy ? '' : cell[5] === '不适用' ? '—' : cell[5]
  if (copy)
    return p
      ? Number((v * 100).toPrecision(14)) + '%'
      : String(+v.toPrecision(15))
  return p ? percent(v) : f(v)
}
// 勾行与点列取交集，相邻的行列合成一块，避免全选生成逐格坐标。
function spans(list: number[], size: number) {
  const parts: [number, number][] = []
  if (!list.length) return [[0, size - 1]] as [number, number][]
  for (const n of [...list].sort((a, b) => a - b)) {
    const prev = parts.at(-1)
    if (prev && prev[1] + 1 === n) prev[1] = n
    else parts.push([n, n])
  }
  return parts
}
const choices = (
  list: string[],
  value: string,
  fn: (v: string) => void,
  label?: string,
  titles?: Record<string, string>,
) => (
  <搜索下拉框 aria-label={label} value={value} onChange={(e) => fn(e.target.value)}>
    {list.map((k) => (
      <option key={k} value={k}>
        {titles?.[k] ?? k}
      </option>
    ))}
  </搜索下拉框>
)
const month = (n: number, set: (n: number) => void, label: string) => (
  <input
    aria-label={label}
    type="month"
    value={String(n).slice(0, 4) + '-' + String(n).slice(4)}
    onChange={(e) => {
      if (e.target.value) set(+e.target.value.replace('-', ''))
    }}
  />
)
function Rules({ rules, set }: { rules: Rule[]; set: (x: Rule[]) => void }) {
  const change = (fn: (r: Rule[]) => void) => {
    const x = structuredClone(rules)
    fn(x)
    set(x)
  }
  const join = (s: string, set: (x: string) => void) => (
    <搜索下拉框 value={s} onChange={(e) => set(e.target.value)}>
      <option value="且">全部满足（且）</option>
      <option value="或">任一满足（或）</option>
    </搜索下拉框>
  )
  return (
    <div className="rulebox">
      <p>
        勾选要启用的规则。组内、组间可分别选择全部满足或任一满足。金额填元，变动率填百分数。
      </p>
      {rules.map((r, i) => (
        <div key={i}>
          <div className="line secondary">
            <label>
              <input
                type="checkbox"
                checked={r.on}
                onChange={() => change((x) => (x[i].on = !r.on))}
              />
              规则 {i + 1}
            </label>
            组间{join(r.join, (s) => change((x) => (x[i].join = s)))}
            <button
              onClick={() =>
                change((x) => x[i].groups.push({ join: '且', items: [cond()] }))
              }
            >
              添加条件组
            </button>
            <button onClick={() => change((x) => x.splice(i, 1))}>
              移除规则
            </button>
          </div>
          {r.groups.map((g, j) => (
            <fieldset key={j}>
              <legend>
                （组 {j + 1}）组内{' '}
                {join(g.join, (s) => change((x) => (x[i].groups[j].join = s)))}
              </legend>
              {g.items.map((c, k) => {
                const patch = (v: Partial<Condition>) =>
                  change((x) => Object.assign(x[i].groups[j].items[k], v))
                return (
                  <div className="line" key={k}>
                    {choices(
                      [
                        '变动额',
                        '变动率',
                        '本期金额',
                        '上期金额',
                        '新增',
                        '归零',
                        '趋势反转',
                      ],
                      c.key,
                      (key) => patch({ key }),
                    )}
                    {choices(['绝对值', '上升', '下降', '原值'], c.dir, (dir) =>
                      patch({ dir }),
                    )}
                    {!['新增', '归零', '趋势反转'].includes(c.key) && (
                      <>
                        {choices(['>', '≥', '=', '≤', '<'], c.op, (op) =>
                          patch({ op }),
                        )}
                        <input
                          type="number"
                          aria-label={c.key + '阈值'}
                          value={c.value}
                          onChange={(e) => patch({ value: +e.target.value })}
                        />
                        {c.key === '变动率' ? '%' : '元'}
                      </>
                    )}
                    <button
                      onClick={() =>
                        change((x) => x[i].groups[j].items.splice(k, 1))
                      }
                    >
                      移除条件
                    </button>
                  </div>
                )
              })}
              <button
                onClick={() => change((x) => x[i].groups[j].items.push(cond()))}
              >
                添加条件
              </button>{' '}
              <button onClick={() => change((x) => x[i].groups.splice(j, 1))}>
                移除组
              </button>
            </fieldset>
          ))}
        </div>
      ))}
      <button onClick={() => set([...rules, structuredClone(initial)])}>
        添加规则
      </button>
    </div>
  )
}
type Metric = {
  period: number
  label?: string
  index?: number
  revenue: number | null
  cost: number | null
  gross: number | null
  margin: number | null
  marginPp: number | null
  adjustments?: number[]
  nodes?: number[]
  months?: Metric[]
  coverage?: { ok: boolean; label: string }
}
type Rank = {
  headers: string[]
  concentration: (number | null)[]
  period: Data['periods'][number]
  names: string[]
  rows: [number, number | null][][]
}
const natural = (name: string) =>
  /天数/.test(name)
    ? '天'
    : /周转率|周转次数/.test(name)
      ? '次'
      : /比率|倍数|乘数/.test(name)
        ? '倍'
        : ''
function values(d: Data, i: number) {
  return d.periods.map((_, p) => d.rows[i]?.[d.columns.indexOf(p)]?.[1] ?? null)
}
function chartUnit(d: Data, i: number) {
  return d.periods.some((_, j) => d.rows[i]?.[d.columns.indexOf(j)]?.[2])
    ? '%'
    : natural(d.names[i]) || '元'
}
const feeParent = (name: string) => name.split(' · ')[0]
const feeGroup = (name: string) =>
  name !== '期间费用合计' && name !== '营业收入' && !name.includes(' · ')
function increments(d: Data) {
  const delta = d.changeCols.at(-1)
  return d.names.map((label, i) => ({
    i,
    label,
    v: delta == null ? null : d.rows[i][delta][1],
  }))
}
const overview = ['营业收入', '营业成本', '毛利', '毛利率']
const rankPercent = (name: string) =>
  ['占比', '累计占比', '变动率'].includes(name)
function centerAmount(value: number, display: ReturnType<typeof useDisplay>) {
  const unit =
    amount(value, display).text.length <= 11
      ? display.金额单位
      : Math.abs(value) >= 1e8
        ? '亿元'
        : '万元'
  return amount(value, { ...display, 金额单位: unit }).text + unit
}
const restColor = '#acb8c6'
const omitted = (count: number) =>
  count ? '另有 ' + count + ' 项负值/减项未绘入饼图，请看下表' : ''
const sumSlices = (items: Slice[], key: 'amount' | 'share') =>
  items.reduce((n, x) => n + x[key], 0)
function StructureChart({
  d,
  ids,
  pick,
}: {
  d: Data
  ids: number[]
  pick: (i: number, j: number) => void
}) {
  const display = useDisplay()
  const structure = d.options.structure!
  const { category, base } = structure
  const canPie = [
    '资产结构',
    '负债结构',
    '权益结构',
    '净资产结构',
    '资本结构',
  ].includes(category)
  const [mode, change] = useState(canPie ? '饼图' : '占比条形图')
  const [choice, choose] = useState(d.periods.length - 1)
  const allowed = new Set(ids)
  const visible = d.detailRows.filter((i) => allowed.has(i))
  const label = (p: number) => d.periods[p].label
  const pairs = d.periods.flatMap(({ prior }, p) => (prior != null ? [p] : []))
  const adjacent = d.periods.flatMap((_, p) => (p ? [p] : []))
  const pp = mode === '占比变动图（百分点）'
  const dual = canPie && mode === '两期双饼对比'
  const options = pp ? pairs : dual ? adjacent : d.periods.map((_, p) => p)
  const current = options.includes(choice) ? choice : (options.at(-1) ?? 0)
  const prior =
    d.periods[current]?.prior ?? (dual && current > 0 ? current - 1 : null)
  const periods = prior == null ? [current] : [prior, current]
  const palette = new Map<number, string>()
  const pie = (p: number) => {
    const j = d.ratioCols[p],
      col = d.columns.indexOf(p)
    const name =
      category === '净资产结构' && base === '权益合计' ? '净资产合计' : base
    const value = structure.values
      ? structure.values[p]
      : (d.rows[d.names.indexOf(name)]?.[col]?.[1] ??
        (p === d.periods.length - 1 ? structure.value : null))
    let negatives = 0
    const items = visible
      .flatMap((i) => {
        const amount = d.rows[i][col]?.[1],
          share = d.rows[i][j]?.[1]
        if (amount == null || amount === 0) return []
        if (amount < 0 || /^(?:减[：:]|库存股)/.test(d.names[i])) {
          negatives++
          return []
        }
        if (share == null || share <= 0) return []
        return [{ i, label: d.names[i], amount, share, open: () => pick(i, j) }]
      })
      .sort((a, b) => b.share - a.share)
    const slices: Slice[] = items.slice(0, 8).map((x) => {
      if (!palette.has(x.i))
        palette.set(x.i, colors[palette.size % colors.length])
      return { ...x, color: palette.get(x.i) }
    })
    const rest = items.slice(8)
    if (rest.length)
      slices.push({
        label: '其他（' + rest.length + ' 项）',
        color: restColor,
        amount: sumSlices(rest, 'amount'),
        share: sumSlices(rest, 'share'),
        members: rest,
      })
    const note = [
      omitted(negatives),
      items.length && Math.abs(sumSlices(items, 'share') - 1) > 1e-7
        ? '扇区按正向金额，图例按' + name + '计算'
        : '',
    ]
      .filter(Boolean)
      .join('。')
    return (
      <DonutChart
        key={p}
        title={label(p) + ' · ' + category}
        items={slices}
        primary={name}
        secondary={value == null ? '缺依据' : centerAmount(value, display)}
        note={note}
      />
    )
  }
  const rows = visible.flatMap((i) =>
    (pp ? [current] : periods).flatMap((p, k) => {
      const j = pp ? d.changeCols[p] : d.ratioCols[p]
      if (j == null) return []
      const v = d.rows[i][j]?.[1]
      return v == null
        ? []
        : [{ i, j, label: d.names[i], v, series: k, period: label(p) }]
    }),
  )
  return (
    <>
      <div className="line">
        <搜索下拉框
          aria-label="结构图期间"
          value={current}
          disabled={options.length < 2}
          onChange={(e) => choose(+e.target.value)}
        >
          {options.map((p) => (
            <option key={p} value={p}>
              {dual || pp ? label(d.periods[p].prior ?? p - 1) + ' / ' : ''}
              {label(p)}
            </option>
          ))}
        </搜索下拉框>
        {[
          ...(canPie ? ['饼图', '两期双饼对比'] : []),
          '占比条形图',
          '占比变动图（百分点）',
        ].map((m) => (
          <button
            key={m}
            disabled={
              (!adjacent.length && m.includes('双饼')) ||
              (!pairs.length && m.includes('百分点'))
            }
            aria-pressed={mode === m}
            onClick={() => {
              choose(current)
              change(m)
            }}
          >
            {m}
          </button>
        ))}
        {!canPie && (
          <small>
            {category.replace(/结构$/, '')}各项目含正负抵消与小计，默认按占{base}条形展示
          </small>
        )}
      </div>
      {dual ? (
        <div className="donut-pair">{periods.map(pie)}</div>
      ) : canPie && mode === '饼图' ? (
        pie(current)
      ) : (
        <Ranking
          title={
            category +
            ' · ' +
            (pp
              ? '占比变动（百分点）'
              : periods.map(label).join(' / ') + ' · 占' + base)
          }
          rows={rows}
          pct={!pp}
          points={pp}
          open={(index) => pick(rows[index].i, rows[index].j)}
        />
      )}
    </>
  )
}
function Concentration({
  d,
  period,
  rank,
  ids,
  limit,
  balance,
  open,
}: {
  d: Data
  period: number
  rank?: Rank
  ids: number[]
  limit: number
  balance: boolean
  open: (i: number) => void
}) {
  const col = d.columns.indexOf(period)
  const pct = d.roles.findIndex(
    (role, j) => role === 'ratio' && d.columns[j] === period,
  )
  const cr = rank?.concentration ?? d.options.concentration?.[period]
  const metric = (j: number) =>
    'CR' + (j ? 10 : 5) + ' ' + (cr?.[j] == null ? '无法计算' : percent(cr[j]))
  const all = (rank?.names ?? d.names).map((label, i) => ({
    label,
    i,
    amount: rank ? rank.rows[i][0][1] : d.rows[i][col][1],
    share: rank ? rank.rows[i][1][1] : d.rows[i][pct]?.[1],
  }))
  const negatives = all.filter((x) => (x.amount ?? 0) < 0).length
  const valid = all.flatMap(({ i, amount, share, label }) =>
    amount != null && amount > 0 && share != null && share > 0
      ? [{ i, amount, share, label, open: () => open(i) }]
      : [],
  )
  // 固定名单已在表格筛选时限定名次，全部排名只让当期正向项占用名额。
  const visible = new Set(ids)
  const items: Slice[] = valid.filter((x) => visible.has(x.i)).slice(0, limit || 8)
  const rest = valid.filter((x) => !items.includes(x))
  const left = 1 - sumSlices(items, 'share')
  if (rest.length && left > 0)
    items.push({
      label: '其余客商（' + rest.length + ' 家）',
      share: left,
      amount: sumSlices(rest, 'amount'),
      color: restColor,
      members: rest,
    })
  const signed = !balance && negatives > 0
  return (
    <DonutChart
      title={d.periods[period].label + ' · 往来集中度'}
      items={signed ? [] : items}
      primary={metric(limit === 10 ? 1 : 0)}
      secondary={metric(limit === 10 ? 0 : 1)}
      empty={
        signed
          ? '含红冲净额，无法按正向构成绘制，请查看金额排行条形图'
          : '无可用占比'
      }
      note={
        balance && negatives
          ? '已剔除 ' + negatives + ' 家负余额客商，按正向合计绘制'
          : ''
      }
    />
  )
}
const core: Record<number, string[]> = {
  3: ['毛利率', '营业利润率', '销售净利率', '净资产收益率'],
  4: ['流动比率', '速动比率', '现金比率'],
  5: ['应收账款周转天数', '存货周转天数', '应付账款周转天数'],
  6: ['营业收入', '营业利润', '净利润', '资产合计'],
}
const returnLabels: Record<number, string> = {
  3: '核心指标',
  4: '短期偿债',
  5: '周转天数',
  6: '增长率',
}
const coreUnit = (kind: number) => (kind === 4 ? '倍' : kind === 5 ? '天' : '%')
const extraMetric: Record<number, string> = {
  3: '营业利润率',
  4: '现金比率',
  6: '营业利润',
}
const rateCol = (d: Data, p: number) =>
  d.roles.findIndex((r, j) => r === 'rate' && d.columns[j] === p)
function Plot({
  d,
  kind,
  period,
  row,
  ids,
  pick,
  rank,
  limit,
  metrics,
  monthPick,
  rowName,
  deltaPlot,
  feePie,
  stacked,
  rankPie,
  balance,
  rankPick,
  overviewMode,
  explain,
}: {
  d: Data
  kind: number
  period: number
  row: number
  ids: number[]
  pick: (i: number, j: number) => void
  rank?: Rank
  limit: number
  rowName: (i: number) => string
  deltaPlot: boolean
  feePie: boolean
  stacked: boolean
  rankPie: boolean
  balance: boolean
  rankPick: (i: number) => void
  overviewMode: boolean
  monthPick: (month: Metric, row: number) => void
  metrics: Metric[]
  explain: (id: number, title: string) => void
}) {
  const display = useDisplay()
  const latest = d.columns.indexOf(period)
  const rankOpen = (i: number) =>
    rank || !ids.includes(i) ? rankPick(i) : pick(i, latest)
  if (kind === 7 && rankPie)
    return (
      <Concentration
        d={d}
        period={period}
        rank={rank}
        ids={ids}
        limit={limit}
        balance={balance}
        open={rankOpen}
      />
    )
  if (!ids.length) return null
  if (overviewMode) {
    const series = core[kind].flatMap((name) => {
      const index = d.names.indexOf(name)
      const extra =
        name === extraMetric[kind] && index < 0
          ? d.options.chartMetric
          : undefined
      if (!extra && !ids.includes(index)) return []
      const cols = d.periods.map((_, p) =>
        kind === 6 ? rateCol(d, p) : d.columns.indexOf(p),
      )
      const data = extra
        ? extra.map((x) => x[1])
        : cols.map((j) => d.rows[index][j]?.[1] ?? null)
      if (!data.some((n) => n != null)) return []
      return [
        {
          name:
            name === '净资产收益率'
              ? '净资产收益率 ROE'
              : name === '资产合计'
                ? '总资产'
                : name,
          values: data,
          line: kind === 3,
          open: (p: number) =>
            extra
              ? explain(extra[p][0], name + ' · ' + d.periods[p].label)
              : pick(index, cols[p]),
        },
      ]
    })
    return (
      <Chart
        labels={d.periods.map((p) => p.label)}
        series={series}
        unit={coreUnit(kind)}
        guides={
          kind === 4
            ? [
                { value: 2, label: '流动比率 2.0 经验参考线' },
                { value: 1, label: '速动比率 1.0 经验参考线' },
              ]
            : []
        }
        open={(p, j) => series[j].open(p)}
      />
    )
  }
  if (kind === 9 && ids.length === d.names.length)
    return (
      <Dupont
        key={period}
        root={d.options.dupont![period]}
        open={(n) => {
          pick(d.names.indexOf(n.name), latest)
          explain(n.id, n.name)
        }}
      />
    )
  if (kind === 1 && ids.some((i) => overview.includes(d.names[i]))) {
    const series = (['revenue', 'cost', 'gross', 'margin'] as const)
      .map((key, i) => ({
        name: overview[i],
        values: metrics.map((m) => m[key]),
        line: i === 3,
        right: i === 3,
      }))
      .filter((s) => ids.includes(d.names.indexOf(s.name)))
    return (
      <Chart
        labels={metrics.map(
          (m) =>
            m.label ??
            (m.period % 100
              ? String(m.period)
              : Math.floor(m.period / 100) + '年'),
        )}
        series={series}
        open={(i, j) => {
          const m = metrics[i]
          const row = d.names.indexOf(series[j].name)
          if (m.index == null)
            return monthPick(m, overview.indexOf(series[j].name))
          pick(row, d.columns.indexOf(m.index))
        }}
      />
    )
  }
  if (kind === 2 && !deltaPlot) {
    const total = d.names.indexOf('期间费用合计')
    const parents = ids.filter((i) => feeGroup(d.names[i]))
    if (feePie) {
      const missing = d.names.flatMap((name, i) => {
        const state = d.rows[i][latest][5]
        return feeGroup(name) && (state === '缺依据' || state === '无法计算')
          ? [name + '（' + state + '）']
          : []
      })
      if (missing.length)
        return <strong role="alert">无法绘制费用结构，{missing.join('、')}</strong>
      const fees = parents.flatMap((i) => {
        const [, v, , , , state] = d.rows[i][latest]
        return v == null || state === '无业务' ? [] : [{ i, v }]
      })
      const positive = fees.filter((x) => x.v > 0)
      const sum = positive.reduce((s, x) => s + x.v, 0)
      const items = positive.map(({ i, v }) => ({
        label: d.names[i],
        amount: v,
        share: v / sum,
        open: () => pick(i, latest),
      }))
      return (
        <DonutChart
          title={d.periods[period].label + ' · 费用结构'}
          items={items}
          primary="正向费用合计"
          secondary={centerAmount(sum, display)}
          note={omitted(fees.filter((x) => x.v < 0).length)}
        />
      )
    }
    const bars = parents.length ? parents : ids.filter((i) => i !== total)
    const series = bars.map((i) => ({ name: rowName(i), values: values(d, i) }))
    const rate = ids.includes(total) && d.ratioCols.length === d.periods.length
    return (
      <Chart
        labels={d.periods.map((p) => p.label)}
        stacked={stacked}
        series={
          rate
            ? [
                ...series,
                {
                  name: '综合费用率',
                  right: true,
                  line: true,
                  values: d.ratioCols.map((j) => d.rows[total][j][1]),
                },
              ]
            : series
        }
        open={(p, j) =>
          j === bars.length
            ? pick(total, d.ratioCols[p])
            : pick(bars[j], d.columns.indexOf(p))
        }
      />
    )
  }
  if (kind === 7 || kind === 2) {
    const fee = kind === 2,
      single = fee && d.periods.length === 1
    const list = fee
      ? increments(d)
          .filter((x) => ids.includes(x.i))
          .map((x) => (single ? { ...x, v: values(d, x.i)[0] } : x))
          .filter((x) => !/^期间费用合计|^营业收入/.test(x.label))
          .sort((a, b) => Math.abs(b.v ?? 0) - Math.abs(a.v ?? 0))
      : (rank?.names ?? d.names)
          .map((label, i) => ({
            label,
            i,
            v: rank ? rank.rows[i][0][1] : d.rows[i][latest]?.[1],
          }))
          .filter((x) => ids.includes(x.i))
    const items = list
      .filter(
        (x) =>
          !fee ||
          x.label.includes('·') ||
          !list.some((t) =>
            t.label.startsWith(x.label.split('（')[0].trim() + ' ·'),
          ),
      )
      .filter((x): x is typeof x & { v: number } => x.v != null)
      .slice(0, fee ? 10 : limit || undefined)
    return (
      <Ranking
        title={
          single
            ? '本期费用 · 元（仅一期，无法计算增量）'
            : fee
              ? '费用变动额 · 元'
              : '往来集中度 · 元'
        }
        rows={fee ? items.map((x) => ({ ...x, label: rowName(x.i) })) : items}
        open={(i) => {
          const x = items[i]
          if (!fee) rankOpen(x.i)
          else pick(x.i, fee && !single ? (d.changeCols.at(-1) ?? -1) : latest)
        }}
      />
    )
  }
  const index = row
  const v = values(d, index),
    name = rowName(index)
  const unit = chartUnit(d, index)
  const rate = (p: number) => rateCol(d, p)
  const growth = kind === 6
  return (
    <Chart
      labels={d.periods.map((p) => p.label)}
      unit={kind === 4 && name === '资产负债率' ? '%' : unit}
      guides={
        kind === 4 && name === '资产负债率'
          ? [{ value: 0.7, label: '70% 经验参考线' }]
          : []
      }
      series={[
        {
          name,
          values: v,
          line:
            kind === 8
              ? d.periods.length >= 3
              : unit === '%' || name === '资产负债率',
          hits: d.periods.map((_, j) => !!d.hits[index + ':' + j]),
        },
        ...(growth
          ? [
              {
                name: '增长率',
                values: d.periods.map(
                  (_, j) => d.rows[index][rate(j)]?.[1] ?? null,
                ),
                line: true,
                right: true,
              },
            ]
          : []),
      ]}
      open={(i, series) =>
        pick(index, growth && series === 1 ? rate(i) : d.columns.indexOf(i))
      }
    />
  )
}
export function Finance({
  openPage,
  visible,
  bookPath,
  revision,
  tabId,
  initialTab,
  changeCategory,
  openTab,
  active,
  start,
  end,
  periods,
  drill,
  source,
  close,
  range,
  setRange,
  override: reclass,
  adjust,
}: Props) {
  const account = useAccounts()
  const display = useDisplay()
  const [from, to] = range ?? [
    Math.max(start, Math.floor(end / 100) * 100 + 1),
    end,
  ]
  const kind = Math.max(0, types.indexOf(initialTab ?? ''))
  const [mode, setMode] = useState('同比分析'),
    [annual, setAnnual] = useState(false),
    [same, setSame] = useState(false),
    [quarter, setQuarter] = useState(false),
    [ranges, setRanges] = useState([
      [from - 100, to - 100],
      [from, to],
    ]),
    [first, setFirst] = useState(0),
    [last, setLast] = useState(9999)
  const years = [
    ...new Set(
      (periods?.length ? periods : [String(start), String(end)])
        .map((p) => +p.slice(0, 4))
        .filter((y) => y >= 1000 && y < 9999),
    ),
  ].sort((a, b) => a - b)
  // 重导后先清掉失效选择，避免带旧年份发出请求。
  if (first && (years.length < 2 || !years.includes(first))) setFirst(0)
  if (last !== 9999 && (years.length < 2 || !years.includes(last)))
    setLast(9999)
  const yearSelect = (isStart: boolean) => (
    <搜索下拉框
      aria-label={isStart ? '起始年度' : '截止年度'}
      value={isStart ? first : last}
      onChange={(e) => {
        const y = +e.target.value
        if (isStart || y < first) setFirst(y)
        if (!isStart || y > last) setLast(y)
      }}
    >
      <option value={isStart ? 0 : 9999}>全部年度</option>
      {years.map((y) => (
        <option key={y} value={y}>
          {y}年
        </option>
      ))}
    </搜索下拉框>
  )
  const [structureCategory, setCategory] = useState('资产结构')
  const [structureBase, setBase] = useState('')
  const [showInactive, setInactive] = useState(false)
  const [bases, setBases] = useState<string[]>([]),
    [search, setSearch] = useState(''),
    [filter, setFilter] = useState(''),
    [row, setRow] = useState(-1),
    [period, setPeriod] = useState(-1)
  const [d, setData] = useState<Data>(),
    [error, err] = useState(''),
    [msg, say] = useState(''),
    [busy, wait] = useState(false),
    [loadedRev, init] = useState<number>(),
    [baseRev, setBaseRev] = useState<number>(),
    [only, setOnly] = useState(false),
    [plot, showPlot] = useState(true)
  const [aliases, rename] = useState<Alias[]>([]),
    [align, match] = useState<{ year: number; code: string; name: string }[]>(
      [],
    ),
    [checked, check] = useState<string[]>([]),
    [label, setLabel] = useState('')
  const [rules, setRules] = useState([initial]),
    [alerts, enable] = useState(false),
    [supplier, setSupplier] = useState(false),
    [rank, setRank] = useState('余额'),
    [rankMode, rankBy] = useState('latest'),
    [limit, setLimit] = useState(0)
  const priorRects = useRef<Rect[]>([])
  const anchor = useRef<[number, number]>([0, 0])
  const [ex, explain] = useState<{
      forms: string[]
      sources: Source[]
      title: string
    }>(),
    [selection, select] = useState<Rect[] | { rows: number[]; cols: number[] }>(
      [],
    ),
    [page, skip] = useState(0)
  const [job, task] = useState('')
  const annualKind = [3, 5, 9].includes(kind)
  const length = (a: number, b: number) =>
    (Math.floor(b / 100) - Math.floor(a / 100)) * 12 + (b % 100) - (a % 100) + 1
  const canAnnual =
    annualKind && d?.periods.some((p) => p.ok && length(p.from, p.to) < 12)
  const request = {
    tabId,
    from,
    to,
    kind,
    mode,
    annual: annual && annualKind,
    same,
    quarter,
    ranges,
    first,
    last,
    ...(kind === 0 ? { structureCategory, structureBase, showInactive } : {}),
    ...(kind === 2 ? { expenseBases: bases } : {}),
    aliases,
    align,
    rules,
    alerts,
    supplier,
    rank,
    rankMode,
    reclass,
  }
  const [splitRevision, setSplitRevision] = useState(0)
  const currentKey = JSON.stringify([revision, request, splitRevision])
  const loadedKey = useRef('')
  const loadingKey = useRef('')
  const tag = useRef(0)
  const reset = () => {
    anchor.current = [0, 0]
    priorRects.current = []
    skip(0)
    select([])
    explain(undefined)
  }
  useEffect(() => {
    let live = true
    call<typeof request & { baseRev: number }>('analysisPrefs')
      .then((x) => {
        if (!live) return
        setBaseRev(x.baseRev)
        rename(x.aliases ?? [])
        match(x.align ?? [])
        setRules(x.rules ?? [initial])
        enable(x.alerts ?? true)
        init(revision)
      })
      .catch((e) => live && err(String(e)))
    return () => {
      live = false
    }
  }, [revision])
  const ready = loadedRev === revision
  const load = async (force = false) => {
    const n = ++tag.current
    loadingKey.current = currentKey
    wait(true)
    err('')
    reset()
    try {
      const x = await call<Data>('finance', force ? { ...request, force } : request)
      if (n === tag.current) {
        loadedKey.current = currentKey
        if (x.saveNotice) say(x.saveNotice)
        setData(x)
        setPeriod(x.periods.length - 1)
        setRow(-1)
      }
    } catch (e) {
      if (n === tag.current) {
        setData(undefined)
        err(String(e))
      }
    } finally {
      if (n === tag.current) {
        loadingKey.current = ''
        wait(false)
      }
    }
  }
  useEffect(() => {
    if (kind !== 7) return
    let live = true
    const refresh = (path: string) => {
      if (live && path === bookPath) setSplitRevision(n => n + 1)
    }
    const local = (e: Event) => refresh((e as CustomEvent<string>).detail)
    window.addEventListener('ledger-split-done', local)
    const off = listen<string>('ledger-split-done', e => refresh(e.payload))
      .catch(() => undefined)
    return () => {
      live = false
      window.removeEventListener('ledger-split-done', local)
      void off.then(unlisten => unlisten?.()).catch(() => {})
    }
  }, [kind, bookPath])
  useEffect(() => {
    if (loadingKey.current && loadingKey.current !== currentKey) {
      tag.current++
      loadingKey.current = ''
      wait(false)
    }
    if (d && loadedKey.current === currentKey) return
    if (d) setData(undefined)
    if (ready && visible && loadingKey.current !== currentKey) void load()
  }, [ready, visible, currentKey])
  const prefs = async (patch: object) => {
    try {
      if (!ready || baseRev == null) throw Error('正在更新分析偏好，请稍后重试')
      const next = await call<{ baseRev: number }>('analysisPrefs', {
        ...patch,
        baseRev,
        save: true,
      })
      setBaseRev(next.baseRev)
      say('已保存到账套')
      err('')
      return true
    } catch (e) {
      err(String(e))
      return false
    }
  }
  const rowName = (i: number) => {
    const name = d?.names[i] ?? ''
    if (!d || (kind !== 1 && kind !== 2)) return name
    const codes = d.options.detailCodes?.[name] ?? []
    if (kind === 2) {
      const split = name.indexOf(' · ')
      if (split < 0) return name
      const detail = name.slice(split + 3)
      const roots = [...new Set(codes.map(account.root).filter(Boolean))]
      if (!roots.length) return name
      return codes.length === 1
        ? account.name(codes[0], detail)
        : roots.join('、') + ' / ' + detail
    }
    const split = name.lastIndexOf('·')
    if (!name.startsWith('科目：') || split < 0) return name
    const subject = name.slice(0, split).trimEnd()
    const related = codes.length
      ? codes
      : ['收入', '成本'].flatMap(
          (k) => d.options.detailCodes?.[subject + '·' + k] ?? [],
        )
    const roots = [...new Set(related.map(account.root).filter(Boolean))]
    if (!roots.length) return name
    const label = subject.slice(3)
    const raw = related.length === 1 ? account.raw(related[0]) : ''
    const leaf = raw && raw.replace(/收入|成本/g, '') === label ? raw : label
    const text =
      roots.length === 1
        ? account.name(related[0], leaf)
        : roots.join('、') + ' / ' + leaf
    return '科目：' + text + name.slice(subject.length)
  }
  const open = async (i: number, j: number) => {
    if (!d) return
    try {
      const [index, , , reason] = d.rows[i][j]
      const detail = await call<{ forms: string[]; sources: Source[] }>(
        'explain',
        { ...request, revision, ticket: d.ticket, index },
      )
      const p = d.columns[j]
      const prior = d.periods[p].prior
      const source = (k: number) =>
        d.periods[k].label + ' ' + fmt(d.rows[i][d.columns.indexOf(k)])
      if (
        prior != null &&
        ['delta', 'rate'].includes(d.roles[j]) &&
        d.rows[i][j][1] != null
      )
        detail.forms.unshift('本期 ' + source(p) + ' · 上期 ' + source(prior))
      explain({
        ...detail,
        title:
          rowName(i) +
          ' · ' +
          d.headers[j] +
          ' ' +
          fmt(d.rows[i][j]) +
          ' ' +
          reason +
          ' ' +
          (d.hits[i + ':' + d.columns[j]] ?? ''),
      })
    } catch (e) {
      err(String(e))
    }
  }
  const [feeOpen, expandFees] = useState<string[]>([])
  const [feeChart, setFeeChart] = useState('金额与费用率')
  const [stacked, setStacked] = useState(true)
  const [rankPie, setRankPie] = useState(true)
  const deltaPlot = feeChart === '变动额图' && d?.changeCols.at(-1) != null
  const feePie = feeChart === '费用结构饼图'
  const feeParents = kind === 2 && d ? d.names.filter(feeGroup) : []
  const [basis, showBasis] = useState(false)
  const [category, trendCategory] = useState('全部')
  const [inactive, showEmpty] = useState(false)
  const expandedBasis = basis || !!filter
  const ids =
    d?.names
      .map((_, i) => i)
      .filter(
        (i) =>
          (d.names[i].includes(filter) ||
            rowName(i).includes(filter) ||
            d.options.detailCodes?.[d.names[i]]?.some((code) =>
              account.label(code).includes(filter),
            )) &&
          (kind !== 2 ||
            (d.names[i] !== '营业收入' &&
              (filter ||
                !d.names[i].includes(' · ') ||
                feeOpen.includes(feeParent(d.names[i]))))) &&
          (d.baseStart == null || expandedBasis || i < d.baseStart) &&
          (kind !== 8 ||
            ((category === '全部' || d.categories[i] === category) &&
              (inactive ||
                !d.periods.every(
                  (_, p) => d.rows[i][d.columns.indexOf(p)][5] === '无业务',
                )))) &&
          (!(kind === 8 && only && alerts) ||
            d.periods.some((_, p) => d.hits[i + ':' + p])) &&
          (!(kind === 7 && limit) || i < limit),
      ) ?? []
  const singlePlot = [3, 4, 5, 6, 8].includes(kind)
  const overviewMode =
    !!core[kind] &&
    !ids.includes(row) &&
    !filter &&
    !!d &&
    (core[kind].some((n) => ids.includes(d.names.indexOf(n))) ||
      !!d.options.chartMetric?.some((x) => x[1] != null))
  const graphRow = ids.includes(row)
    ? row
    : ((kind === 8
        ? ids.find((i) => d?.periods.some((_, p) => d.hits[i + ':' + p]))
        : ids.find((i) => d && values(d, i).some((v) => v != null))) ??
      ids[0] ??
      -1)
  const alertPage =
    kind === 8 && row < 0
      ? Math.floor(Math.max(0, ids.indexOf(graphRow)) / 80) * 80
      : 0
  useEffect(() => {
    if (kind === 8 && row < 0) skip(alertPage)
  }, [kind, d, row, filter, category, only, inactive, alertPage])
  const negativeFees =
    kind === 2 &&
    d &&
    ids.some(
      (i) => feeGroup(d.names[i]) && values(d, i).some((v) => (v ?? 0) < 0),
    )
  const axes = Array.isArray(selection) ? undefined : selection
  const rects: Rect[] = Array.isArray(selection)
    ? selection
    : d && (selection.rows.length || selection.cols.length)
      ? spans(selection.rows, d.names.length).flatMap(([a, b]) =>
          spans(selection.cols, d.headers.length).map(([c, e]): Rect => [
            a,
            c,
            b,
            e,
          ]),
        )
      : []
  const selected = (i: number, j: number) =>
    rects.some(([a, b, c, e]) => i >= a && i <= c && j >= b && j <= e)
  const chosen = rects.length
    ? ids.filter((i) => rects.some(([a, , c]) => a <= i && i <= c))
    : ids
  const fields =
    d?.headers
      .map((_, i) => i)
      .filter(
        (j) => !rects.length || rects.some(([, b, , e]) => b <= j && j <= e),
      ) ?? []
  // 折叠只改变展示，未筛选、未选区时仍导出完整的公式表。
  const exportRows =
    d &&
    ((d.baseStart != null && !expandedBasis && !rects.length) ||
      (kind === 2 &&
        !filter &&
        (!rects.length ||
          (ids.length === d.names.length - 1 &&
            ids.every((i) => d.headers.every((_, j) => selected(i, j)))))))
      ? d.names.map((_, i) => i)
      : chosen
  const whole =
    d &&
    exportRows.length === d.names.length &&
    fields.length === d.headers.length &&
    (!rects.length || chosen.every((i) => fields.every((j) => selected(i, j))))
  const rankHeaders = [
    '各年独立排名',
    '往来对象',
    ...(d?.options.rankings?.[0]?.headers ?? []),
  ]
  const ranked = d?.options.rankings?.flatMap((r, k) =>
    r.names
      .slice(0, limit || undefined)
      .map((name, i) => ({ name, i, k, r }))
      .filter((x) => x.name.includes(filter)),
  )
  const output = async (copy = false, batch = false) => {
    if (!d) return
    try {
      if (ranked && !batch) {
        const rows = ranked.map(({ r, i, name }) => [
          r.period.to + ' · ' + (i + 1),
          name,
          ...r.rows[i].map(([, v], j) =>
            v == null
              ? ''
              : rankPercent(r.headers[j])
                ? Number((v * 100).toPrecision(14)) + '%'
                : String(v),
          ),
        ])
        if (copy) {
          await writeTable([rankHeaders, ...rows])
          say('已复制 ' + rows.length + ' 行值')
        } else
          say(
            await exportSheet(tabId, {
              title: '各年独立排名',
              headers: rankHeaders,
              rows,
              colMeta: rankHeaders.map((_, i) => ({
                role: i < 2 ? 'text' : 'amount',
              })),
            }),
          )
        return
      }
      if (copy) {
        await writeTable([
          ['项目', ...fields.map((j) => d.headers[j])],
          ...chosen.map((i) => [
            d.names[i],
            ...fields.map((j) =>
              !rects.length || selected(i, j) ? fmt(d.rows[i][j], true) : '',
            ),
          ]),
        ])
        say('已复制 ' + chosen.length + ' 行值')
        return
      }
      const progress = new Channel<number>()
      progress.onmessage = (n) => task('导出 ' + n + ' 行')
      task('准备导出…')
      const result = await invoke<{ path: string; saveNotice?: string } | null>('save_table', {
        a: {
          ...request,
          ...(batch ? { rankMode: 'latest' } : {}),
          revision,
          finance: true,
          jobId: tabId,
          ticket: d.ticket,
          batch,
          exportScope:
            batch || whole ? '整表' : rects.length ? '选区' : '搜索筛选',
          ...(batch
            ? {
                structureCategory,
                structureBase,
                showInactive,
                expenseBases: bases,
              }
            : {
                rowsSelected: exportRows,
                colsSelected: fields,
                rects: whole ? [] : rects,
              }),
        },
        progress,
      })
      say(result ? '已导出 ' + result.path + (result.saveNotice ?? '') : '已取消导出')
    } catch (e) {
      err(String(e))
    } finally {
      task('')
    }
  }
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (!active || e.defaultPrevented) return
      if (
        !e.ctrlKey ||
        /INPUT|TEXTAREA/.test((e.target as HTMLElement).tagName)
      )
        return
      if (e.key === 'c') {
        e.preventDefault()
        void output(true)
      }
      if (e.key === 'a') {
        e.preventDefault()
        if (d && ids.length) {
          if (d.baseStart != null) showBasis(true)
          if (kind === 2) expandFees(feeParents)
          select({
            rows: d.names.map((_, i) => i),
            cols: d.headers.map((_, j) => j),
          })
        }
      }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  })
  const rectangle = (i: number, j: number, extend: boolean, add: boolean) => {
    if (!extend) {
      anchor.current = [i, j]
      priorRects.current = add ? rects : []
    }
    select([...priorRects.current, bounds(...anchor.current, i, j)])
  }
  const changeAliases = async (next: Alias[]) => {
    if (await prefs({ aliases: next })) {
      rename(next)
      check([])
      setLabel('')
    }
  }
  const toggle = <T,>(xs: T[], x: T) =>
    xs.includes(x) ? xs.filter((y) => y !== x) : [...xs, x]
  const time = mode === '分月分季度'
  const cross =
    mode === '同比分析' &&
    Math.floor(from / 100) !== Math.floor(to / 100) &&
    from < to
  const trend =
    cross && from % 100 !== to % 100 && !(from % 100 === 1 && to % 100 === 12)
  const [expanded, expand] = useState<number[]>([])
  const yearView =
    mode === '多年度比较' ||
    (mode === '同比分析' && from % 100 === 1 && to % 100 === 12)
  const annualRows: Metric[] =
    kind === 1 && d
      ? d.periods.map((p, index) => {
          const col = d.columns.indexOf(index)
          const value = (name: string, offset = 0) =>
            d.rows[d.names.indexOf(name)]?.[col + offset]?.[1] ?? null
          const year = Math.floor(p.from / 100) * 100
          const annual = yearView
            ? d.options.annual?.find((m) => m.period === year)
            : undefined
          const grossCell = d.rows[d.names.indexOf('毛利')]?.[col]
          const applicable = grossCell && grossCell[5] !== '不适用'
          return {
            ...annual,
            period: annual ? year : p.to,
            months: applicable
              ? annual?.months
              : annual?.months?.map((m) => ({
                  ...m,
                  gross: null,
                  margin: null,
                  marginPp: null,
                })),
            label: p.label,
            index,
            revenue: value('营业收入'),
            cost: value('营业成本'),
            gross: value('毛利'),
            margin: value('毛利率'),
            marginPp: p.prior == null ? null : value('毛利率', 1),
          }
        })
      : []
  const metrics = annualRows.flatMap((m) =>
    expanded.includes(m.period) ? [m, ...(m.months ?? [])] : [m],
  )
  const ranking = d?.options.rankings?.[period]
  const graphIds = ranked
    ? ranked.filter((x) => x.k === period).map((x) => x.i)
    : ids
  const rankRow = graphIds.includes(row) ? row : graphIds[0]
  const changes = kind === 2 && d ? increments(d) : []
  const [comparison, returnTo] = useState<{
    name: string
    mode: string
    range: [number, number]
    same: boolean
    quarter: boolean
    filter: string
  }>()
  const feeName = comparison?.name ?? ''
  const feeIndex = d?.names.indexOf(feeName) ?? -1
  const peak =
    kind === 2 && time && ids.includes(feeIndex) && d
      ? values(d, feeIndex)
          .map((v, i) => ({ v, i }))
          .filter((x) => x.v != null)
          .sort((a, b) => b.v! - a.v!)[0]
      : undefined
  const feeChanges = changes.filter((x) => feeGroup(x.label) && x.v != null)
  const up = feeChanges.filter((x) => x.v! > 0).sort((a, b) => b.v! - a.v!)[0]
  const down = feeChanges.filter((x) => x.v! < 0).sort((a, b) => a.v! - b.v!)[0]
  const net = changes.find((x) => x.label === '期间费用合计')?.v
  const income = kind === 2 ? (d?.names.indexOf('营业收入') ?? -1) : -1
  const feeSummary = [
    net == null
      ? '期间费用'
      : net === 0
        ? '期间费用持平'
        : '期间费用' + (net > 0 ? '增加' : '减少') + f(Math.abs(net)) + ' 元',
    up && '增加最多 ' + up.label + ' ' + f(up.v!) + ' 元',
    down && '减少最多 ' + down.label + ' ' + f(-down.v!) + ' 元',
  ]
    .filter(Boolean)
    .join('，')
  const metric = (yearView ? annualRows : metrics).at(-1)
  const reveal = async (index: number, title: string) => {
    try {
      const detail = await call<{ forms: string[]; sources: Source[] }>(
        'explain',
        {
          ...request,
          revision,
          ticket: d?.ticket,
          index,
        },
      )
      explain({ ...detail, title })
    } catch (e) {
      err(String(e))
    }
  }
  const pick = (i: number, j: number) => {
    const pos = kind === 1 ? Math.max(0, detailIds.indexOf(i)) : ids.indexOf(i)
    if (pos < 0 || j < 0) return
    setRow(i)
    skip(Math.floor(pos / 80) * 80)
    if (d) select({ rows: [i], cols: [] })
    if (kind !== 9 || filter) void open(i, j)
    requestAnimationFrame(() =>
      document
        .querySelector('main.front .finance tr.picked')
        ?.scrollIntoView({ block: 'nearest' }),
    )
  }
  const metricPick = (m: Metric, i: number) => {
    if (!d) return
    const name = overview[Math.min(i, 3)]
    if (m.index != null) {
      const r = d.names.indexOf(name)
      const col = d.columns.indexOf(m.index)
      if (r >= 0 && col >= 0 && (i !== 4 || d.periods[m.index].prior != null))
        void open(r, col + (i === 4 ? 1 : 0))
    } else {
      const id = m.nodes?.[i]
      if (id)
        void reveal(
          id,
          m.period + ' · ' + (i === 4 ? '毛利率变动（百分点）' : name),
        )
    }
  }
  const detailIds =
    kind === 1 && d ? ids.filter((i) => !overview.includes(d.names[i])) : ids
  const structure = d?.options.structure
  const baseName =
    structure?.base === '权益合计' && structure.category === '净资产结构'
      ? '净资产合计'
      : structure?.base
  const baseAmount =
    d &&
    structure &&
    (structure.value === undefined
      ? d.rows[d.names.indexOf(baseName!)]?.[d.columns.indexOf(period)]?.[1]
      : structure.value)
  const rankSummary =
    ranking && rankRow != null
      ? ranking.names[rankRow] +
        ' · ' +
        amount(ranking.rows[rankRow][0][1], display).text
      : ''
  const summary = structure
    ? baseName +
      ' · ' +
      (baseAmount == null ? '缺依据' : amount(baseAmount, display).text)
    : kind === 2
      ? feeSummary
      : metric
        ? '毛利率 ' +
          (metric.margin == null ? '无法计算' : percent(metric.margin))
        : kind === 8
          ? '异常命中 ' + Object.keys(d?.hits ?? {}).length + ' 项次'
          : (d?.names[graphRow] ?? '') +
            ' · ' +
            (d?.rows[graphRow]?.[d.columns.indexOf(period)]
              ? fmt(d.rows[graphRow][d.columns.indexOf(period)])
              : '')
  function plotUnit(data: Data) {
    if (overviewMode) return coreUnit(kind)
    if (kind === 0) return '占比或百分点'
    if (kind === 7) return rankPie ? '占比' : '元'
    if (kind === 2 && !peak && feePie) return '占比'
    if (kind === 2 && !peak && deltaPlot) return '元'
    if (kind === 9 && ids.length === data.names.length)
      return '%、次、倍及' + display.金额单位
    const unit = singlePlot || kind === 9 ? chartUnit(data, graphRow) : '元'
    return unit === '元' ? '金额自动缩放，单位见纵轴' : unit
  }
  const candidates =
    d?.options.objects?.filter(
      (o) =>
        d.options.candidates?.includes(o.key) &&
        !aliases.some((a) => a.key === o.key),
    ) ?? []
  const checkedObjects = candidates.filter((o) => checked.includes(o.key))
  const chooseObject = (key: string) => {
    const next = toggle(checked, key)
    check(next)
    const latest = candidates
      .filter((o) => next.includes(o.key))
      .sort((a, b) => b.year - a.year)[0]
    setLabel(latest?.name || latest?.raw || '')
  }
  const merge = () => {
    if (checkedObjects.length < 2 || !label.trim()) return
    const used = new Set([
      ...(d?.options.objects ?? []).map((o) => o.code),
      ...aliases.map((a) => a.id),
    ])
    let n = 1
    while (used.has('合并' + n)) n++
    const id = '合并' + n
    void changeAliases([
      ...aliases,
      ...checkedObjects.map((o) => ({ ...o, id, label: label.trim() })),
    ])
  }
  return (
    <section className="stage finance">
      <div className="line">
        <button onClick={close}>返回查账</button>
        <strong>财务分析</strong>
        {choices(
          analysisChoices,
          types[kind],
          (s) => {
            if (s === types[kind]) return
            // 下拉选到账龄直接打开专页，不进入原类别计算和重置流程。
            if (s === '账龄分析') {
              openTab?.('账龄分析')
              return
            }
            setData(undefined)
            showPlot(true)
            changeCategory?.(s)
            setFilter('')
            setSearch('')
            setOnly(false)
            expandFees([])
            setFeeChart('金额与费用率')
            setRankPie(true)
            setStacked(true)
            check([])
            setLabel('')
            reset()
            say('')
          },
          '分析类别',
        )}
        {choices(
          ['同比分析', '多年度比较', '分月分季度', '自定义期间'],
          mode,
          setMode,
          '比较方式',
          trend ? { 同比分析: '连续月度趋势（自动）' } : undefined,
        )}
        {mode !== '自定义期间' && mode !== '多年度比较' && (
          <>
            {!(time && same) && (
              <>{month(from, (n) => setRange([n, to]), '起始月份')}至</>
            )}
            {month(to, (n) => setRange([from, n]), '截止月份')}
            {trend ? (
              <>
                已按连续 {length(from, to)} 个月展示
                <button
                  onClick={() => {
                    setRanges([[from, to]])
                    setMode('自定义期间')
                  }}
                >
                  切换为区间合计
                </button>
              </>
            ) : (
              cross &&
              (from % 100 === to % 100 ? '历年同月同比' : '指定年份全年同比')
            )}
          </>
        )}
        {time && (
          <>
            <label>
              <input
                type="checkbox"
                checked={quarter}
                onChange={() => setQuarter(!quarter)}
              />
              按季度
            </label>
            {mode === '分月分季度' && (
              <label>
                <input
                  type="checkbox"
                  checked={same}
                  onChange={() => setSame(!same)}
                />
                同月 / 季度并排
              </label>
            )}
            <button onClick={() => setRange([start, end])}>全部年月</button>
          </>
        )}
        {years.length >= 2 &&
          !cross &&
          (!time || same) &&
          mode !== '自定义期间' && (
            <span className="year-range">
              {yearSelect(true)}至{yearSelect(false)}
            </span>
          )}
        <label
          title={
            !annualKind
              ? '仅盈利、营运和杜邦分析使用年化系数'
              : '仅覆盖完整且不足12个月的期间可年化'
          }
        >
          <input
            type="checkbox"
            disabled={!canAnnual}
            checked={!!canAnnual && annual}
            onChange={() => setAnnual(!annual)}
          />
          开启年化
        </label>
        <搜索下拉框
          aria-label="重分类口径"
          value={String(reclass)}
          onChange={(e) =>
            adjust(
              e.target.value === 'undefined'
                ? undefined
                : e.target.value === 'true',
            )
          }
        >
          <option value="undefined">随报表重分类</option>
          <option value="true">各期统一重分类</option>
          <option value="false">原账</option>
        </搜索下拉框>
        <button disabled={busy || !ready} onClick={() => void load(true)}>
          刷新
        </button>
      </div>
      {mode === '自定义期间' && (
        <div className="line">
          {ranges.map((r, i) => (
            <span key={i}>
              {r.map((v, j) => (
                <span key={j}>
                  {month(
                    v,
                    (n) =>
                      setRanges(
                        ranges.map((p, k) =>
                          k === i ? p.map((x, l) => (l === j ? n : x)) : p,
                        ),
                      ),
                    '期间' + (i + 1) + (j ? '终' : '始'),
                  )}
                </span>
              ))}
              <button
                onClick={() => setRanges(ranges.filter((_, k) => k !== i))}
              >
                移除
              </button>
            </span>
          ))}
          <button onClick={() => setRanges([...ranges, [from, to]])}>
            添加期间
          </button>
        </div>
      )}
      <div className="line secondary">
        <input
          placeholder="筛选项目"
          value={filter}
          onChange={(e) => {
            setFilter(e.target.value)
            reset()
          }}
        />
        {kind === 0 && d?.options.structure && (
          <>
            结构类别
            {choices(
              Object.keys(d.options.structure.categories),
              d.options.structure.category,
              (s) => {
                setCategory(s)
                setBase('')
                setSearch('')
                setFilter('')
                reset()
                setRow(0)
                setPeriod(-1)
                setData(undefined)
                say('')
              },
              '结构类别',
            )}
            主分母
            <搜索下拉框
              aria-label="主分母"
              disabled={
                d.options.structure.categories[d.options.structure.category]
                  .length === 1
              }
              value={d.options.structure.base}
              onChange={(e) => setBase(e.target.value)}
            >
              {d.options.structure.categories[d.options.structure.category].map(
                (k) => (
                  <option key={k} value={k}>
                    {k === '权益合计' && structureCategory === '净资产结构'
                      ? '净资产合计'
                      : k}
                  </option>
                ),
              )}
            </搜索下拉框>
            <label>
              <input
                type="checkbox"
                checked={showInactive}
                onChange={(e) => setInactive(e.target.checked)}
              />
              显示无业务项目
            </label>
          </>
        )}
        {kind === 2 && (
          <>
            <details>
              <summary>高级分母</summary>
              <div className="rulebox">
                <input
                  placeholder="搜索科目或报表项目"
                  value={search}
                  onChange={(e) => setSearch(e.target.value)}
                />
                <button onClick={() => setBases([])}>恢复默认</button>
                {d?.options.expenseBases
                  .filter(
                    (k) =>
                      (k !== '营业收入' && k.includes(search)) ||
                      (k === '资产合计' && '资产总额'.includes(search)),
                  )
                  .map((k) => (
                    <label key={k}>
                      <input
                        type="checkbox"
                        checked={bases.includes(k)}
                        onChange={() => setBases(toggle(bases, k))}
                      />
                      {k}
                    </label>
                  ))}
              </div>
            </details>
            {bases.map((b) => (
              <button key={b} onClick={() => setBases(toggle(bases, b))}>
                {b} ×
              </button>
            ))}
          </>
        )}
        {kind === 8 && (
          <>
            {choices(
              ['全部', '资产', '负债', '权益', '损益'],
              category,
              (v) => {
                trendCategory(v)
                reset()
              },
              '趋势大类',
            )}
            <label>
              <input
                type="checkbox"
                checked={inactive}
                onChange={() => {
                  showEmpty(!inactive)
                  reset()
                }}
              />
              显示无业务项目
            </label>
            <label>
              <input
                type="checkbox"
                checked={alerts}
                onChange={() => {
                  enable(!alerts)
                  void prefs({ alerts: !alerts }).then((ok) => {
                    if (!ok) enable(alerts)
                  })
                }}
              />
              异常提示
            </label>
            <details>
              <summary>预警条件</summary>
              <Rules
                rules={rules}
                set={(v) => {
                  setRules(v)
                  void prefs({ rules: v }).then((ok) => {
                    if (!ok) setRules(rules)
                  })
                }}
              />
            </details>
            <button
              disabled={!alerts}
              onClick={() => {
                setOnly(!only)
                reset()
              }}
            >
              {only && alerts ? '全部项目' : '仅看命中'}
            </button>
          </>
        )}
        {[1, 2].includes(kind) && (
          <button onClick={() => openPage('跨年科目对照')}>跨年科目对照</button>
        )}
        {kind === 7 && (
          <>
            {choices(['客户', '供应商'], supplier ? '供应商' : '客户', (x) => {
              setSupplier(x === '供应商')
              setRank('余额')
            })}
            {choices(
              [
                '余额',
                '借方发生',
                '贷方发生',
                ...(supplier ? [] : ['销售收入']),
              ],
              rank,
              setRank,
            )}
            <搜索下拉框
              aria-label="排名口径"
              value={rankMode}
              onChange={(e) => rankBy(e.target.value)}
            >
              <option value="latest">末期固定排名</option>
              <option value="per_year">各年独立排名</option>
            </搜索下拉框>
            <搜索下拉框
              value={limit}
              onChange={(e) => {
                setLimit(+e.target.value)
                reset()
              }}
            >
              <option value="5">前五名</option>
              <option value="10">前十名</option>
              <option value="0">全部排名</option>
            </搜索下拉框>
            <details>
              <summary>客商名称归并</summary>
              <div className="rulebox">
                <p>
                  归并不会改原始凭证，但会同步影响往来重分类与辅助账跨年衔接核对。
                </p>
                <button
                  onClick={async () => {
                    try {
                      const rows = await call<Alias[] | null>('partyImport')
                      if (rows) await changeAliases([...aliases, ...rows])
                    } catch (e) {
                      err(String(e))
                    }
                  }}
                >
                  导入名称对照表
                </button>
                <p>
                  疑似更名 {candidates.length} ·
                  勾选同一客商的两个或更多名称，统一编号自动生成。
                </p>
                {candidates.map((o) => (
                  <label key={o.key}>
                    <input
                      type="checkbox"
                      checked={checked.includes(o.key)}
                      onChange={() => chooseObject(o.key)}
                    />
                    {o.year} {o.raw}
                  </label>
                ))}
                {!!candidates.length && (
                  <>
                    <label>
                      显示名称
                      <input
                        placeholder="统一名称"
                        value={label}
                        onChange={(e) => setLabel(e.target.value)}
                      />
                    </label>
                    <button
                      disabled={checkedObjects.length < 2 || !label.trim()}
                      onClick={merge}
                    >
                      确认归并
                    </button>
                  </>
                )}
                <p>归并记录 {aliases.length}</p>
                {aliases.map((o, i) => (
                  <div key={i}>
                    {o.year} {o.code} {o.name} → {o.label}{' '}
                    <button
                      onClick={() =>
                        void changeAliases(aliases.filter((_, j) => i !== j))
                      }
                    >
                      撤销归并
                    </button>
                  </div>
                ))}
              </div>
            </details>
          </>
        )}
        <div className="spacer" />
        <button onClick={reset}>清选区</button>
        <button
          disabled={!(ranked ?? chosen).length}
          onClick={() => void output(true)}
        >
          复制值
        </button>
        <button
          className="primary"
          disabled={!(ranked ?? chosen).length || !!job}
          onClick={() => void output()}
        >
          导出 XLSX
        </button>
        <button disabled={!d || !!job} onClick={() => void output(false, true)}>
          {ranked ? '十表合并导出（末期排名）' : '十表合并导出'}
        </button>
      </div>
      {job && (
        <div className="feedback">
          {job}
          <button onClick={() => void invoke('stop_job', { jobId: tabId })}>
            取消导出
          </button>
        </div>
      )}
      {(error || busy || msg) && (
        <div className={error ? 'fault' : 'feedback'}>
          {error || (busy ? '正在按年度取数…' : msg)}
        </div>
      )}
      {d && (
        <>
          <div className="band">
            <b className="num">
              {peak
                ? feeName + ' · 单月金额最高 ' + f(peak.v!) + ' 元'
                : overviewMode
                  ? returnLabels[kind] + '总览'
                  : ranking
                    ? rankSummary
                    : summary}
            </b>
            {kind === 7 && (
              <div className="concentration">
                {ranking
                  ? '各期独立排名，按各期前五、前十名计算'
                  : '末期固定排名，历史列为末期前五、前十名在历史期间的占比'}
                {d.periods.map((p, i) => {
                  const cr =
                    d.options.rankings?.[i]?.concentration ??
                    d.options.concentration?.[i]
                  return (
                    <strong key={i}>
                      {p.from}–{p.to}{' '}
                      {['CR5', 'CR10']
                        .map(
                          (k, j) =>
                            k +
                            ' ' +
                            (cr?.[j] == null ? '无法计算' : percent(cr[j])),
                        )
                        .join(' · ')}
                    </strong>
                  )
                })}
                {rank === '销售收入' &&
                  '仅以可靠归属的销售收入为分母，未归属收入不计入。'}
              </div>
            )}
            {kind === 2 && (
              <>
                {income >= 0 && (
                  <span className="fee-base">
                    营业收入（费用率基准，元）
                    {d.periods.map((p, i) => (
                      <button
                        key={i}
                        title={p.label}
                        onClick={() => void open(income, d.columns.indexOf(i))}
                      >
                        {p.from === p.to ? p.to : p.from + '–' + p.to}{' '}
                        {fmt(d.rows[income][d.columns.indexOf(i)])}
                      </button>
                    ))}
                  </span>
                )}
                <button
                  disabled={!!filter}
                  onClick={() => {
                    expandFees(feeParents)
                    reset()
                  }}
                >
                  全部展开
                </button>
                <button
                  disabled={!!filter}
                  onClick={() => {
                    expandFees([])
                    reset()
                  }}
                >
                  全部收起
                </button>
                {!comparison && (
                  <>
                    {[
                      '金额与费用率',
                      '费用结构饼图',
                      ...(d.changeCols.at(-1) != null ? ['变动额图'] : []),
                    ].map((m) => (
                      <button
                        key={m}
                        aria-pressed={feeChart === m}
                        onClick={() => setFeeChart(m)}
                      >
                        {m}
                      </button>
                    ))}
                    {!deltaPlot &&
                      !feePie &&
                      (negativeFees ? (
                        <small>含负费用，按分组柱展示</small>
                      ) : (
                        <button onClick={() => setStacked(!stacked)}>
                          {stacked ? '分组柱' : '堆叠柱'}
                        </button>
                      ))}
                  </>
                )}
                {comparison ? (
                  <button
                    className="primary"
                    onClick={() => {
                      setMode(comparison.mode)
                      setRange(comparison.range)
                      setSame(comparison.same)
                      setQuarter(comparison.quarter)
                      setFilter(comparison.filter)
                      returnTo(undefined)
                    }}
                  >
                    返回原比较
                  </button>
                ) : (
                  [up, down].map(
                    (lead, j) =>
                      lead && (
                        <button
                          key={j}
                          onClick={() => {
                            returnTo({
                              name: lead.label,
                              mode,
                              range: [from, to],
                              same,
                              quarter,
                              filter,
                            })
                            setFilter('')
                            setMode('分月分季度')
                            setQuarter(false)
                            setSame(false)
                            setRange([
                              d.periods.at(-1)!.from,
                              d.periods.at(-1)!.to,
                            ])
                          }}
                        >
                          查看{j ? '减少' : '增加'}最多项目的月份
                        </button>
                      ),
                  )
                )}
              </>
            )}
            {peak && (
              <button onClick={() => pick(feeIndex, d.columns.indexOf(peak.i))}>
                联查 {d.periods[peak.i].from}
              </button>
            )}
            <details>
              <summary>覆盖与取数说明</summary>
              <div className="rulebox">
                {d.note}
                {d.options.notices.map((n, i) => (
                  <p key={i}>{n}</p>
                ))}
              </div>
            </details>
            {d.periods.some((p) => p.label.includes('含调整期数据')) &&
              '含调整期数据'}{' '}
            · 表内{display.金额单位} · 复制及导出金额按元
            {plot && (
              <>
                {' '}
                · 图表
                {plotUnit(d)}
                <small>
                  {singlePlot ? '单击行切图 · ' : ''}双击数字查公式 · 单击图联查
                </small>
              </>
            )}
            <div className="spacer" />
            {core[kind] && ids.includes(row) && (
              <button
                onClick={() => {
                  setRow(-1)
                  setFilter('')
                  setSearch('')
                }}
              >
                返回{returnLabels[kind]}总览
              </button>
            )}
            {kind === 4 && overviewMode && (
              <small>现金比率按货币资金÷流动负债合计</small>
            )}
            {kind === 7 && (
              <>
                {['饼图', '金额排行条形图'].map((m, i) => (
                  <button
                    key={m}
                    aria-pressed={rankPie === (i === 0)}
                    onClick={() => setRankPie(i === 0)}
                  >
                    {m}
                  </button>
                ))}
              </>
            )}
            {kind === 1 && yearView && (
              <button
                onClick={() =>
                  expand(expanded.length ? [] : annualRows.map((m) => m.period))
                }
              >
                {expanded.length ? '收起至年度' : '全部展开月度'}
              </button>
            )}
            {kind === 9 && d.options.dupontWarnings?.[period] && (
              <strong className="warn" role="alert">
                {d.options.dupontWarnings[period]}
              </strong>
            )}
            {kind === 9 && [2, 3].includes(d.periods.length)
              ? d.periods.map((p, i) => (
                  <button
                    key={i}
                    className={i === period ? 'active' : ''}
                    aria-pressed={i === period}
                    onClick={() => setPeriod(i)}
                  >
                    {p.label}
                  </button>
                ))
              : ([7, 9].includes(kind) || (kind === 2 && feePie)) && (
                  <搜索下拉框
                    aria-label={kind === 9 ? '杜邦期间' : '分析期间'}
                    value={period}
                    onChange={(e) => {
                      setPeriod(+e.target.value)
                      if (ranking) setRow(-1)
                      if (ranking) explain(undefined)
                    }}
                  >
                    {d.periods.map((x, i) => (
                      <option key={i} value={i}>
                        {x.label}
                      </option>
                    ))}
                  </搜索下拉框>
                )}
            <button onClick={() => showPlot(!plot)}>
              {plot ? '仅看明细表' : '显示图表'}
            </button>
          </div>
          {plot && kind === 0 && d.options.structure ? (
            <StructureChart key={d.ticket} d={d} ids={ids} pick={pick} />
          ) : plot && period >= 0 && peak ? (
            <Chart
              labels={d.periods.map((p) => String(p.from))}
              series={[{ name: feeName, values: values(d, feeIndex) }]}
              open={(i) => pick(feeIndex, d.columns.indexOf(i))}
            />
          ) : (
            plot &&
            kind !== 0 &&
            period >= 0 && (
              <Plot
                d={d}
                kind={kind}
                period={period}
                row={graphRow}
                ids={graphIds}
                pick={pick}
                rank={ranking}
                limit={limit}
                metrics={
                  metrics.some((m) => m.index == null)
                    ? metrics.filter((m) => m.index == null)
                    : metrics
                }
                rowName={rowName}
                feePie={feePie}
                stacked={stacked}
                overviewMode={overviewMode}
                rankPie={rankPie}
                balance={rank === '余额'}
                rankPick={(i) => {
                  if (!graphIds.includes(i)) {
                    setLimit(0)
                    setFilter('')
                    setSearch('')
                  }
                  if (!ranking) {
                    setRow(i)
                    select({ rows: [i], cols: [] })
                    skip(Math.floor(i / 80) * 80)
                    void open(i, d.columns.indexOf(period))
                    requestAnimationFrame(() =>
                      document
                        .querySelector('main.front .finance tr.picked')
                        ?.scrollIntoView({ block: 'nearest' }),
                    )
                    return
                  }
                  setRow(i)
                  void reveal(ranking.rows[i][0][0], ranking.names[i])
                  requestAnimationFrame(() =>
                    document
                      .querySelector('main.front .finance .ranking tr.picked')
                      ?.scrollIntoView({ block: 'nearest' }),
                  )
                }}
                deltaPlot={deltaPlot && d.changeCols.at(-1) != null}
                monthPick={metricPick}
                explain={reveal}
              />
            )
          )}
          {ex && (
            <div className="trace">
              <button onClick={() => explain(undefined)}>关闭取数</button>{' '}
              <strong>{ex.title}</strong>
              <div>{ex.forms.join('　')}</div>
              {ex.sources.map((s, i) => (
                <div key={i}>
                  {s.from}–{s.to} · {s.item} →{' '}
                  <button
                    onClick={() =>
                      drill({
                        from: s.from,
                        to: s.to,
                        code: s.code,
                        exactCode: true,
                        aux: s.auxKey || (s.dimFilters?.length ? '' : (s.aux ?? '')),
                        unassigned: s.unassigned || undefined,
                        auxKeys: s.auxKeys,
                        businessOnly: s.businessOnly,
                        exactAux: s.exactAux,
                        dimFilters: s.dimFilters,
                      })
                    }
                  >
                    {account.label(s.code, s.name)} · <Money v={s.amount} />{' '}
                    联查明细
                  </button>{' '}
                  {s.why}{' '}
                  {+s.src > 0 && (
                    <button onClick={() => source(s.src, s.line)}>
                      来源行
                    </button>
                  )}
                </div>
              ))}
            </div>
          )}
          <div className="sheet">
            {kind === 1 && (
              <table>
                <thead>
                  <tr>
                    {[
                      '期间',
                      '营业收入',
                      '营业成本',
                      '毛利',
                      '毛利率',
                      '毛利率变动（百分点）',
                    ].map((x) => (
                      <th key={x}>{x}</th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {metrics.map((m) => (
                    <tr
                      key={m.index ?? m.period}
                      data-month={m.months ? undefined : m.period}
                      className={m.months ? 'summary' : ''}
                      onClick={(e) => {
                        const td = (e.target as HTMLElement).closest('td')
                        if (td && td.cellIndex > 0 && e.detail <= 1)
                          metricPick(m, td.cellIndex - 1)
                      }}
                    >
                      <td title={m.coverage?.label}>
                        {m.months ? (
                          <>
                            <button
                              aria-label={
                                (expanded.includes(m.period)
                                  ? '收起 '
                                  : '展开 ') +
                                m.period / 100 +
                                ' 年'
                              }
                              onClick={() => expand(toggle(expanded, m.period))}
                            >
                              {expanded.includes(m.period) ? '−' : '+'}
                            </button>{' '}
                            {m.label ?? m.coverage?.label}
                          </>
                        ) : (
                          (m.label ??
                          '　　' +
                            (m.period % 100) +
                            ' 月' +
                            (m.adjustments?.length ? ' 含调整期' : ''))
                        )}
                      </td>
                      {[m.revenue, m.cost, m.gross].map((v, i) => (
                        <td className="num" key={i}>
                          <Money v={v} />
                        </td>
                      ))}
                      <td
                        className={'num ' + ((m.margin ?? 0) < 0 ? 'neg' : '')}
                      >
                        {m.margin == null ? '无法计算' : percent(m.margin)}
                      </td>
                      <td
                        className={
                          'num ' + ((m.marginPp ?? 0) < 0 ? 'neg' : '')
                        }
                      >
                        {m.marginPp == null ? '—' : f(m.marginPp) + ' 个百分点'}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
            {ranking ? (
              <table className="ranking">
                <thead>
                  <tr>
                    {rankHeaders.map((h) => (
                      <th key={h}>{h}</th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {ranked!.map(({ r, k, i, name }) => (
                    <tr
                      key={k + '-' + i}
                      className={period === k && row === i ? 'picked' : ''}
                    >
                      <td>
                        {r.period.to} · {i + 1}
                      </td>
                      <td>{name}</td>
                      {r.rows[i].map(([id, v], j) => (
                        <td
                          className="num"
                          key={j}
                          onDoubleClick={() => reveal(id, name)}
                        >
                          {rankPercent(r.headers[j]) ? (
                            v == null ? (
                              '无法计算'
                            ) : (
                              percent(v)
                            )
                          ) : (
                            <Money v={v} />
                          )}
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            ) : kind !== 1 || detailIds.length > 0 ? (
              <table>
                <thead>
                  <tr>
                    <th>项目 / 取数</th>
                    {d.headers.map((h, j) => (
                      <th
                        key={j}
                        title={h}
                        onClick={() =>
                          select({
                            rows: axes?.rows ?? [],
                            cols: toggle(axes?.cols ?? [], j),
                          })
                        }
                        className={axes?.cols.includes(j) ? 'pick' : ''}
                      >
                        {h}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {d.baseStart != null && (
                    <tr className="summary">
                      <td colSpan={d.headers.length + 1}>核心分析指标</td>
                    </tr>
                  )}
                  {detailIds.slice(page, page + 80).map((i, offset) => (
                    <Fragment key={i}>
                      {kind === 1 &&
                        (!offset ||
                          d.categories[i] !==
                            d.categories[detailIds[page + offset - 1]]) && (
                          <tr className="summary">
                            <td colSpan={d.headers.length + 1}>
                              {d.categories[i]}细分（各维度分别列示）
                            </td>
                          </tr>
                        )}
                      {d.baseStart != null &&
                        i === ids.find((n) => n >= d.baseStart!) && (
                          <tr className="summary">
                            <td colSpan={d.headers.length + 1}>
                              <button
                                aria-expanded="true"
                                disabled={!!filter}
                                onClick={() => {
                                  showBasis(false)
                                  reset()
                                }}
                              >
                                − 计算基础数据
                              </button>
                            </td>
                          </tr>
                        )}
                      <tr
                        aria-current={
                          plot && singlePlot && !overviewMode && graphRow === i
                            ? 'true'
                            : undefined
                        }
                        className={
                          rects.some(
                            ([a, b, c, e]) =>
                              a <= i &&
                              i <= c &&
                              b === 0 &&
                              e === d.headers.length - 1,
                          )
                            ? 'picked'
                            : ''
                        }
                      >
                        <td onClick={() => setRow(i)}>
                          <input
                            type="checkbox"
                            checked={axes?.rows.includes(i) ?? false}
                            onChange={() =>
                              select({
                                rows: toggle(axes?.rows ?? [], i),
                                cols: axes?.cols ?? [],
                              })
                            }
                          />{' '}
                          {kind === 2 &&
                            feeGroup(d.names[i]) &&
                            d.names.some((n) =>
                              n.startsWith(d.names[i] + ' · '),
                            ) && (
                              <button
                                disabled={!!filter}
                                aria-expanded={
                                  !!filter || feeOpen.includes(d.names[i])
                                }
                                aria-label={
                                  (feeOpen.includes(d.names[i])
                                    ? '收起'
                                    : '展开') + d.names[i]
                                }
                                onClick={() => {
                                  expandFees(toggle(feeOpen, d.names[i]))
                                  reset()
                                }}
                              >
                                {feeOpen.includes(d.names[i]) ? '−' : '+'}
                              </button>
                            )}
                          {rowName(i)}
                          {kind === 8 &&
                            d.periods.map((p, k) => {
                              const reason = d.hits[i + ':' + k]
                              return (
                                reason && (
                                  <button
                                    key={k}
                                    className="warn"
                                    title={p.label + ' ' + reason}
                                    onClick={(event) => {
                                      event.stopPropagation()
                                      pick(i, d.columns.indexOf(k))
                                    }}
                                  >
                                    查看{p.to}触发原因
                                  </button>
                                )
                              )
                            })}
                        </td>
                        {d.rows[i].map((cell, j) => {
                          const hit = d.hits[i + ':' + d.columns[j]]
                          const pp =
                            d.roles[j] === 'pp' ||
                            (d.roles[j] === 'delta' && d.rows[i][j - 1]?.[2])
                          const unit = natural(d.names[i])
                          const value =
                            !pp &&
                            !unit &&
                            cell[1] != null &&
                            !cell[2] &&
                            !cell[4] &&
                            !/率|倍数|乘数|天数|排名|周转次数|比例|占比|比重|每股|系数/.test(
                              d.names[i],
                            ) &&
                            ['value', 'delta', 'stat'].includes(d.roles[j])
                              ? amount(
                                  cell[1],
                                  kind === 0 && cell[1] === 0
                                    ? { ...display, 零值: '数字' }
                                    : display,
                                )
                              : undefined
                          return (
                            <td
                              key={j}
                              data-state={cell[5]}
                              onMouseDown={(e) => {
                                if (e.button === 0) {
                                  e.preventDefault()
                                  rectangle(i, j, e.shiftKey, e.ctrlKey)
                                }
                              }}
                              onMouseEnter={(e) => {
                                if (e.buttons === 1)
                                  rectangle(i, j, true, e.ctrlKey)
                              }}
                              title={
                                hit ||
                                cell[3] ||
                                value?.title ||
                                (display.操作提示 === '开启'
                                  ? '双击查看计算式与来源'
                                  : '')
                              }
                              className={
                                (value?.red ||
                                ((cell[1] ?? 0) < 0 &&
                                  display.负数红字 !== '关闭')
                                  ? 'num neg '
                                  : 'num ') +
                                (hit ? 'hit' : selected(i, j) ? 'pick' : '')
                              }
                              onClick={() => {
                                setRow(i)
                              }}
                              onDoubleClick={() => void open(i, j)}
                            >
                              {cell[1] == null && !cell[4]
                                ? fmt(cell)
                                : pp
                                  ? f(cell[1]!) + ' 个百分点'
                                  : (value?.text ??
                                    fmt(cell) + (cell[2] ? '' : unit))}
                            </td>
                          )
                        })}
                      </tr>
                    </Fragment>
                  ))}
                  {d.baseStart != null && !expandedBasis && (
                    <tr className="summary">
                      <td colSpan={d.headers.length + 1}>
                        <button
                          aria-expanded="false"
                          onClick={() => {
                            showBasis(true)
                            reset()
                          }}
                        >
                          + 计算基础数据
                        </button>
                      </td>
                    </tr>
                  )}
                </tbody>
              </table>
            ) : null}
            {!(ranked ?? ids).length && (
              <p>当前条件下无适用数据，请查看覆盖与取数说明。</p>
            )}
          </div>
          {ranked ? (
            <div className="line secondary">
              {ranked.length} 行 · {d.periods.length} 期 ·
              双击金额联查，单表按各年独立排名导出。
            </div>
          ) : (
            <div className="line secondary">
              {kind === 1 && '细分 '}
              {detailIds.length} 行 · {d.periods.length} 期 ·
              框选、勾行或点列表头限定范围，双击数字联查。
              <div className="spacer" />
              <button disabled={!page} onClick={() => skip(page - 80)}>
                上一页
              </button>
              {detailIds.length ? page + 1 : 0}–
              {Math.min(page + 80, detailIds.length)}
              <button
                disabled={page + 80 >= detailIds.length}
                onClick={() => skip(page + 80)}
              >
                下一页
              </button>
            </div>
          )}
        </>
      )}
    </section>
  )
}
