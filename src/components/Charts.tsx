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
const colors = ['var(--accent)', '#229987', '#ce8930', '#926ac1', '#5295ab']
function scale(values: V[]) {
  const max =
    values.reduce<number>((a, x) => Math.max(a, Math.abs(x ?? 0)), 0) || 1
  const step = 10 ** Math.floor(Math.log10(max))
  return Math.ceil(max / step) * step
}
export function Chart({
  labels,
  series,
  open,
  unit = '元',
}: {
  labels: string[]
  series: Series[]
  open: (i: number, j: number) => void
  unit?: string
}) {
  const max = (right: boolean) =>
    scale(series.filter((s) => !!s.right === right).flatMap((s) => s.values))
  const left = max(false),
    right = max(true),
    dual = series.some((s) => s.right),
    width = dual ? 850 : 925
  const positive = series.some((s) => s.values.some((v) => (v ?? 0) > 0))
  const negative = series.some((s) => s.values.some((v) => (v ?? 0) < 0))
  const zero = !negative ? 188 : !positive ? 34 : 111
  const span = positive && negative ? 77 : 154
  const ticks =
    positive && negative
      ? [-1, -0.5, 0, 0.5, 1]
      : [0, 0.25, 0.5, 0.75, 1].map((v) => (negative ? -v : v))
  const step = width / Math.max(1, labels.length),
    x = (i: number) => 125 + step * (i + 0.5),
    y = (v: number, s: Series) => zero - (v / (s.right ? right : left)) * span
  const bars = series.filter((s) => !s.line),
    w = Math.min(48, (step * 0.75) / Math.max(1, bars.length))
  const fmt = (v: number, u: string) =>
    u === '%' ? percent(v) : number(v) + (u === '元' ? '' : u)
  return (
    <div className="chart">
      <svg
        viewBox="0 0 1080 222"
        aria-label={series.map((s) => s.name).join('、') || '暂无可用数据'}
      >
        {ticks.map((t) => (
          <g key={t} transform={'translate(0 ' + (zero - t * span) + ')'}>
            <line
              x1="125"
              x2={125 + width}
              stroke={t ? 'var(--line)' : 'var(--muted)'}
              className={t ? '' : 'zero'}
            />
            <text className="num" textAnchor="end" x="117" y="4">
              {t ? fmt(t * left, unit) : '0'}
            </text>
            {dual && (
              <text className="num" x="984" y="4">
                {percent(t * right)}
              </text>
            )}
          </g>
        ))}
        {labels.map(
          (s, i) =>
            i % Math.ceil(labels.length / 12) === 0 && (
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
          const color = colors[j % colors.length]
          return (
            <g data-series={j} key={j} fill={color}>
              <circle cx={134 + j * 180} cy="12" r="4" />
              <text x={143 + j * 180} y="16">
                {s.name.slice(0, 15)}
                {s.right ? '（右轴）' : ''}
              </text>
              {s.values.map((n, i) => {
                if (n == null) return null
                const prev = s.values[i - 1],
                  cy = y(n, s),
                  cx = x(i)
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
                          fill={s.hits?.[i] ? 'var(--danger)' : color}
                        />
                      </>
                    ) : (
                      <rect
                        x={cx + w * (bars.indexOf(s) - bars.length / 2)}
                        y={Math.min(zero, cy)}
                        width={w * 0.91}
                        height={Math.max(0.8, Math.abs(zero - cy))}
                        rx="2"
                      />
                    )}
                  </g>
                )
              })}
            </g>
          )
        })}
        {!series.some((s) => s.values.some((v) => v != null)) && (
          <text x="540" y="89" textAnchor="middle">
            当前期间未提供可用数据
          </text>
        )}
      </svg>
    </div>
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
