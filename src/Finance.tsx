import { Chart, Dupont, Ranking, type Node } from './components/Charts'
import { Money, exportSheet } from './components/报表归属'
import { percent, amount, twoDecimals as f } from './format'
import { useDisplay } from './偏好'
import { useEffect, useRef, useState } from 'react'
import { Channel, invoke } from '@tauri-apps/api/core'
import { call } from './Import'
import { writeTable } from './ledger'
import type { Props } from './Stage'

export const types =
  '报表结构分析 收入成本分析 期间费用分析 盈利能力分析 偿债能力分析 营运能力分析 成长能力分析 往来及集中度分析 趋势及异常波动分析 杜邦分析'.split(
    ' ',
  )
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
  src: string
  line: string
}
type Data = {
  ticket: number
  columns: number[]
  ratioCols: number[]
  changeCols: (number | null)[]
  detailRows: number[]
  headers: string[]
  names: string[]
  rows: Cell[][]
  hits: Record<string, string>
  note: string
  periods: { label: string; from: number; to: number; prior: number | null }[]
  options: {
    dupont?: Node[]
    annual?: Metric[]
    rankings?: Rank[]
    expenseBases: string[]
    structure?: {
      category: string
      base: string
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
const choices = (
  list: string[],
  value: string,
  fn: (v: string) => void,
  label?: string,
) => (
  <select aria-label={label} value={value} onChange={(e) => fn(e.target.value)}>
    {list.map((k) => (
      <option key={k}>{k}</option>
    ))}
  </select>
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
    <select value={s} onChange={(e) => set(e.target.value)}>
      <option value="且">全部满足（且）</option>
      <option value="或">任一满足（或）</option>
    </select>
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
  months?: Metric[]
  coverage?: { ok: boolean; label: string }
}
type Rank = {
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
function increments(d: Data) {
  const change = (i: number) => {
    const v = values(d, i),
      a = v.at(-1),
      b = v.at(-2)
    return a == null || b == null ? null : a - b
  }
  const total = change(d.names.findIndex((n) => n.startsWith('期间费用合计')))
  return d.names
    .map((label, i) => ({ i, label, v: change(i) }))
    .map((x) => ({ ...x, share: total && x.v != null ? x.v / total : null }))
}
const rankHeaders = [
  '各年独立排名',
  '往来对象',
  '金额',
  '占比',
  '累计占比',
  '借方发生',
  '贷方发生',
  '余额',
]
function StructureChart({
  d,
  ids,
  pick,
}: {
  d: Data
  ids: number[]
  pick: (i: number, j: number) => void
}) {
  const [choice, choose] = useState<number>()
  const [change, toggle] = useState(false)
  const visible = ids.filter((i) => d.detailRows.includes(i))
  const valid = (j: number | null) =>
    j != null && visible.some((i) => d.rows[i][j][5] === '有效数值')
  const pairs = d.changeCols.flatMap((j, i) => (valid(j) ? [i] : []))
  const singles = d.ratioCols.flatMap((j, i) => (valid(j) ? [i] : []))
  const options = pairs.length ? pairs : singles
  const current =
    choice != null && options.includes(choice) ? choice : options.at(-1)
  const pp = change && !!pairs.length
  const prior =
    current != null && pairs.length ? d.periods[current].prior : null
  const cols =
    current == null
      ? []
      : pp
        ? [d.changeCols[current]!]
        : prior != null
          ? [d.ratioCols[prior], d.ratioCols[current]]
          : [d.ratioCols[current]]
  const label = (i: number) => d.periods[i].from + '–' + d.periods[i].to
  const rows = visible.flatMap((i) =>
    cols.flatMap((j, k) => {
      const v = d.rows[i][j][1]
      return v == null
        ? []
        : [
            {
              i,
              j,
              label: d.names[i],
              v,
              series: k,
              period: label(d.columns[j]),
            },
          ]
    }),
  )
  return (
    <>
      <div className="line">
        <select
          aria-label="结构图期间"
          value={current ?? ''}
          disabled={options.length < 2}
          onChange={(e) => choose(+e.target.value)}
        >
          {options.map((i) => (
            <option key={i} value={i}>
              {pairs.length ? label(d.periods[i].prior!) + ' / ' : ''}
              {label(i)}
            </option>
          ))}
        </select>
        <button
          disabled={!pairs.length}
          aria-pressed={pp}
          onClick={() => toggle(!pp)}
        >
          占比变动图（百分点）
        </button>
      </div>
      <Ranking
        title={
          d.options.structure!.category +
          ' · ' +
          (pp
            ? '占比变动（百分点）'
            : cols.map((j) => label(d.columns[j])).join(' / ') +
              ' · 占' +
              d.options.structure!.base)
        }
        rows={rows}
        pct={!pp}
        points={pp}
        open={(index) => pick(rows[index].i, rows[index].j)}
      />
    </>
  )
}
function Plot({
  d,
  kind,
  period,
  row,
  pick,
  rank,
  limit,
  metrics,
  monthPick,
  explain,
}: {
  d: Data
  kind: number
  period: number
  row: number
  pick: (i: number, j: number) => void
  rank?: Rank
  limit: number
  monthPick: (month: number, row: number) => void
  metrics: Metric[]
  explain: (id: number, title: string) => void
}) {
  const latest = d.columns.indexOf(period)
  if (kind === 9)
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
  if (kind === 1)
    return (
      <Chart
        labels={metrics.map(
          (m) =>
            m.label ??
            (m.period % 100
              ? String(m.period)
              : Math.floor(m.period / 100) + '年'),
        )}
        series={(['revenue', 'cost', 'gross', 'margin'] as const).map(
          (k, i) => ({
            name: ['营业收入', '营业成本', '毛利', '毛利率'][i],
            values: metrics.map((x) => x[k]),
            line: i === 3,
            right: i === 3,
          }),
        )}
        open={(i, j) => {
          const m = metrics[i]
          const row = d.names.indexOf(
            ['营业收入', '营业成本', '毛利', '毛利率'][j],
          )
          if (m.index == null && m.period % 100) return monthPick(m.period, row)
          const period =
            m.index ??
            d.periods.findIndex(
              (p) => Math.floor(p.from / 100) === m.period / 100,
            )
          pick(row, d.columns.indexOf(period))
        }}
      />
    )
  if (kind === 7 || kind === 2) {
    const fee = kind === 2,
      single = fee && d.periods.length === 1
    const list = fee
      ? increments(d)
          .map((x) => (single ? { ...x, v: values(d, x.i)[0] } : x))
          .filter((x) => !/^期间费用合计|^营业收入/.test(x.label))
          .sort((a, b) => Math.abs(b.v ?? 0) - Math.abs(a.v ?? 0))
      : (rank?.names ?? d.names).map((label, i) => ({
          label,
          i,
          v: rank ? rank.rows[i][0][1] : d.rows[i][latest]?.[1],
        }))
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
      .slice(0, kind === 7 && limit ? limit : 10)
    return (
      <Ranking
        title={
          single
            ? '本期费用 · 元（仅一期，无法计算增量）'
            : fee
              ? '费用增量贡献 · 元'
              : '往来集中度 · 元'
        }
        rows={items}
        open={(i) => {
          const x = items[i]
          if (rank) explain(rank.rows[x.i][0][0], x.label)
          else pick(x.i, latest)
        }}
      />
    )
  }
  const index = values(d, row).some((v) => v != null)
    ? row
    : Math.max(
        0,
        d.rows.findIndex((_, i) => values(d, i).some((v) => v != null)),
      )
  const v = values(d, index),
    name = d.names[index] ?? '指标'
  const isPct =
    d.rows[index]?.some((c) => c[2]) &&
    d.periods.some((_, i) => d.rows[index][d.columns.indexOf(i)][2])
  const growth = kind === 6
  return (
    <Chart
      labels={d.periods.map((p) => String(p.to))}
      unit={isPct ? '%' : natural(name) || '元'}
      series={[
        {
          name,
          values: v,
          line: kind === 8 || isPct,
          hits: d.periods.map((_, j) => !!d.hits[index + ':' + j]),
        },
        ...(growth
          ? [
              {
                name: '增长率',
                values: d.periods.map((_, j) =>
                  j ? d.rows[index][d.columns.indexOf(j) + 2][1] : null,
                ),
                line: true,
                right: true,
              },
            ]
          : []),
      ]}
      open={(i) => pick(index, d.columns.indexOf(i))}
    />
  )
}
export function Finance({
  openPage,
  visible,
  revision,
  tabId,
  initialTab,
  changeCategory,
  active,
  start,
  end,
  drill,
  source,
  close,
  range,
  setRange,
  override: reclass,
  adjust,
}: Props) {
  const display = useDisplay()
  const [from, to] = range ?? [
    Math.max(start, Math.floor(end / 100) * 100 + 1),
    end,
  ]
  const kind = Math.max(0, types.indexOf(initialTab ?? ''))
  const [mode, setMode] = useState(
      Math.floor(from / 100) !== Math.floor(to / 100)
        ? '分月分季度'
        : '同比分析',
    ),
    [annual, setAnnual] = useState(false),
    [same, setSame] = useState(false),
    [quarter, setQuarter] = useState(false),
    [ranges, setRanges] = useState([
      [from - 100, to - 100],
      [from, to],
    ]),
    [first, setFirst] = useState(0),
    [last, setLast] = useState(9999)
  const [structureCategory, setCategory] = useState('资产结构')
  const [structureBase, setBase] = useState('')
  const [showInactive, setInactive] = useState(false)
  const [bases, setBases] = useState<string[]>([]),
    [search, setSearch] = useState(''),
    [filter, setFilter] = useState(''),
    [row, setRow] = useState(0),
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
    [uid, setId] = useState(''),
    [label, setLabel] = useState('')
  const [rules, setRules] = useState([initial]),
    [alerts, enable] = useState(false),
    [supplier, setSupplier] = useState(false),
    [rank, setRank] = useState('余额'),
    [rankMode, rankBy] = useState('latest'),
    [limit, setLimit] = useState(0)
  const anchor = useRef<[number, number]>([0, 0])
  const [ex, explain] = useState<{
      forms: string[]
      sources: Source[]
      title: string
    }>(),
    [selected, select] = useState<number[]>([]),
    [cols, columns] = useState<number[]>([]),
    [page, skip] = useState(0)
  const [job, task] = useState('')
  const request = {
    tabId,
    from,
    to,
    kind,
    mode,
    annual,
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
  const tag = useRef(0)
  const reset = () => {
    anchor.current = [0, 0]
    skip(0)
    select([])
    columns([])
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
  const load = async () => {
    const n = ++tag.current
    wait(true)
    err('')
    reset()
    try {
      const x = await call<Data>('finance', request)
      if (n === tag.current) {
        setData(x)
        setPeriod(x.periods.length - 1)
        setRow(0)
      }
    } catch (e) {
      if (n === tag.current) {
        setData(undefined)
        err(String(e))
      }
    } finally {
      if (n === tag.current) wait(false)
    }
  }
  useEffect(() => {
    if (!ready || !visible) return
    setData(undefined)
    tag.current++
    const t = setTimeout(() => void load(), 160)
    return () => clearTimeout(t)
  }, [ready, visible, revision, JSON.stringify(request)])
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
  const open = async (i: number, j: number) => {
    if (!d) return
    try {
      const [index, , , reason] = d.rows[i][j]
      const detail = await call<{ forms: string[]; sources: Source[] }>(
        'explain',
        { tabId, ticket: d.ticket, index },
      )
      explain({
        ...detail,
        title:
          d.names[i] +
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
  const ids =
    d?.names
      .map((_, i) => i)
      .filter(
        (i) =>
          d.names[i].includes(filter) &&
          (!(kind === 8 && only && alerts) ||
            d.periods.some((_, p) => d.hits[i + ':' + p])) &&
          (!(kind === 7 && limit) || i < limit),
      ) ?? []
  const chosen = selected.length ? ids.filter((i) => selected.includes(i)) : ids
  const fields =
    d?.headers
      .map((_, i) => i)
      .filter((i) => !cols.length || cols.includes(i)) ?? []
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
              : j === 1 || j === 2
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
            ...fields.map((j) => fmt(d.rows[i][j], true)),
          ]),
        ])
        say('已复制 ' + chosen.length + ' 行值')
        return
      }
      const progress = new Channel<number>()
      progress.onmessage = (n) => task('导出 ' + n + ' 行')
      task('准备导出…')
      const result = await invoke<{ path: string } | null>('save_table', {
        a: {
          ...request,
          rankMode: 'latest',
          finance: true,
          jobId: tabId,
          ticket: d.ticket,
          batch,
          exportScope: batch
            ? '整表'
            : selected.length || cols.length
              ? '选区'
              : filter ||
                  (kind === 7 && limit) ||
                  (kind === 8 && only && alerts)
                ? '搜索筛选'
                : '整表',
          ...(batch
            ? {
                structureCategory,
                structureBase,
                showInactive,
                expenseBases: bases,
              }
            : { rowsSelected: chosen, colsSelected: fields }),
        },
        progress,
      })
      say(result ? '已导出 ' + result.path : '已取消导出')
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
        select(ids)
        columns([])
      }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  })
  const rectangle = (i: number, j: number, extend: boolean, add: boolean) => {
    if (!extend) anchor.current = [i, j]
    const [a, b] = anchor.current
    const rs = ids.filter((n) => n >= Math.min(a, i) && n <= Math.max(a, i))
    const cs = Array.from(
      { length: Math.abs(b - j) + 1 },
      (_, k) => Math.min(b, j) + k,
    )
    select([...new Set([...(add ? selected : []), ...rs])])
    columns([...new Set([...(add ? cols : []), ...cs])])
  }
  const changeAliases = async (next: Alias[]) => {
    if (await prefs({ aliases: next })) {
      rename(next)
      check([])
    }
  }
  const toggle = <T,>(xs: T[], x: T) =>
    xs.includes(x) ? xs.filter((y) => y !== x) : [...xs, x]
  const time = mode === '环比分析' || mode === '分月分季度'
  const [expanded, expand] = useState<number[]>([])
  const annualRows = d?.options.annual ?? []
  const yearView =
    mode === '多年度比较' ||
    (mode === '同比分析' && from % 100 === 1 && to % 100 === 12)
  const metrics: Metric[] =
    !yearView && kind === 1 && d
      ? d.periods.map((p, index) => {
          const value = (name: string) =>
            d.rows[d.names.indexOf(name)]?.[d.columns.indexOf(index)]?.[1] ??
            null
          const revenue = value('营业收入'),
            cost = value('营业成本')
          const gross =
            value('毛利') ??
            (revenue == null || cost == null ? null : revenue - cost)
          const margin =
            value('毛利率') ??
            (gross != null && revenue ? gross / revenue : null)
          const month = annualRows
            .flatMap((x) => x.months ?? [])
            .find((x) => x.period === p.from && p.from === p.to)
          return {
            period: p.to,
            label: p.from === p.to ? String(p.from) : p.from + '–' + p.to,
            index,
            revenue,
            cost,
            gross,
            margin,
            marginPp: month?.marginPp ?? null,
          }
        })
      : annualRows.flatMap((m) =>
          expanded.includes(m.period) ? [m, ...(m.months ?? [])] : [m],
        )
  const ranking = d?.options.rankings?.[period]
  const changes = kind === 2 && d ? increments(d) : []
  const [feeName, focusFee] = useState('')
  const feeIndex = d?.names.indexOf(feeName) ?? -1
  const peak =
    kind === 2 && time && feeIndex >= 0 && d
      ? values(d, feeIndex)
          .map((v, i) => ({ v, i }))
          .filter((x) => x.v != null)
          .sort((a, b) => Math.abs(b.v!) - Math.abs(a.v!))[0]
      : undefined
  const detailFees = changes.filter((x) => x.label.includes('·'))
  const lead = (detailFees.length ? detailFees : changes)
    .filter((x) => !/^期间费用合计|^营业收入/.test(x.label) && x.v != null)
    .sort((a, b) => (b.v ?? 0) - (a.v ?? 0))[0]
  const metric = (yearView ? annualRows : metrics).at(-1)
  const reveal = async (index: number, title: string) => {
    try {
      const detail = await call<{ forms: string[]; sources: Source[] }>(
        'explain',
        {
          tabId,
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
    if (i < 0 || j < 0) return
    setRow(i)
    skip(Math.floor(ids.indexOf(i) / 80) * 80)
    select([i])
    columns([])
    if (kind !== 9) void open(i, j)
    requestAnimationFrame(() =>
      document
        .querySelector('main.front .finance tr.picked')
        ?.scrollIntoView({ block: 'nearest' }),
    )
  }
  const monthTarget = useRef<number | undefined>(undefined)
  useEffect(() => {
    if (
      d &&
      monthTarget.current != null &&
      d.periods.length === 1 &&
      d.periods[0].from === from &&
      mode === '分月分季度'
    ) {
      pick(monthTarget.current, d.columns.indexOf(0))
      monthTarget.current = undefined
    }
  }, [d])
  const summary = lead
    ? '增量最大 · ' +
      lead.label +
      '　' +
      f(lead.v!) +
      ' 元　贡献 ' +
      (lead.share == null ? '无法计算' : percent(lead.share))
    : metric
      ? '毛利率 ' +
        (metric.margin == null ? '无法计算' : percent(metric.margin))
      : kind === 8
        ? '异常命中 ' + Object.keys(d?.hits ?? {}).length + ' 项次'
        : (d?.names[row] ?? '') +
          ' · ' +
          (d?.rows[row]?.[d.columns.indexOf(period)]
            ? fmt(d.rows[row][d.columns.indexOf(period)])
            : '')
  const candidates =
    d?.options.objects?.filter(
      (o) =>
        d.options.candidates?.includes(o.key) &&
        !aliases.some((a) => a.key === o.key),
    ) ?? []
  return (
    <section className="stage finance">
      <div className="line">
        <button onClick={close}>返回查账</button>
        <strong>财务分析</strong>
        {choices(
          types,
          types[kind],
          (s) => {
            setData(undefined)
            showPlot(true)
            changeCategory?.(s)
            setFilter('')
            setSearch('')
            setOnly(false)
            reset()
            say('')
          },
          '分析类别',
        )}
        {choices(
          ['同比分析', '多年度比较', '环比分析', '分月分季度', '自定义期间'],
          mode,
          (s) => {
            if (
              s === '同比分析' &&
              Math.floor(from / 100) !== Math.floor(to / 100)
            )
              setRange([Math.floor(to / 100) * 100 + 1, to])
            setMode(s)
          },
          '比较方式',
        )}
        {mode !== '自定义期间' && mode !== '多年度比较' && (
          <>
            {month(from, (n) => setRange([n, to]), '起始月份')}至
            {month(to, (n) => setRange([from, n]), '截止月份')}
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
        {!time && mode !== '自定义期间' && (
          <details>
            <summary>年度范围</summary>
            <input
              type="number"
              placeholder="最早年份"
              value={first || ''}
              onChange={(e) => setFirst(+e.target.value)}
            />
            <input
              type="number"
              placeholder="最晚年份"
              value={last === 9999 ? '' : last}
              onChange={(e) => setLast(+e.target.value || 9999)}
            />
          </details>
        )}
        <label>
          <input
            type="checkbox"
            checked={annual}
            onChange={() => setAnnual(!annual)}
          />
          开启年化
        </label>
        <select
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
        </select>
        <button disabled={busy} onClick={() => void load()}>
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
            <select
              aria-label="主分母"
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
            </select>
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
              <summary>选择分母</summary>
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
                      k.includes(search) ||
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
            <select
              aria-label="排名口径"
              value={rankMode}
              onChange={(e) => rankBy(e.target.value)}
            >
              <option value="latest">最新年口径</option>
              <option value="per_year">各年独立排名</option>
            </select>
            <select
              value={limit}
              onChange={(e) => {
                setLimit(+e.target.value)
                reset()
              }}
            >
              <option value="5">前五名</option>
              <option value="10">前十名</option>
              <option value="0">全部排名</option>
            </select>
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
            {!!candidates.length && (
              <details>
                <summary>疑似更名 {candidates.length}</summary>
                <div className="rulebox">
                  <p>
                    先勾选同一客商的不同名称，再填统一编号和名称。归并只影响分析展示。
                  </p>
                  {!!checked.length && (!uid.trim() || !label.trim()) && (
                    <p className="warn" role="alert">
                      请填写统一对象编号和统一名称，核对后再确认归并。
                    </p>
                  )}
                  {candidates.map((o) => (
                    <label key={o.key}>
                      <input
                        type="checkbox"
                        checked={checked.includes(o.key)}
                        onChange={() => check(toggle(checked, o.key))}
                      />
                      {o.year} {o.raw}
                    </label>
                  ))}
                  <label>
                    对象编号
                    <input
                      aria-invalid={!!checked.length && !uid.trim()}
                      placeholder="统一对象编号"
                      value={uid}
                      onChange={(e) => setId(e.target.value)}
                    />
                  </label>
                  <label>
                    显示名称
                    <input
                      aria-invalid={!!checked.length && !label.trim()}
                      placeholder="统一名称"
                      value={label}
                      onChange={(e) => setLabel(e.target.value)}
                    />
                  </label>
                  <button
                    disabled={!checked.length || !uid.trim() || !label.trim()}
                    onClick={() =>
                      void changeAliases([
                        ...aliases,
                        ...candidates
                          .filter((o) => checked.includes(o.key))
                          .map((o) => ({ ...o, id: uid, label })),
                      ])
                    }
                  >
                    确认归并
                  </button>
                </div>
              </details>
            )}
            {!!aliases.length && (
              <details>
                <summary>归并记录</summary>
                <div className="rulebox">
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
            )}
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
              {peak ? feeName + ' · 单月最大 ' + f(peak.v!) + ' 元' : summary}
            </b>
            {lead && !time && (
              <button
                onClick={() => {
                  focusFee(lead.label)
                  setMode('分月分季度')
                  setQuarter(false)
                  setSame(false)
                  setRange([d.periods.at(-1)!.from, d.periods.at(-1)!.to])
                }}
              >
                查看增量最大项目的月份
              </button>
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
            · 表内{display.金额单位} ·{' '}
            {kind === 0 ? '图表按占比或百分点显示' : '图表元'}
            <div className="spacer" />
            {kind === 1 && yearView && (
              <button
                onClick={() =>
                  expand(expanded.length ? [] : annualRows.map((m) => m.period))
                }
              >
                {expanded.length ? '收起至年度' : '全部展开月度'}
              </button>
            )}
            {[7, 9].includes(kind) && (
              <select
                aria-label={kind === 9 ? '杜邦期间' : '分析期间'}
                value={period}
                onChange={(e) => setPeriod(+e.target.value)}
              >
                {d.periods.map((x, i) => (
                  <option key={i} value={i}>
                    {x.from}–{x.to}
                  </option>
                ))}
              </select>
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
                row={row}
                pick={pick}
                rank={ranking}
                limit={limit}
                metrics={metrics}
                monthPick={(n, i) => {
                  setRange([n, n])
                  setMode('分月分季度')
                  monthTarget.current = i
                }}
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
                        aux: s.aux ?? '',
                      })
                    }
                  >
                    {s.code} {s.name} · <Money v={s.amount} /> 联查明细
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
                      onDoubleClick={() => {
                        if (!m.months && !m.label) {
                          setRange([m.period, m.period])
                          setMode('分月分季度')
                        }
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
                            {m.period / 100} 年{!m.coverage?.ok && ' · 缺月'}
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
                        {m.marginPp == null
                          ? '无法计算'
                          : f(m.marginPp) + ' 个百分点'}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
            {kind === 8 && !!Object.keys(d.hits).length && (
              <table>
                <thead>
                  <tr>
                    <th>异常项目</th>
                    <th>期间</th>
                    <th>金额</th>
                    <th>变动额</th>
                    <th>触发原因</th>
                  </tr>
                </thead>
                <tbody>
                  {Object.entries(d.hits).map(([key, reason]) => {
                    const [i, k] = key.split(':').map(Number),
                      j = d.columns.indexOf(k)
                    return (
                      <tr key={key} onDoubleClick={() => pick(i, j)}>
                        <td>
                          <button onClick={() => pick(i, j)}>
                            {d.names[i]}
                          </button>
                        </td>
                        <td>{d.periods[k].label}</td>
                        <td className="num">
                          <Money v={d.rows[i][j][1]} />
                        </td>
                        <td className="num">
                          <Money v={k ? d.rows[i][j + 1][1] : null} />
                        </td>
                        <td title={reason}>{reason}</td>
                      </tr>
                    )
                  })}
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
                    <tr key={k + '-' + i}>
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
                          {j === 1 || j === 2 ? (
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
            ) : (
              <table>
                <thead>
                  <tr>
                    <th>项目 / 取数</th>
                    {kind === 2 && (
                      <>
                        <th>贡献占比</th>
                        <th>费用率</th>
                        <th>费用增减额</th>
                      </>
                    )}
                    {d.headers.map((h, j) => (
                      <th
                        key={j}
                        title={h}
                        onClick={() => columns(toggle(cols, j))}
                        className={cols.includes(j) ? 'pick' : ''}
                      >
                        {h.replace(
                          d.periods[d.columns[j]].label,
                          d.periods[d.columns[j]].from +
                            '–' +
                            d.periods[d.columns[j]].to,
                        )}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {ids.slice(page, page + 80).map((i) => (
                    <tr
                      key={i}
                      className={
                        !cols.length && selected.includes(i) ? 'picked' : ''
                      }
                    >
                      <td onClick={() => setRow(i)}>
                        <input
                          type="checkbox"
                          checked={selected.includes(i)}
                          onChange={() => {
                            columns([])
                            select(toggle(selected, i))
                          }}
                        />{' '}
                        {d.names[i]}
                      </td>
                      {kind === 2 && (
                        <>
                          <td className="num">
                            {changes[i].share == null
                              ? '无法计算'
                              : percent(changes[i].share!)}
                          </td>
                          <td className="num">
                            {fmt(
                              d.rows[i][
                                d.rows[i].length -
                                  (d.periods.length > 1 ? 2 : 1)
                              ],
                            )}
                          </td>
                          <td className="num">
                            <Money v={changes[i].v} />
                          </td>
                        </>
                      )}
                      {d.rows[i].map((cell, j) => {
                        const hit = d.hits[i + ':' + d.columns[j]]
                        const pp =
                          d.headers[j].includes('变化(百分点)') ||
                          (d.headers[j].includes('增减') &&
                            d.rows[i][j - 1]?.[2])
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
                          !/率|占比|排名|比重/.test(d.headers[j])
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
                              (hit
                                ? 'hit'
                                : cols.includes(j) &&
                                    (!selected.length || selected.includes(i))
                                  ? 'pick'
                                  : '')
                            }
                            onClick={() => {
                              setRow(i)
                              if (hit) say(hit)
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
                  ))}
                </tbody>
              </table>
            )}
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
              {ids.length} 行 · {d.periods.length} 期 ·
              框选、勾行或点列表头限定范围，双击数字联查。
              <div className="spacer" />
              <button disabled={!page} onClick={() => skip(page - 80)}>
                上一页
              </button>
              {ids.length ? page + 1 : 0}–{Math.min(page + 80, ids.length)}
              <button
                disabled={page + 80 >= ids.length}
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
