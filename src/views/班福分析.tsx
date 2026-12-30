import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { call } from '../Import'
import type { Props } from '../Stage'
import { PeriodPicker } from '../components/PeriodPicker'
import { isChildCode, useAccounts } from '../format'
import './班福分析.css'

const digits = [1, 2, 3, 4, 5, 6, 7, 8, 9]
const theory = (d: number) => Math.log10(1 + 1 / d) * 100
const pct = (n: number) => n.toFixed(2) + '%'
const signed = (n: number) => (n > 0 ? '+' : '') + n.toFixed(2)
const fmt = (n: number) => n.toLocaleString('zh-CN')
const blank = () => Array<number>(10).fill(0)
type Data = {
  names?: Record<string, string>
  parents?: Record<string, string>
  counts: Record<string, Record<string, number[]>>
  saveNotice?: string
}
function cell(row: number[], d: number) {
  const expected = theory(d),
    actual = row[0] ? (row[d] * 100) / row[0] : 0
  const delta = actual - expected,
    relative = (delta / expected) * 100
  const excess = Math.abs(relative) - 10
  const alpha =
    excess <= 10
      ? 0.02 + (0.16 * Math.expm1((4 * excess) / 90)) / Math.expm1(4)
      : 0.022 +
        (0.298 * Math.expm1(0.04 * Math.min(excess - 10, 80))) / Math.expm1(3.2)
  const backgroundColor = !row[0]
    ? 'transparent'
    : excess <= 1e-10
      ? 'var(--bf-green)'
      : 'rgba(' +
        (relative < 0 ? '42,130,231,' : '248,139,40,') +
        alpha.toFixed(3) +
        ')'
  return {
    actual,
    delta,
    backgroundColor,
    title: row[0]
      ? '首位数 ' +
        d +
        '　' +
        fmt(row[d]) +
        ' 笔\n实际占比 ' +
        pct(actual) +
        '　理论占比 ' +
        pct(expected) +
        '\n偏差 ' +
        signed(delta) +
        ' 个百分点　相对偏离率 ' +
        signed(relative) +
        '%'
      : '没有有效样本',
  }
}

function Plot({
  row,
  bars,
  open,
}: {
  row: number[]
  bars: boolean
  open: (d: number) => void
}) {
  const series = digits.map((d) => cell(row, d))
  const top =
    Math.ceil((Math.max(theory(1), ...series.map((c) => c.actual)) + 1) / 5) * 5
  const x = (d: number) => 104 + (d - 1) * 110
  const y = (p: number) => 215 - (190 * p) / top
  const actual = digits.map((d) => x(d) + ',' + y(series[d - 1].actual))
  const expected = digits.map((d) => x(d) + ',' + y(theory(d)))
  return (
    <svg
      className="bf-chart"
      viewBox="0 0 1040 245"
      preserveAspectRatio="none"
      aria-label="首位数分布曲线"
    >
      {Array.from({ length: 8 }, (_, i) => {
        const n = (top * i) / 7
        return (
          <g key={i}>
            <line
              x1="50"
              x2="1032"
              y1={y(n)}
              y2={y(n)}
              stroke="var(--line)"
              strokeDasharray="4 3"
            />
            <text x="44" y={y(n) + 4} textAnchor="end">
              {Number(n.toFixed(1))}%
            </text>
          </g>
        )
      })}
      {!bars && (
        <>
          <polygon
            points={[...actual, ...expected.slice().reverse()].join(' ')}
            fill="#4186db"
            opacity=".2"
          />
          <polyline
            points={actual.join(' ')}
            stroke="#2168d8"
            fill="none"
            strokeWidth="2.8"
          />
        </>
      )}
      {bars &&
        digits.map((d) => (
          <rect
            key={d}
            x={x(d) - 27}
            y={y(series[d - 1].actual)}
            width="54"
            height={215 - y(series[d - 1].actual)}
            fill="#4584dc"
          />
        ))}
      <polyline
        points={expected.join(' ')}
        stroke="#ec8128"
        strokeDasharray="7 4"
        strokeWidth="2.5"
        fill="none"
      />
      {digits.map((d) => {
        const c = series[d - 1]
        return (
          <g key={d} data-digit={d} onDoubleClick={() => open(d)}>
            <circle
              cx={x(d)}
              cy={y(theory(d))}
              fill="var(--surface)"
              stroke="#ec8128"
              strokeWidth="2"
              r="4"
            />
            {!bars && (
              <circle
                cx={x(d)}
                cy={y(c.actual)}
                fill="#2168d8"
                stroke="white"
                r="4"
              />
            )}
            <text
              x={x(d)}
              y={Math.min(y(c.actual), y(theory(d))) - 10}
              textAnchor="middle"
            >
              {pct(c.actual)}
            </text>
            <text x={x(d)} y="236" textAnchor="middle">
              {d}
            </text>
            <rect x={x(d) - 54} width="109" height="245" fill="transparent">
              <title>{c.title}</title>
            </rect>
          </g>
        )
      })}
    </svg>
  )
}

