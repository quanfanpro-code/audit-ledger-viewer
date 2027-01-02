import { 搜索下拉框 } from '../components/搜索下拉框'
import { useEffect, useState } from 'react'
import { call } from '../Import'
import type { Report } from '../Stage'
import { readAll, type Info } from '../Workspace'
import { displayDims } from './科目余额表'
import { Chart } from '../components/Charts'
import { Drawer } from '../components/Drawer'
import { Money, exportSheet } from '../components/报表归属'
import { withPeriods } from './财务报表'
import { useAccounts, percent, isChildCode } from '../format'
type Account = { code: string; name: string; aux: string }
type Monthly = {
  saveNotice?: string
  basis?: string
  trends?: Record<string, Record<string, string[]>>
  periods: number[]
  rows: (string | string[])[][]
}
type Row = { raw: string[]; values: string[]; auxKeys?: string[] }
const key = (a: Account) => JSON.stringify([a.code, a.aux])
const rawLabel = (a: Account) =>
  a.name + (a.aux ? ' · ' + displayDims(a.aux) : '')
const signed = (r: string[], i: number) =>
  r[i - 1] === '贷' && Number(r[i]) ? '-' + r[i] : r[i]
const prior = (p: number) => (p % 100 === 1 ? p - 89 : p - 1)
const rate = (s: string, t?: string) =>
  s && Number(t)
    ? percent((+s - Number(t)) / Math.abs(Number(t)))
    : t && +t === 0
      ? '上期为零'
      : '无法计算'
