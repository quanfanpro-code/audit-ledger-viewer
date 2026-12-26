import { useDisplay, amountText } from './偏好'
import { useEffect, useRef, useState } from 'react'
import { Channel, invoke } from '@tauri-apps/api/core'
import { call } from './Import'
import { writeTable } from './ledger'
import type { Props } from './Stage'

const types =
  '报表结构分析 收入成本分析 期间费用分析 盈利能力分析 偿债能力分析 营运能力分析 成长能力分析 往来及集中度分析 趋势及异常波动分析 杜邦分析'.split(
    ' ',
  )
type Cell = [number, number | null, boolean, string, string]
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
  headers: string[]
  names: string[]
  rows: Cell[][]
  hits: Record<string, string>
  note: string
  periods: { label: string; from: number; to: number }[]
  options: {
    bases: string[]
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
  if (v == null) return copy ? '' : '—'
  if (copy)
    return p
      ? Number((v * 100).toPrecision(14)) + '%'
      : String(+v.toPrecision(15))
  return (
    (p ? v * 100 : v).toLocaleString('zh-CN', {
      minimumFractionDigits: 2,
      maximumFractionDigits: 4,
    }) + (p ? '%' : '')
  )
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
function Plot({
  data: d,
  kind,
  row,
  period,
  open,
}: {
  data: Data
  kind: number
  row: number
  period: number
  open: (r: number, j: number) => void
}) {
  const col = d.columns.indexOf(period)
  if (kind === 9)
    return (
      <svg viewBox="0 0 920 266" aria-label="杜邦分解">
        <path
          d="M460 45V60H265V72M460 60H685V72M265 114V128H135V141M265 128H395V141M135 183V199H108V210M135 199H340V210M395 183V199H570V210M395 199H340M685 114V199H800V210M685 199H570"
          stroke="var(--connector, #7f9fc2)"
          fill="none"
          strokeWidth="2"
        />
        {[
          [460, 23],
          [265, 92],
          [685, 92],
          [135, 161],
          [395, 161],
          [108, 232],
          [340, 232],
          [570, 232],
          [800, 232],
        ].map(([x, y], i) => (
          <g
            key={i}
            role="button"
            tabIndex={0}
            onKeyDown={(e) => {
              if (e.key === 'Enter') open(i, col)
            }}
            onDoubleClick={() => open(i, col)}
            style={{ cursor: 'pointer' }}
          >
            <rect
              x={x - 99}
              y={y - 21}
              width="198"
              height="46"
              rx="7"
              fill={i === 0 ? '#1959a8' : 'var(--heading, #eaf3ff)'}
              stroke="var(--connector, #adc7e7)"
            />
            <text
              x={x}
              y={y - 3}
              textAnchor="middle"
              fill={i === 0 ? 'white' : 'var(--text, #234d7a)'}
            >
              {d.names[i]}
              <tspan fontWeight="bold" x={x} dy="19">
                {fmt(d.rows[i][col])}
              </tspan>
            </text>
          </g>
        ))}
        <text x="465" y="96">
          ×
        </text>
        <text x="260" y="165">
          ×
        </text>
      </svg>
    )
  if (!d.rows[row]) return null
  const values = d.periods.map((_, i) => d.rows[row][d.columns.indexOf(i)])
  const nums = values.map((x) => x[1] ?? 0),
    min = Math.min(...nums, 0),
    max = Math.max(...nums, 0)
  const point = (i: number) => [
    60 + i * 92,
    145 - ((nums[i] - min) * 110) / (max - min || 1),
  ]
  return (
    <svg
      width={Math.max(500, values.length * 92 + 45)}
      height="185"
      aria-label="同期趋势"
    >
      {values.map((v, i) => {
        const [x, y] = point(i),
          [px, py] = point(i - 1)
        return (
          <g
            key={i}
            onDoubleClick={() => open(row, d.columns.indexOf(i))}
            style={{ cursor: 'pointer' }}
          >
            {i > 0 && v[1] != null && values[i - 1][1] != null && (
              <line
                x1={px}
                y1={py}
                x2={x}
                y2={y}
                stroke="var(--series-blue, #3675c5)"
                strokeWidth="2"
              />
            )}
            {v[1] != null && (
              <circle cx={x} cy={y} r={5} fill="var(--series-green, #168679)" />
            )}
            <text x={x} y={y - 10} textAnchor="middle">
              {fmt(v)}
            </text>
            <text x={x} y={173} textAnchor="middle">
              {d.periods[i].to}
            </text>
            <title>{d.periods[i].label}</title>
          </g>
        )
      })}
    </svg>
  )
}
export function Finance({
  name,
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
  const monthly = name === '月间分析'
  const [from, to] = range ?? [
    monthly ? start : Math.max(start, Math.floor(end / 100) * 100 + 1),
    end,
  ]
  const [kind, setKind] = useState(monthly ? 8 : 0),
    [mode, setMode] = useState(
      monthly || Math.floor(from / 100) !== Math.floor(to / 100)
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
  const [bases, setBases] = useState<string[]>([]),
    [search, setSearch] = useState(''),
    [filter, setFilter] = useState(''),
    [row, setRow] = useState(0),
    [period, setPeriod] = useState(-1)
  const [d, setData] = useState<Data>(),
    [error, err] = useState(''),
    [msg, say] = useState(''),
    [busy, wait] = useState(false),
    [ready, init] = useState(false),
    [only, setOnly] = useState(false),
    [plot, showPlot] = useState(true)
  const [aliases, rename] = useState<Alias[]>([]),
    [align, match] = useState<{ year: number; code: string; name: string }[]>(
      [],
    ),
    [checked, check] = useState<string[]>([]),
    [uid, setId] = useState(''),
    [label, setLabel] = useState('')
  const [savedAlign, setSavedAlign] = useState(align)
  const alignmentErrors = align.map((r, i) => ({
    year: !Number.isInteger(r.year) || r.year < 1900 || r.year > 9999,
    code:
      !r.code.trim() ||
      align
        .slice(0, i)
        .some((x) => x.year === r.year && x.code.trim() === r.code.trim()),
    name: !r.name.trim(),
  }))
  const invalidRow = alignmentErrors.findIndex((row) =>
    Object.values(row).some(Boolean),
  )
  const [rules, setRules] = useState([initial]),
    [alerts, enable] = useState(false),
    [supplier, setSupplier] = useState(false),
    [rank, setRank] = useState('余额'),
    [limit, setLimit] = useState(5)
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
    bases,
    aliases,
    align: savedAlign,
    rules,
    alerts,
    supplier,
    rank,
    reclass,
  }
  const tag = useRef(0)
  const reset = () => {
    skip(0)
    select([])
    columns([])
    explain(undefined)
  }
  useEffect(() => {
    call<typeof request>('analysisPrefs')
      .then((x) => {
        rename(x.aliases ?? [])
        match(x.align ?? [])
        setSavedAlign(x.align ?? [])
        setRules(x.rules ?? [initial])
        enable(!!x.alerts)
        init(true)
      })
      .catch((e) => err(String(e)))
  }, [])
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
    if (!ready) return
    setData(undefined)
    tag.current++
    const t = setTimeout(() => void load(), 160)
    return () => clearTimeout(t)
  }, [ready, JSON.stringify(request)])
  const prefs = async (patch: object) => {
    try {
      await call('analysisPrefs', {
        aliases,
        align: savedAlign,
        rules,
        alerts,
        ...patch,
        save: true,
      })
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
        { ticket: d.ticket, index },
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
  const output = async (copy = false, batch = false) => {
    if (!d) return
    try {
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
          finance: true,
          ticket: d.ticket,
          batch,
          ...(batch ? {} : { rowsSelected: chosen, colsSelected: fields }),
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
            setKind(types.indexOf(s))
            setFilter('')
            setBases([])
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
          <option value="true">各期重分类</option>
          <option value="false">各期原账</option>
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
        {[0, 2].includes(kind) && (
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
                {d?.options.bases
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
                  void prefs({ alerts: !alerts })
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
                  void prefs({ rules: v })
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
          <details>
            <summary>跨年科目对照</summary>
            <div className="rulebox">
              同一归属下，将拆分前后各科目填为同一个对照名。保存后生效。
              {invalidRow >= 0 && (
                <p className="warn" role="alert">
                  第 {invalidRow + 1}{' '}
                  行需要核对。请填四位年度、原科目编码和对照名，同一年不能重复填同一编码。
                </p>
              )}
              {align.map((r, i) => (
                <div className="alignment" key={i}>
                  {(['year', 'code', 'name'] as const).map((k, j) => (
                    <input
                      key={k}
                      aria-label={['年度', '原科目编码', '对照名'][j]}
                      aria-invalid={alignmentErrors[i][k]}
                      value={r[k]}
                      placeholder={['年度', '原科目编码', '对照名'][j]}
                      onChange={(e) =>
                        match(
                          align.map((x, n) =>
                            i === n
                              ? {
                                  ...x,
                                  [k]: j ? e.target.value : +e.target.value,
                                }
                              : x,
                          ),
                        )
                      }
                    />
                  ))}
                  <button
                    onClick={() => match(align.filter((_, n) => i !== n))}
                  >
                    移除
                  </button>
                </div>
              ))}
              <button
                onClick={() =>
                  match([
                    ...align,
                    { year: Math.floor(to / 100), code: '', name: '' },
                  ])
                }
              >
                新增对照
              </button>
              <button
                disabled={invalidRow >= 0}
                onClick={async () => {
                  if (await prefs({ align })) setSavedAlign(align)
                }}
              >
                保存对照
              </button>
            </div>
          </details>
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
        <button disabled={!chosen.length} onClick={() => void output(true)}>
          复制值
        </button>
        <button
          className="primary"
          disabled={!chosen.length || !!job}
          onClick={() => void output()}
        >
          导出 XLSX
        </button>
        <button disabled={!d || !!job} onClick={() => void output(false, true)}>
          十表合并导出
        </button>
      </div>
      {job && (
        <div className="feedback">
          {job}
          <button onClick={() => void invoke('stop_job')}>取消导出</button>
        </div>
      )}
      {(error || busy || msg) && (
        <div className={error ? 'fault' : 'feedback'}>
          {error || (busy ? '正在按年度取数…' : msg)}
        </div>
      )}
      {d && (
        <>
          <div className="line">
            <small>
              {d.periods.some((p) => p.label.includes('含调整期数据')) &&
                '含调整期数据　'}
              {d.note.replace(
                '单位元',
                '表内金额单位' + display.金额单位 + '，图表及来源金额为元',
              )}
            </small>
            <details>
              <summary>覆盖与取数说明</summary>
              <div className="rulebox">
                {d.options.notices.map((n, i) => (
                  <p key={i}>{n}</p>
                ))}
              </div>
            </details>
            {kind === 9 ? (
              <select
                aria-label="杜邦期间"
                value={period}
                onChange={(e) => setPeriod(+e.target.value)}
              >
                {d.periods.map((p, i) => (
                  <option key={i} value={i}>
                    {p.label}
                  </option>
                ))}
              </select>
            ) : (
              <strong>{d.names[row]}</strong>
            )}
            <button onClick={() => showPlot(!plot)}>
              {plot ? '收起图形' : '展开图形'}
            </button>
          </div>
          {kind === 7 &&
            d.options.notices.some((n) => n.includes('缺少客户')) && (
              <div className="hint">
                部分销售收入缺少客户直挂或可靠拆分依据，不以含税应收发生额替代。
              </div>
            )}
          {plot && !!d.rows.length && period >= 0 && (
            <div className="plot">
              <Plot
                data={d}
                kind={kind}
                row={row}
                period={period}
                open={open}
              />
            </div>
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
                        aux: s.aux,
                      })
                    }
                  >
                    {s.code} {s.name} · {s.amount} 联查明细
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
            <table>
              <thead>
                <tr>
                  <th>项目 / 取数</th>
                  {d.headers.map((h, j) => (
                    <th
                      key={j}
                      title={h}
                      onClick={() => columns(toggle(cols, j))}
                      className={cols.includes(j) ? 'pick' : ''}
                    >
                      {h}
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
                    {d.rows[i].map((cell, j) => {
                      const hit = d.hits[i + ':' + d.columns[j]]
                      return (
                        <td
                          key={j}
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
                            (display.操作提示 === '开启'
                              ? '双击查看计算式与来源'
                              : '')
                          }
                          className={
                            'num ' +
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
                          {cell[1] != null &&
                          !cell[2] &&
                          !cell[4] &&
                          !/率|倍数|乘数|天数|排名|周转次数|比例|占比|排名|比重|比率|每股|系数/.test(
                            d.names[i],
                          ) &&
                          !/率|占比|排名|比重/.test(d.headers[j])
                            ? amountText(cell[1], display)
                            : fmt(cell)}
                        </td>
                      )
                    })}
                  </tr>
                ))}
              </tbody>
            </table>
            {!ids.length && <p>当前条件下无适用数据，请查看覆盖与取数说明。</p>}
          </div>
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
        </>
      )}
    </section>
  )
}