function aggregate(
  data: Data | undefined,
  from: number,
  to: number,
  directory: ReturnType<typeof useAccounts>,
) {
  const rows = new Map<string, number[]>([['', blank()]])
  const children = new Map<string, string[]>()
  const codes = new Set<string>()
  for (const [p, part] of Object.entries(data?.counts ?? {})) {
    if (+p < from || (to && +p > to + (to % 100 === 12 ? 87 : 0))) continue
    for (const [code, values] of Object.entries(part)) {
      if (!code) continue
      codes.add(code)
      const row = rows.get(code) ?? blank()
      values.forEach((n, i) => {
        row[0] += n
        row[i + 1] += n
      })
      rows.set(code, row)
    }
  }
  // 只沿目录中真实存在的科目逐层归集，保留直接记在上级的分录。
  const direct = new Set(codes)
  const parents = new Map<string, string>()
  for (const code of codes) {
    let parent = data?.parents?.[code]
    if (parent === undefined) {
      for (let i = code.length - 1; i > 0; i--) {
        const prefix = code.slice(0, i)
        if ((codes.has(prefix) || directory.raw(prefix) || data?.names?.[prefix] !== undefined) &&
            isChildCode(prefix, code)) {
          parent = prefix
          break
        }
      }
    }
    parent ??= ''
    if (parent) codes.add(parent)
    parents.set(code, parent)
    const group = children.get(parent) ?? []
    group.push(code)
    children.set(parent, group)
  }
  function rollup(code: string) {
    const sum = rows.get(code) ?? blank()
    for (const child of children.get(code) ?? [])
      rollup(child).forEach((n, i) => (sum[i] += n))
    rows.set(code, sum)
    return sum
  }
  rollup('')
  return { rows, children, direct, parents }
}

