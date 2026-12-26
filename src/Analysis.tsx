import { useState } from 'react'
import { money, type Summary } from './ledger'

type Props = { data: Summary; drill: (prefix: string, month?: number) => void }

export function Balance({ data, drill }: Props) {
  const [open, setOpen] = useState<string[]>(['0102', '010201'])
  const nodes = new Map<
    string,
    { name: string; dr: number; cr: number; level: number }
  >()
  for (const [code, label, dr, cr] of data.accounts) {
    label.split(' / ').forEach((name, level) => {
      const key = code.slice(0, 4 + 2 * level)
      const n = nodes.get(key) ?? { name, dr: 0, cr: 0, level }
      n.dr += dr
      n.cr += cr
      nodes.set(key, n)
    })
  }
  return (
    <>
      <div className="tools">
        <strong>科目余额表</strong>
        {[1, 2, 3].map((l) => (
          <button
            key={l}
            onClick={() =>
              setOpen([...nodes.keys()].filter((k) => k.length < 2 + 2 * l))
            }
          >
            {['回到一级', '展开至二级', '全部展开'][l - 1]}
          </button>
        ))}
        <small>期初为零 · 双击任意行联查分录</small>
      </div>
      <div className="scroll">
        <table>
          <thead>
            <tr>
              {[
                '科目名称',
                '科目编码',
                '借方发生额',
                '贷方发生额',
                '期末方向',
                '期末余额',
              ].map((h) => (
                <th key={h}>{h}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {[...nodes].map(([code, { name, dr, cr, level }]) => {
              if (
                level &&
                (!open.includes(code.slice(0, 4)) ||
                  (level === 2 && !open.includes(code.slice(0, 6))))
              )
                return null
              const expanded = open.includes(code)
              return (
                <tr
                  key={code}
                  data-code={code}
                  onDoubleClick={() => drill(code)}
                >
                  <td
                    style={{
                      paddingLeft: 12 + level * 25,
                      fontWeight: level ? 400 : 600,
                    }}
                  >
                    {level < 2 ? (
                      <button
                        aria-label={name}
                        aria-expanded={expanded}
                        onDoubleClick={(e) => e.stopPropagation()}
                        onClick={() =>
                          setOpen(
                            expanded
                              ? open.filter((k) => k !== code)
                              : [...open, code],
                          )
                        }
                      >
                        {expanded ? '−' : '+'}
                      </button>
                    ) : (
                      <b className="indent" />
                    )}
                    {name}
                  </td>
                  <td>{code}</td>
                  <td>{money(dr)}</td>
                  <td>{money(cr)}</td>
                  <td>{dr === cr ? '平' : dr > cr ? '借' : '贷'}</td>
                  <td>{money(Math.abs(dr - cr))}</td>
                </tr>
              )
            })}
          </tbody>
        </table>
      </div>
    </>
  )
}

export function Trend({
  data,
  drill,
  from,
  to,
}: Props & { from: number; to: number }) {
  const [line, setLine] = useState(true)
  const [month, setMonth] = useState(from)
  const amounts = data.income.slice(from - 1, to)
  const max = Math.max(...amounts, 1)
  const x = (i: number) => 70 + ((i + 0.5) * 850) / amounts.length
  const y = (v: number) => 296 - (v / max) * 240
  const m = Math.min(to, Math.max(from, month))
  return (
    <>
      <div className="tools">
        <strong>主营业务收入趋势</strong>
        {['折线图', '柱状图'].map((s, i) => (
          <button
            className={line === (i === 0) ? 'active' : ''}
            key={s}
            onClick={() => setLine(!i)}
          >
            {s}
          </button>
        ))}
        <small>单位为万元，点击月份查看金额</small>
      </div>
      <div className="scroll">
        <svg className="chart" viewBox="0 0 960 350" aria-label="月度收入">
          {[0, 1, 2, 3, 4].map((i) => (
            <g key={i}>
              <line
                x1="70"
                x2="920"
                y1={296 - i * 60}
                y2={296 - i * 60}
                stroke="var(--line, #e4eaf3)"
              />
              <text x="60" y={301 - i * 60} textAnchor="end">
                {((max * i) / 4000000).toFixed(1)}
              </text>
            </g>
          ))}
          {line && (
            <polyline
              points={amounts.map((v, i) => [x(i), y(v)].join(',')).join(' ')}
              stroke="var(--series-blue, #2468dd)"
              strokeWidth="3"
              fill="none"
            />
          )}
          {amounts.map((v, i) => (
            <g
              key={i}
              onClick={() => setMonth(i + from)}
              className="point"
              fill={
                i + from === m
                  ? 'var(--series-green, #089889)'
                  : 'var(--series-blue, #2468dd)'
              }
            >
              <rect
                x={x(i) - 30}
                width="60"
                y="42"
                height="290"
                fill="transparent"
              />
              {line ? (
                <circle cx={x(i)} cy={y(v)} r={m === i + from ? 8 : 5} />
              ) : (
                <rect
                  x={x(i) - 19}
                  width="38"
                  y={y(v)}
                  height={296 - y(v)}
                  rx="3"
                />
              )}
              <text x={x(i)} y={324} textAnchor="middle">
                {i + from}月
              </text>
              <title>{money(v)} 元</title>
            </g>
          ))}
        </svg>
        <div className="detail">
          {m} 月主营业务收入 <strong>{money(data.income[m - 1])} 元</strong>
          <button className="primary" onClick={() => drill('6001', m)}>
            联查收入分录
          </button>
        </div>
      </div>
    </>
  )
}

export function Dupont({ data, drill }: Props) {
  const [index, setIndex] = useState(0)
  const total = (prefix: string) =>
    data.accounts
      .filter((a) => a[0].startsWith(prefix))
      .reduce((s, a) => s + a[2] - a[3], 0)
  const income = -total('6001'),
    expense = total('6602'),
    profit = income - expense
  // 模拟账套只有收入和费用，无期初和负债，平均资产和平均权益均取期末的一半。
  const assets = (total('0102') + total('1122')) / 2,
    equity = profit / 2
  const ratio = (a: number, b: number, percent = false) =>
    b ? ((a / b) * (percent ? 100 : 1)).toFixed(2) + (percent ? '%' : '') : '—'
  const nodes = [
    ['净资产收益率', ratio(profit, equity, true), '净利润 ÷ 平均净资产', ''],
    ['销售净利率', ratio(profit, income, true), '净利润 ÷ 主营业务收入', '6'],
    [
      '总资产周转率',
      ratio(income, assets) + ' 次',
      '主营业务收入 ÷ 平均资产',
      '',
    ],
    ['权益乘数', ratio(assets, equity), '平均资产 ÷ 平均净资产', ''],
    ['净利润', money(profit), '主营业务收入 − 管理费用', '6'],
    ['主营业务收入', money(income), '收入科目贷方发生额', '6001'],
    ['平均资产', money(assets), '银行存款和应收账款的期初期末均值', ''],
    ['平均净资产', money(equity), '净资产期初期末均值', '6'],
  ]
  const selected = nodes[index]
  return (
    <>
      <div className="tools">
        <strong>杜邦分析</strong>
        <small>
          模拟账套无负债，期初为零，收益率未年化。点击指标查阅取数。
        </small>
      </div>
      <div className="scroll">
        <div className="tree">
          <svg viewBox="0 0 1000 300" preserveAspectRatio="none">
            <path
              d="M500 53V93H166V132M500 93V132M500 93H834V132M166 163V205H125V244M166 205H375V244M500 163V205H375M500 205H625V244M834 163V205H625M834 205H875V244"
              fill="none"
              stroke="var(--connector, #9cb5dc)"
              strokeWidth="2"
            />
          </svg>
          {nodes.map(([name, value], i) => (
            <button
              key={name}
              style={{
                left: [50, 16.6, 50, 83.4, 12.5, 37.5, 62.5, 87.5][i] + '%',
                top: i === 0 ? 8 : i < 4 ? 113 : 225,
              }}
              className={i === index ? 'chosen' : ''}
              onClick={() => setIndex(i)}
            >
              {name}
              <strong>{value}</strong>
            </button>
          ))}
        </div>
        <div className="detail">
          <strong>{selected[0]}</strong>
          {selected[2]}
          <button className="primary" onClick={() => drill(selected[3])}>
            联查分录
          </button>
        </div>
        <table>
          <thead>
            <tr>
              <th>相关科目</th>
              <th>科目编码</th>
              <th>借方发生额</th>
              <th>贷方发生额</th>
            </tr>
          </thead>
          <tbody>
            {data.accounts
              .filter((a) => a[0].startsWith(selected[3]))
              .map(([c, n, d, k]) => (
                <tr key={c} onDoubleClick={() => drill(c)}>
                  <td>{n}</td>
                  <td>{c}</td>
                  <td>{money(d)}</td>
                  <td>{money(k)}</td>
                </tr>
              ))}
          </tbody>
        </table>
      </div>
    </>
  )
}
