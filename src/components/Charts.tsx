import { Fragment, useState } from 'react'
import { amount, percent, twoDecimals as number } from '../format'
import { useDisplay } from '../偏好'
type V = number | null
type Series = {
  name: string
  values: V[]
  line?: boolean
  right?: boolean
  hits?: boolean[]
}
export const colors = [
  '#337bcc',
  '#159687',
  '#cc842d',
  '#8f72c7',
  '#50a6ca',
  '#d16c76',
  '#71994a',
  '#5364ac',
  '#b56eaa',
  '#a38b50',
]
function scale(values: V[]) {
  const max =
    values.reduce<number>((a, x) => Math.max(a, Math.abs(x ?? 0)), 0) || 1
  const step = 10 ** Math.floor(Math.log10(max))
  return Math.ceil(max / step) * step
}
type Guide = { value: number; label: string; right?: boolean }
export function Chart({
  labels,
  series,
  open,
  unit = '元',
  stacked = false,
  guides = [],
}: {
  labels: string[]
  series: Series[]
  open: (i: number, j: number) => void
  unit?: string
  stacked?: boolean
  guides?: Guide[]
}) {
  const display = useDisplay()
  const bars = series.filter((s) => !s.line)
  const stack =
    stacked &&
    bars.every((s) => !s.right && s.values.every((v) => (v ?? 0) >= 0))
  const bases = labels.map(() => 0)
  const offsets = bars.map((s) =>
    s.values.map((v, i) => {
      const base = bases[i]
      if (stack) bases[i] += v ?? 0
      return base
    }),
  )
  const max = (right: boolean) =>
    scale([
      ...series.filter((s) => !!s.right === right).flatMap((s) => s.values),
      ...guides.filter((g) => !!g.right === right).map((g) => g.value),
      ...(right ? [] : bases),
    ])
  const left = max(false),
    right = max(true),
    dual = series.some((s) => s.right) || guides.some((g) => g.right)
  const positive =
    series.some((s) => s.values.some((v) => (v ?? 0) > 0)) ||
    guides.some((g) => g.value > 0)
  const negative =
    series.some((s) => s.values.some((v) => (v ?? 0) < 0)) ||
    guides.some((g) => g.value < 0)
  const zero = !negative ? 188 : !positive ? 34 : 111
  const span = positive && negative ? 77 : 154
  const ticks =
    positive && negative
      ? [-1, -0.5, 0, 0.5, 1]
      : [0, 0.25, 0.5, 0.75, 1].map((v) => (negative ? -v : v))
  const axisUnit =
    unit !== '元'
      ? unit
      : amount(left, display).text.length > 12
        ? left >= 1e8
          ? '亿元'
          : '万元'
        : display.金额单位
  const divisor =
    ({ 万元: 1e4, 百万元: 1e6, 亿元: 1e8 } as Record<string, number>)[
      axisUnit
    ] ?? 1
  const tick = (v: number, u: string) => {
    if (!v) return '0'
    const n = u === '%' ? v * 100 : v / (u === axisUnit ? divisor : 1)
    return (
      (Math.abs(n) >= 1e7 || Math.abs(n) < 0.001
        ? n.toExponential(2)
        : n.toLocaleString('en-US', { maximumSignificantDigits: 6 })) +
      (u === '%' ? '%' : '')
    )
  }
  const width = (dual ? 955 : 1050) - 130,
    step = width / Math.max(1, labels.length)
  const x = (i: number) => 130 + step * (i + 0.5)
  const y = (v: number, s: { right?: boolean }) =>
    zero - (v / (s.right ? right : left)) * span
  const w = Math.min(48, (step * 0.75) / (stack ? 1 : Math.max(1, bars.length)))
  const fmt = (v: number, u: string) =>
    u === '%'
      ? percent(v)
      : u === '元'
        ? amount(v, display).text + display.金额单位
        : number(v) + u
  return (
    <div className="chart cartesian">
      <div className="chart-legend">
        {series.map((s, j) => (
          <span key={j}>
            <i style={{ background: colors[j % colors.length] }} />
            {s.name}
            {s.right ? '（右轴）' : ''}
          </span>
        ))}
        {guides.map((g) => (
          <small key={g.label}>{g.label}</small>
        ))}
      </div>
      <svg
        viewBox="0 0 1080 222"
        aria-label={series.map((s) => s.name).join('、') || '暂无可用数据'}
      >
        <text x="122" y="14" textAnchor="end">
          {axisUnit}
        </text>
        {ticks.map((t) => (
          <g key={t} transform={'translate(0 ' + (zero - t * span) + ')'}>
            <line
              x1="130"
              x2={130 + width}
              stroke={t ? 'var(--line)' : 'var(--muted)'}
              className={t ? '' : 'zero'}
            />
            <text className="num" textAnchor="end" x="122" y="4">
              {tick(t * left, axisUnit)}
            </text>
            {dual && (
              <text className="num" x="963" y="4">
                {tick(t * right, '%')}
              </text>
            )}
          </g>
        ))}
        {labels.map(
          (s, i) =>
            i %
              Math.ceil((labels.length * (s.length > 8 ? 118 : 66)) / width) ===
              0 && (
              <text
                key={i}
                className="num"
                x={x(i)}
                y="212"
                textAnchor="middle"
              >
                {s}
              </text>
            ),
        )}
        {series.map((s, j) => {
          const color = colors[j % colors.length],
            bar = bars.indexOf(s)
          return (
            <g data-series={j} key={j} fill={color}>
              {s.values.map((n, i) => {
                if (n == null) return null
                const prev = s.values[i - 1],
                  base = offsets[bar]?.[i] ?? 0,
                  cy = y(base + n, s),
                  cx = x(i)
                const fill = s.hits?.[i] ? 'var(--danger)' : color
                return (
                  <g key={i} onClick={() => open(i, j)}>
                    <title>
                      {labels[i]} · {s.name}　{fmt(n, s.right ? '%' : unit)}
                    </title>
                    {s.line ? (
                      <>
                        {prev != null && (
                          <line
                            stroke={color}
                            strokeWidth="2"
                            x1={x(i - 1)}
                            x2={cx}
                            y1={y(prev, s)}
                            y2={cy}
                          />
                        )}
                        <circle
                          cx={cx}
                          cy={cy}
                          r={s.hits?.[i] ? 6 : 4}
                          fill={fill}
                        />
                      </>
                    ) : (
                      <rect
                        x={cx + w * (stack ? -0.5 : bar - bars.length / 2)}
                        y={Math.min(y(base, s), cy)}
                        width={w * 0.91}
                        height={Math.max(0.8, Math.abs(y(base, s) - cy))}
                        fill={fill}
                        rx="2"
                      />
                    )}
                  </g>
                )
              })}
            </g>
          )
        })}
        {guides.map((g) => (
          <line
            key={g.label}
            className="chart-guide"
            x1="130"
            x2={130 + width}
            y1={y(g.value, g)}
            y2={y(g.value, g)}
            stroke="var(--muted)"
            strokeDasharray="6 5"
            pointerEvents="none"
          >
            <title>{g.label}</title>
          </line>
        ))}
        {!series.some((s) => s.values.some((v) => v != null)) && (
          <text x="540" y="89" textAnchor="middle">
            当前期间未提供可用数据
          </text>
        )}
      </svg>
    </div>
  )
}
export type Slice = {
  label: string
  amount: number
  share: number
  open?: () => void
  color?: string
  members?: Slice[]
}
export function DonutChart({
  items,
  title,
  primary,
  secondary,
  note,
  empty = '无可用占比',
}: {
  items: Slice[]
  title: string
  primary: string
  secondary: string
  note?: string
  empty?: string
}) {
  const display = useDisplay()
  const [hover, setHover] = useState<number>()
  const [expanded, expand] = useState(false)
  const positive = items.filter((x) => x.amount > 0 && x.share > 0)
  const total = positive.reduce((n, x) => n + x.share, 0)
  let angle = -Math.PI / 2
  const point = (a: number, r: number) =>
    [100 + r * Math.cos(a), 100 + r * Math.sin(a)].join(' ')
  const slices = positive.map((item, i) => {
    const { label, share, members } = item
    const open = members ? () => expand(!expanded) : item.open
    const start = angle
    angle += Math.min(share / total, 0.99999999) * 2 * Math.PI
    const big = angle - start > Math.PI ? 1 : 0
    const d =
      'M' +
      point(start, 96) +
      ' A96 96 0 ' +
      big +
      ' 1 ' +
      point(angle, 96) +
      ' L' +
      point(angle, 70) +
      ' A70 70 0 ' +
      big +
      ' 0 ' +
      point(start, 70) +
      ' Z'
    const value = amount(item.amount, display).text + display.金额单位
    const hint = [
      label,
      percent(share),
      value,
      amount(item.amount, display).title,
    ].join(' · ')
    const props = {
      onClick: open,
      onMouseEnter: () => setHover(i),
      onMouseLeave: () => setHover(undefined),
      className: hover === i ? 'active-slice' : '',
    }
    return {
      label,
      share,
      value,
      hint,
      d,
      props,
      members,
      color: item.color ?? colors[i % colors.length],
    }
  })
  return (
    <section className="donut" aria-label={title}>
      <strong>{title}</strong>
      {slices.length ? (
        <div className="donut-body">
          <div className="donut-ring">
            <svg viewBox="0 0 200 200" aria-label={title + '环形图'}>
              {slices.map(({ d, color, hint, props }, i) => (
                <path key={i} d={d} fill={color} {...props}>
                  <title>{hint}</title>
                </path>
              ))}
            </svg>
            <div className="donut-center">
              <b>{primary}</b>
              <span>{secondary}</span>
            </div>
          </div>
          <div className="donut-legend">
            {slices.map(
              ({ label, share, value, color, hint, props, members }, i) => (
                <Fragment key={i}>
                  <button
                    type="button"
                    {...props}
                    aria-expanded={members ? expanded : undefined}
                    title={hint}
                  >
                    <i style={{ background: color }} />
                    <span>
                      {label}
                      {members && (expanded ? ' ▴' : ' ▾')}
                    </span>
                    <b className="num">{percent(share)}</b>
                    <span className="num">{value}</span>
                  </button>
                  {expanded &&
                    members?.map((m, j) => (
                      <button
                        type="button"
                        className="donut-member"
                        key={j}
                        onClick={m.open}
                        title={
                          m.label + ' · ' + amount(m.amount, display).title
                        }
                      >
                        <i />
                        <span>{m.label}</span>
                        <b className="num">{percent(m.share)}</b>
                        <span className="num">
                          {amount(m.amount, display).text + display.金额单位}
                        </span>
                      </button>
                    ))}
                </Fragment>
              ),
            )}
          </div>
        </div>
      ) : (
        <p>{empty}</p>
      )}
      {note && <div className="chart-note">{note}</div>}
    </section>
  )
}
export function Ranking({
  rows,
  pct,
  points,
  open,
  title,
}: {
  rows: { label: string; v: number; series?: number; period?: string }[]
  points?: boolean
  pct?: boolean
  open: (i: number) => void
  title: string
}) {
  const max = scale(rows.map((x) => x.v)),
    signed = rows.some((x) => x.v < 0),
    zero = signed ? 595 : 285
  const height = Math.max(222, rows.length * 23 + 48)
  const step = (height - 48) / Math.max(1, rows.length)
  return (
    <div className="chart" style={{ overflowY: 'auto', maxHeight: '33vh' }}>
      <svg viewBox={'0 0 1080 ' + height} style={{ height }} aria-label={title}>
        <text x="16" y="18">
          {title}
        </text>
        <line
          x1={zero}
          x2={zero}
          y1="29"
          y2={height - 10}
          stroke="var(--muted)"
          className="zero"
        />
        {rows.map(({ label, v, series, period }, i) => {
          const w = (Math.abs(v) / max) * (signed ? 310 : 620)
          return (
            <g
              key={i}
              transform={'translate(0 ' + (32 + step * (i + 0.5)) + ')'}
              onClick={() => open(i)}
            >
              <title>
                {label} {period}
              </title>
              {period && (
                <circle cx="8" cy="0" r="4" fill={colors[series ?? 0]} />
              )}
              <text x="16" y="4">
                {period
                  ? label.slice(0, 10) + ' · ' + period
                  : label.slice(0, 19)}
              </text>
              <rect
                x={v < 0 ? zero - w : zero}
                y={-Math.min(10, step * 0.34)}
                width={w}
                height={Math.min(20, step * 0.68)}
                fill={
                  series != null
                    ? colors[series]
                    : v < 0
                      ? 'var(--danger)'
                      : 'var(--accent)'
                }
                rx="2"
              />
              <text
                className={v < 0 ? 'num neg' : 'num'}
                x="1060"
                y="4"
                textAnchor="end"
              >
                {pct ? percent(v) : number(v) + (points ? ' 个百分点' : '')}
              </text>
            </g>
          )
        })}
        {!rows.length && (
          <text x="425" y="108">
            暂无可排名数据
          </text>
        )}
      </svg>
    </div>
  )
}
export type Node = {
  state: '有效数值' | '无业务' | '缺依据' | '无法计算' | '不适用'
  name: string
  value: V
  id: number
  opening?: V
  closing?: V
  children: Node[]
  reason: string
}
export function Dupont({
  root,
  open,
}: {
  root: Node
  open: (n: Node) => void
}) {
  const [chosen, pick] = useState(0),
    p = useDisplay()
  function card(n: Node, id: number, x: number, y: number) {
    const leaf = id >= 4,
      w = leaf ? 168 : 226,
      h = 66
    const missing = n.state === '缺依据' && n.reason
    const v =
      n.value == null
        ? n.state === '不适用'
          ? '—'
          : n.state
        : leaf
          ? amount(n.value, p).text
          : id < 2
            ? percent(n.value)
            : number(n.value) + (id === 2 ? ' 次' : ' 倍')
    const select = () => {
      pick(id)
      open(n)
    }
    return (
      <g
        role="button"
        tabIndex={0}
        key={id}
        data-value={n.value ?? undefined}
        data-depth={leaf ? 2 : id ? 1 : 0}
        transform={'translate(' + x + ' ' + y + ')'}
        onClick={select}
        onKeyDown={(e) => {
          if (e.key === 'Enter') select()
        }}
      >
        <title>
          {n.reason || n.name} {v}
          {n.opening != null && ' · 期初 ' + number(n.opening)}
        </title>
        <rect
          x={-w / 2}
          width={w}
          height={h}
          stroke={id === chosen ? 'var(--accent)' : 'var(--edge)'}
          rx="6"
          fill={id === chosen ? 'var(--selected)' : 'var(--raised)'}
        />
        <text y="18">
          {n.name}
          {id ? '' : ' ROE'}
        </text>
        <text
          y="39"
          className={'num ' + ((n.value ?? 0) < 0 ? 'neg' : '')}
          fontWeight="bold"
        >
          {v}
        </text>
        {missing && (
          <text y="57" fontSize="12" fill="var(--muted)">
            {n.reason.length > 13 ? n.reason.slice(0, 12) + '…' : n.reason}
          </text>
        )}
        {!missing && n.closing != null && (
          <text y="57" className="num">
            期末 {amount(n.closing, p).text}
          </text>
        )}
      </g>
    )
  }
  return (
    <div className="chart">
      <svg viewBox="0 0 1152 282" aria-label="杜邦分解" textAnchor="middle">
        <path
          d="M192 100V87H960V100M576 87V100"
          stroke="var(--muted)"
          fill="none"
        />
        {card(root, 0, 576, 1)}
        <text x="576" y="82">
          =
        </text>
        {root.children.map((n, i) => {
          const x = 192 + 384 * i
          return (
            <Fragment key={i}>
              {card(n, 1 + i, x, 100)}
              {!!i && (
                <text x={x - 192} y="137">
                  ×
                </text>
              )}
              <path
                d={'M' + x + ' 166v19m-96 20v-20h192v20'}
                stroke="var(--muted)"
                fill="none"
              />
              {n.children.map((child, j) =>
                card(child, 4 + i * 2 + j, x - 96 + j * 192, 205),
              )}
              <text x={x} y="245">
                ÷
              </text>
            </Fragment>
          )
        })}
      </svg>
    </div>
  )
}