export function Benford(p: Props) {
  const directory = useAccounts()
  const [data, setData] = useState<Data>(),
    [error, warn] = useState(''),
    [attempt, retry] = useState(0)
  const [[from, to], range] = useState([0, 0])
  const [rank, setRank] = useState(0),
    [selected, pick] = useState(''),
    [mode, show] = useState('实际占比')
  const [bars, bar] = useState(false),
    [hidden, hide] = useState(false)
  const [queries, search] = useState(['', '']),
    [trees, setTrees] = useState([new Set<string>(), new Set<string>()])
  const [help, toggle] = useState(false)
  const main = useRef<HTMLDivElement>(null),
    scroll = useRef([0, 0])
  function choose(d: number) {
    if (!rank && main.current)
      scroll.current = [main.current.scrollLeft, main.current.scrollTop]
    setRank(d)
  }
  useLayoutEffect(() => {
    if (!rank) main.current?.scrollTo(scroll.current[0], scroll.current[1])
  }, [rank])
  const index = rank ? 1 : 0,
    term = queries[index].trim().toLowerCase(),
    expanded = trees[index]
  function expand(next: Set<string>) {
    setTrees(trees.map((t, i) => (i === index ? next : t)))
  }
  useEffect(() => {
    let live = true
    setData(undefined)
    warn('')
    call<Data>('benford', { bookPath: p.bookPath, revision: p.revision })
      .then((x) => {
        if (live) setData(x)
      })
      .catch((e) => {
        if (live) warn(String(e))
      })
    return () => {
      live = false
    }
  }, [p.bookPath, p.revision, attempt])
  const { rows, children, direct, parents } = useMemo(
    () => aggregate(data, from, to, directory),
    [data, from, to, directory],
  )
  const all = rows.get('')!,
    active = rows.has(selected) ? selected : '',
    current = rows.get(active)!
  const order = useMemo(() => {
    const list: { code: string; level: number; place: number }[] = []
    const found = new Set<string>()
    if (term)
      for (const code of rows.keys()) {
        if (
          (code + (directory.path(code) || data?.names?.[code] || ''))
            .toLowerCase()
            .includes(term)
        ) {
          found.add(code)
          for (let p = parents.get(code); p; p = parents.get(p)) found.add(p)
        }
      }
    function visit(parent: string, level: number) {
      const group = [...(children.get(parent) ?? [])].sort(
        (a, b) =>
          (rank ? rows.get(b)![rank] - rows.get(a)![rank] : 0) ||
          a.localeCompare(b),
      )
      group.forEach((code, i) => {
        if (term && !found.has(code)) return
        list.push({ code, level, place: i + 1 })
        if (term || expanded.has(code)) visit(code, level + 1)
      })
    }
    visit('', 0)
    return list
  }, [rows, children, parents, directory, expanded, term, rank])
  function change(a: number, b: number) {
    range([a, b])
    pick('')
  }
  function reset() {
    change(0, 0)
    scroll.current = [0, 0]
    setRank(0)
    main.current?.scrollTo(0, 0)
    show('实际占比')
    search(['', ''])
    setTrees([new Set(), new Set()])
    hide(false)
    bar(false)
  }
  const branches = [...children.keys()].filter(Boolean)
  const full = !!branches.length && branches.every((c) => expanded.has(c))
  function label(code: string, level: number) {
    return (
      <td title={directory.path(code)} style={{ paddingLeft: 9 + level * 21 }}>
        {children.has(code) && !term ? (
          <button
            aria-label={(expanded.has(code) ? '收起' : '展开') + code}
            aria-expanded={expanded.has(code)}
            onClick={(e) => {
              e.stopPropagation()
              const next = new Set(expanded)
              if (next.has(code)) next.delete(code)
              else next.add(code)
              expand(next)
            }}
            onDoubleClick={(e) => e.stopPropagation()}
          >
            {expanded.has(code) ? '−' : '+'}
          </button>
        ) : (
          <span className="indent" />
        )}
        <span className="bf-code">{code}</span>
        {directory.raw(code) || data?.names?.[code]}
      </td>
    )
  }
  function cells(r: number[]) {
    return (
      <>
        <td>{fmt(r[0])}</td>
        {digits.map((d) => {
          const c = cell(r, d)
          return (
            <td
              key={d}
              data-digit={d}
              title={c.title}
              style={{ backgroundColor: c.backgroundColor }}
              onDoubleClick={() => choose(d)}
            >
              {mode === '实际占比'
                ? pct(c.actual)
                : mode === '出现次数'
                  ? fmt(r[d])
                  : signed(c.delta)}
            </td>
          )
        })}
      </>
    )
  }
  function drill(code: string) {
    const codes: string[] = []
    function collect(key: string) {
      if (direct.has(key)) codes.push(key)
      children.get(key)?.forEach(collect)
    }
    collect(code)
    p.drill({ code, codes, from, to, leading: rank })
  }
  const roots = children.get('') ?? []
  return (
    <section className="stage benford">
      <div className="line">
        {rank > 0 && <button onClick={() => choose(0)}>返回班福分析</button>}
        <PeriodPicker
          start={p.start}
          end={p.end}
          from={from}
          to={to}
          years={p.yearRanges}
          periods={p.periods}
          change={(v) => change(v.from, v.to)}
        />
        <span className="bf-space" />
        {!rank && (
          <button onClick={() => hide(!hidden)}>
            {hidden ? '展开图表' : '收起图表'}
          </button>
        )}
        <button onClick={() => toggle(!help)}>计算口径</button>
        <button onClick={reset}>重置</button>
      </div>
      {help && (
        <div className="line">
          每条序时账分录取借贷绝对值之和的首个非零数字，红字计入，零额不计。理论占比为
          log₁₀(1 +
          1/d)。主表以本科目样本数为分母，排名以全账套该首位数总笔数为分母。偏差以百分点显示，相对偏离率为偏差除以理论占比。颜色仅表示偏离程度。
        </div>
      )}
      {data?.saveNotice && <div className="line">{data.saveNotice}</div>}
      {!all[0] ? (
        <div className="line">
          {error ||
            (!data ? '正在读取班福分析…' : '所选期间没有非零序时账分录')}
          {error && <button onClick={() => retry(attempt + 1)}>重试</button>}
        </div>
      ) : (
        <>
          {!rank && !hidden && (
            <div className="bf-box">
              <div className="line">
                <strong>
                  {active
                    ? directory.label(
                        active,
                        directory.raw(active) || data?.names?.[active],
                      )
                    : '全账套合计'}
                </strong>
                样本数 {fmt(current[0])} 笔<span className="bf-space" />
                <span className="bf-actual">实际占比</span>
                <span className="bf-theory">班福理论占比</span>
                <button aria-pressed={!bars} onClick={() => bar(false)}>
                  双折线
                </button>
                <button aria-pressed={bars} onClick={() => bar(true)}>
                  柱线图
                </button>
              </div>
              <Plot row={current} bars={bars} open={choose} />
              <div className="bf-strip">
                <small>
                  偏差
                  <br />
                  百分点
                </small>
                {digits.map((d) => {
                  const c = cell(current, d)
                  return (
                    <button
                      key={d}
                      style={{ backgroundColor: c.backgroundColor }}
                      title={c.title}
                      onDoubleClick={() => choose(d)}
                    >
                      {signed(c.delta)}
                    </button>
                  )
                })}
              </div>
            </div>
          )}
          {rank > 0 && (
            <div className="bf-box">
              <div className="line">
                <strong>首位数 {rank} 的科目分布</strong>全账套共{' '}
                {fmt(all[rank])} 笔，涉及{' '}
                {roots.filter((c) => rows.get(c)![rank]).length} 个一级科目
              </div>
              <div className="bf-digits">
                {digits.map((d) => {
                  const c = cell(all, d)
                  return (
                    <button
                      key={d}
                      title={c.title}
                      style={{ backgroundColor: c.backgroundColor }}
                      aria-pressed={d === rank}
                      onClick={() => choose(d)}
                    >
                      <b>{d}</b>
                      <small>{fmt(all[d])} 笔</small>
                    </button>
                  )
                })}
              </div>
            </div>
          )}
          <div className="bf-box bf-list">
            <div className="line">
              <strong>{rank ? '科目排名' : '首位数分布'}</strong>
              {!rank &&
                ['实际占比', '出现次数', '偏差'].map((m) => (
                  <button
                    key={m}
                    aria-pressed={mode === m}
                    onClick={() => show(m)}
                  >
                    {m}
                  </button>
                ))}
              <span className="bf-key">
                相对偏离 <i />
                低于 −10%
                <i />
                ±10% 内<i />
                高于 +10%
              </span>
              <span className="bf-space" />
              <input
                type="search"
                placeholder="搜索科目编码或名称"
                value={queries[index]}
                onChange={(e) =>
                  search(
                    queries.map((q, i) => (i === index ? e.target.value : q)),
                  )
                }
              />
              <button
                disabled={!branches.length}
                onClick={() => {
                  search(queries.map((q, i) => (i === index ? '' : q)))
                  expand(new Set(full || term ? [] : branches))
                }}
              >
                {term ? '退出搜索' : full ? '全部收起' : '全部展开'}
              </button>
            </div>
            <div className="bf-scroll" ref={main} hidden={!!rank}>
              <table>
                <thead>
                  <tr>
                    <th>
                      科目编码 / 名称<small>班福理论占比</small>
                    </th>
                    <th>
                      样本数<small>笔</small>
                    </th>
                    {digits.map((d) => (
                      <th
                        key={d}
                        tabIndex={0}
                        data-digit={d}
                        onDoubleClick={() => choose(d)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') choose(d)
                        }}
                      >
                        {d}
                        <small>{pct(theory(d))}</small>
                      </th>
                    ))}
                  </tr>
                  <tr className="bf-total" onClick={() => pick('')}>
                    <td>全账套合计</td>
                    {cells(all)}
                  </tr>
                </thead>
                <tbody>
                  {!rank &&
                    order.map(({ code, level }) => (
                      <tr
                        key={code}
                        data-code={code}
                        className={code === active ? 'bf-active' : ''}
                        onClick={() => pick(code)}
                      >
                        {label(code, level)}
                        {cells(rows.get(code)!)}
                      </tr>
                    ))}
                </tbody>
              </table>
            </div>
            {rank > 0 && (
              <div className="bf-scroll" key={rank}>
                <table className="bf-rank">
                  <thead>
                    <tr>
                      <th>排名</th>
                      <th>科目编码 / 名称</th>
                      <th>科目样本数</th>
                      <th>出现次数（降序）</th>
                      <th>占首位数 {rank} 总笔数的比例</th>
                    </tr>
                  </thead>
                  <tbody>
                    {order.map(({ code, level, place }) => {
                      const r = rows.get(code)!,
                        share = all[rank] ? (r[rank] * 100) / all[rank] : 0
                      return (
                        <tr
                          tabIndex={0}
                          key={code}
                          data-code={code}
                          onDoubleClick={() => drill(code)}
                          onKeyDown={(e) => {
                            if (
                              e.key === 'Enter' &&
                              e.target === e.currentTarget
                            )
                              drill(code)
                          }}
                        >
                          <td>{level ? '' : place}</td>
                          {label(code, level)}
                          <td>{fmt(r[0])}</td>
                          <td>{fmt(r[rank])}</td>
                          <td>
                            <span className="bf-track">
                              <i style={{ width: share + '%' }} />
                            </span>
                            {all[rank] ? pct(share) : '—'}
                          </td>
                        </tr>
                      )
                    })}
                  </tbody>
                </table>
              </div>
            )}
            {!order.length && <div className="line">未找到匹配科目</div>}
            <div className="line">
              <small>
                {rank
                  ? '点击加号展开下级，双击科目查看明细账。上级已含下级。'
                  : '单击科目联动图表，双击首位数、图表或数值格查看全账套科目排名。'}
              </small>
              <span className="bf-space" />
              {roots.length} 个一级科目　{fmt(rank ? all[rank] : all[0])} 笔
            </div>
          </div>
        </>
      )}
    </section>
  )
}