export const MonthlyView = withPeriods((p) => {
  const account = useAccounts()
  const label = (a: Account) =>
    rawLabel({ ...a, name: account.name(a.code, a.name) })
  const years = p.years,
    last = p.latest.year
  const [mode, time] = useState('single'),
    [year, choose] = useState(last),
    [month, change] = useState(12),
    [first, begin] = useState(years[0].year)
  const [runningBalance, roll] = useState(true)
  const [trend, switchView] = useState(false),
    [line, draw] = useState(false),
    [wide, pivot] = useState(false),
    [hidden, hide] = useState(false),
    [field, setField] = useState(3)
  const [accounts, set] = useState<Account[]>([]),
    [items, pick] = useState<Account[]>([]),
    [show, add] = useState(false),
    [search, find] = useState(''),
    [aux, dimension] = useState(false)
  const [error, warn] = useState(''),
    [message, msg] = useState(''),
    [result, load] = useState<{
      items: Account[]
      periods: number[]
      rows: Row[][]
    }>()
  const data = result?.items === items ? result : undefined
  const from = (mode === 'single' ? year : first) * 100 + 1,
    to = Math.min((mode === 'single' ? year : last) * 100 + 12, p.end)
  useEffect(() => {
    let live = true
    async function list() {
      const tabId = p.tabId + '-list'
      const q = await call<Info>('query', {
        tabId,
        q: { page: aux ? '辅助余额' : '余额', level: 99, full: true },
      })
      const rows = await readAll(tabId, q)
      const all = rows
        .map((r) => ({
          code: r[0],
          name: r[1],
          aux: aux ? (JSON.parse(r.rowId!)[1] as string) : '',
        }))
        .filter((a) => a.code && (!aux || a.aux))
      if (live) {
        set(all)
        if (!items.length && all.length)
          pick([all.find((a) => a.code === '6001') ?? all[0]])
      }
    }
    list().catch((e) => live && warn(String(e)))
    return () => {
      live = false
    }
  }, [aux, p.revision])
  useEffect(() => {
    if (!items.length) return
    let live = true
    load(undefined)
    warn('')
    async function run() {
      const keys = [...new Set(items.map((x) => x.aux))]
      const results = await Promise.all(
        keys.map((aux) =>
          call<Monthly>('months', {
            trend,
            reclass: trend ? p.override : undefined,
            runningBalance: !trend && runningBalance,
            from,
            to,
            mode: mode === 'same_month' ? mode : 'continuous',
            month,
            code: items
              .filter((x) => x.aux === aux)
              .map((x) => x.code)
              .join(','),
            aux,
            exactAux: !!aux,
          }),
        ),
      )
      const periods = results[0].periods,
        map = new Map(
          results.flatMap((x) =>
            x.rows.map(
              (r) =>
                [
                  r[0] + ' ' + JSON.stringify([r[1], r[12]]),
                  {
                    raw: r.slice(0, 13).map(String),
                    auxKeys: Array.isArray(r[13]) ? r[13] : undefined,
                  },
                ] as const,
            ),
          ),
        )
      if (!live) return
      msg(results.find((x) => x.saveNotice)?.saveNotice ?? '')
      const saved = results[0].trends
      // 新账套直接使用后端整数计算的结果，旧接口缺项才逐月回退。
      const missing = trend
        ? periods.filter(n => items.some(a => !saved?.[n]?.[a.code]))
        : []
      const fresh: [number, string, string[]][] = []
      const reports = new Map<number, Report>()
      if (missing.length)
        for (const n of new Set(
          missing.flatMap((n) => [n, n - 100, prior(n)]),
        )) {
          if (!live) return
          if (n >= p.start && n <= p.end)
            reports.set(
              n,
              await call<Report>('reports', {
                from: n,
                to: n,
                readOnly: true,
                reclass: p.override,
              }),
            )
        }
      function net(n: number, a: Account) {
        const report = reports.get(n)
        if (!report) return ['', '', '', '']
        const matches = (code: string) =>
          code === a.code || isChildCode(a.code, code)
        const missing = report.missingIncome.some(
          (key) => key.startsWith('科目:') && matches(key.slice(3)),
        )
        const unreliable =
          !report.coverage.ok ||
          missing ||
          Object.entries(report.reliability).some(
            ([code, state]) =>
              matches(code) &&
              (state.movement === '缺依据' ||
                state.closingTransfer === '缺依据'),
          )
        const vouchers = new Set(
          Object.entries(report.pendingVouchers ?? {}).flatMap(([code, ids]) =>
            matches(code) ? ids : [],
          ),
        )
        const entries = report.trace.filter((t) => matches(t[1]))
        if (!entries.length)
          return ['', '', '', vouchers.size ? String(vouchers.size) : '']
        const sum = (i: number) =>
          entries.reduce((s, t) => s + Math.round(+t[i] * 10000), 0) / 10000
        const value =
          entries.reduce((s, t) => {
            const rule = report.accounts[t[1]]
            return (
              s + Math.round((+t[4] - +t[5]) * 10000) * rule.side * rule.show
            )
          }, 0) / 10000
        return [
          unreliable ? '' : String(value),
          String(sum(5)),
          String(sum(6)),
          String(vouchers.size),
        ]
      }
      const rows = periods.map((n) =>
        items.map((a) => {
          const { raw, auxKeys } = map.get(n + ' ' + key(a)) ?? { raw: [] }
          if (!trend)
            return {
              raw,
              auxKeys,
              values: [signed(raw, 5), raw[6], raw[7], signed(raw, 10), raw[8]],
            }
          const hit = saved?.[n]?.[a.code]
          if (hit) return { raw, values: hit }
          const [v, removed, pending, count] = net(n, a)
          const values = [
            v,
            v ? rate(v, net(n - 100, a)[0]) : '无法计算',
            v ? rate(v, net(prior(n), a)[0]) : '无法计算',
            removed,
            pending,
            raw[6] ?? '',
            raw[7] ?? '',
            count,
          ]
          fresh.push([n, a.code, values])
          return { raw, values }
        }),
      )
      if (live && fresh.length && results[0].basis) {
        await call('saveTrends', {
          bookPath: p.bookPath,
          revision: p.revision,
          basis: results[0].basis,
          reclass: p.override,
          rows: fresh,
        }).catch(() => live && msg('本次趋势未保存，仍可查看。'))
      }
      if (live) load({ periods, rows, items })
    }
    run().catch((e) => live && warn(String(e)))
    return () => {
      live = false
    }
  }, [
    items,
    trend,
    runningBalance,
    from,
    to,
    mode,
    month,
    p.revision,
    p.override,
  ])
  const heads = trend
    ? [
        '经营发生',
        '同比',
        '环比',
        '排除结转',
        '待核结转',
        '原始借方',
        '原始贷方',
        '待核凭证数',
      ]
    : ['月初余额', '借方发生', '贷方发生', '月末余额', '净发生额']
  const fields = items.length === 1 ? heads.map((_, i) => i) : [field]
  const headers = items.flatMap((a) =>
    fields.map((i) => label(a) + ' · ' + heads[i]),
  )
  const matrix =
    data?.rows.map((row) =>
      row.flatMap((r) => fields.map((i) => r.values[i] ?? '')),
    ) ?? []
  const periods = data?.periods ?? []
  const pct = trend && (field === 1 || field === 2)
  function drill(i: number, j: number, column = field) {
    const n = periods[i],
      a = items[j]
    p.drill({
      from: n,
      to: n,
      code: a.code,
      exactCode: !!a.aux,
      aux: a.aux,
      auxKeys: data?.rows[i][j].auxKeys,
      auxPeriodKeys: data?.rows[i][j].auxKeys?.map((key) => [
        Math.floor(n / 100),
        key,
      ]),
      exactAux: !!a.aux,
      side: trend ? '' : column === 1 ? '借' : column === 2 ? '贷' : '',
    })
  }
  function output() {
    const headers = items.flatMap((a) =>
      fields.map((i) => rawLabel(a) + ' · ' + heads[i]),
    )
    const roles = trend
      ? ['amount', 'yoy', 'mom', 'amount', 'amount', 'dr', 'cr', 'amount']
      : ['opening', 'dr', 'cr', 'closing', 'net']
    const colMeta = wide
      ? [
          { role: 'item' },
          ...periods.map((period) => ({ role: 'amount', period })),
        ]
      : [
          { role: 'period' },
          ...items.flatMap((a) =>
            fields.map((i) => ({ role: roles[i], code: a.code, dims: a.aux })),
          ),
        ]
    exportSheet(p.tabId, {
      title: '月间',
      tableKind: 'monthly',
      headers: wide ? ['项目', ...periods.map(String)] : ['年月', ...headers],
      colMeta,
      rows: wide
        ? headers.map((h, j) => [h, ...matrix.map((r) => r[j])])
        : matrix.map((r, i) => [String(periods[i]), ...r]),
      note: trend
        ? '经营趋势 · 排除已确认结转'
        : runningBalance
          ? '按分录推算余额 · 借正贷负'
          : '原表时点余额与分录发生额 · 借正贷负',
    })
      .then(msg)
      .catch((e) => warn(String(e)))
  }
  function cell(i: number, j: number) {
    const v = matrix[i][j],
      a = Math.floor(j / fields.length)
    return (
      <td
        key={i + '-' + j}
        tabIndex={0}
        data-value={v}
        title={data?.rows[i][a].raw[11] || (!v ? '缺少可核实数据' : v)}
        className={'num ' + (v.startsWith('-') ? 'neg' : '')}
        onDoubleClick={() => drill(i, a, fields[j % fields.length])}
        onKeyDown={(e) => {
          if (e.key === 'Enter') drill(i, a, fields[j % fields.length])
        }}
      >
        {!v ? (
          '未提供'
        ) : v.includes('%') || isNaN(+v) ? (
          v
        ) : trend && fields[j % fields.length] === 7 ? (
          v
        ) : (
          <Money v={v} />
        )}
      </td>
    )
  }
  return (
    <section className={'stage monthly ' + (trend ? 'trend' : '')}>
      <div className="bar">
        {['原账月度账', '经营趋势'].map((s, i) => (
          <button
            key={s}
            aria-pressed={trend === !!i}
            disabled={!!i && items.some((a) => a.aux)}
            title={i ? '按科目排除已确认结转，辅助对象仅支持原账' : ''}
            onClick={() => {
              dimension(false)
              switchView(!!i)
              setField(i ? 0 : 3)
            }}
          >
            {s}
          </button>
        ))}
        {!trend && (
          <label>
            <input
              type="checkbox"
              checked={runningBalance}
              onChange={(e) => roll(e.target.checked)}
            />
            按分录推算余额
          </label>
        )}
        <搜索下拉框
          aria-label="时间模式"
          value={mode}
          onChange={(e) => time(e.target.value)}
        >
          <option value="single">单年逐月</option>
          <option value="continuous">多年连续</option>
          <option value="same_month">历年同月并排对比</option>
        </搜索下拉框>
        <搜索下拉框
          aria-label="年度"
          value={mode === 'single' ? year : first}
          onChange={(e) =>
            (mode === 'single' ? choose : begin)(+e.target.value)
          }
        >
          {years.map((x) => (
            <option key={x.year}>{x.year}</option>
          ))}
        </搜索下拉框>
        {mode !== 'single' && '至 ' + last}
        {mode === 'same_month' && (
          <搜索下拉框 value={month} onChange={(e) => change(+e.target.value)}>
            {Array.from({ length: 12 }, (_, i) => (
              <option key={i} value={i + 1}>
                {i + 1}月
              </option>
            ))}
          </搜索下拉框>
        )}
        <搜索下拉框
          aria-label="图表指标"
          value={field}
          onChange={(e) => setField(+e.target.value)}
        >
          {heads.map((h, i) => (
            <option key={i} value={i}>
              {h}
            </option>
          ))}
        </搜索下拉框>
        {['柱状图', '折线图'].map((s, i) => (
          <button
            key={s}
            aria-pressed={line === !!i}
            onClick={() => {
              draw(!!i)
              hide(false)
            }}
          >
            {s}
          </button>
        ))}
        <button onClick={() => hide(!hidden)}>
          {hidden ? '显示图表' : '仅看明细表'}
        </button>
        <button onClick={() => pivot(!wide)}>
          {wide ? '月份纵排' : '横排矩阵'}
        </button>
        <button disabled={!data} onClick={output}>
          导出 XLSX
        </button>
      </div>
      <div className="band">
        {items.map((a) => (
          <button
            key={key(a)}
            disabled={items.length === 1}
            onClick={() => pick(items.filter((x) => x !== a))}
          >
            {label(a)} ×
          </button>
        ))}
        <button
          aria-label="添加对比项目"
          onClick={() => {
            add(true)
            find('')
          }}
        >
          ＋ 添加对比项目
        </button>
        {trend
          ? '待核时保留原始发生，双击金额查看凭证'
          : runningBalance
            ? '发生额按分录统计，余额从期初滚算，借正贷负'
            : '余额取原表，发生额按分录统计'}
        {items.length > 5 ? ' · 图表仅前五项' : ''}
        {message}
      </div>
      {error && <div className="fault">{error}</div>}
      {show && (
        <Drawer title="添加对比项目" close={() => add(false)}>
          <div className="bar">
            <input
              placeholder="搜索科目或辅助"
              value={search}
              onChange={(e) => find(e.target.value)}
            />
            <label>
              <input
                type="checkbox"
                disabled={trend}
                checked={aux}
                onChange={() => {
                  set([])
                  dimension(!aux)
                }}
              />
              辅助对象
            </label>
          </div>
          {accounts
            .filter(
              (a) =>
                !items.some((x) => key(x) === key(a)) &&
                (a.code + label(a)).includes(search),
            )
            .map((a) => (
              <div key={key(a)} className="pair">
                <button
                  data-code={a.code}
                  onClick={() => {
                    pick([...items, a])
                    add(false)
                  }}
                >
                  {a.code} {label(a)}
                </button>
              </div>
            ))}
        </Drawer>
      )}
      {!data && !error && <p>正在取数…</p>}
      {data && !hidden && (
        <Chart
          labels={periods.map(String)}
          unit={pct ? '%' : trend && field === 7 ? '张' : '元'}
          series={items.slice(0, 5).map((a, j) => ({
            name: label(a),
            line,
            values: data.rows.map((row) => {
              const v = row[j].values[field]
              return !v || !Number.isFinite(parseFloat(v))
                ? null
                : parseFloat(v.replaceAll(',', '')) / (pct ? 100 : 1)
            }),
          }))}
          open={drill}
        />
      )}
      {data && (
        <div className="sheet">
          <table>
            <thead>
              <tr>
                <th>{wide ? '项目' : '年月'}</th>
                {(wide ? periods : headers).map((h, i) => (
                  <th key={i} className="num">
                    {h}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {wide
                ? headers.map((h, j) => (
                    <tr key={j}>
                      <td>{h}</td>
                      {periods.map((_, i) => cell(i, j))}
                    </tr>
                  ))
                : periods.map((n, i) => (
                    <tr key={n} data-period={n}>
                      <td className="num">{n}</td>
                      {headers.map((_, j) => cell(i, j))}
                    </tr>
                  ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  )
})
