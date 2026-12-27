import {
  type ComponentType,
  Fragment,
  useEffect,
  useRef,
  useState,
} from 'react'
import { Drawer } from '../components/Drawer'
import { Mapping, Money, useMapping, exportSheet } from '../components/报表归属'
import { call } from '../Import'
import { useDisplay } from '../偏好'
import { percent } from '../format'
import type { Report, Props } from '../Stage'
type Column = Report & {
  year: number
  presentationParts: unknown[]
  missingBalance: Record<string, string[]>
  inactiveItems: string[]
}
type Data = { columns: Column[]; balance: string[][]; income: string[][] }
function periodsOf(periods: string[]) {
  const months = periods
    .map((s) => s.replace(/[^0-9]/g, ''))
    .map((s) => +s.slice(0, 4) * 100 + Math.min(12, +s.slice(4) || 12))
    .filter((p) => p >= 190001)
  return [...new Set(months.map((m) => Math.floor(m / 100)))]
    .sort()
    .map((year) => {
      const a = months
        .filter((m) => Math.floor(m / 100) === year)
        .map((m) => m % 100)
      return { year, fromMonth: Math.min(...a), toMonth: Math.max(...a) }
    })
}
function NoPeriods() {
  return (
    <div className="stage">
      <div className="band" role="status">
        当前账套尚无期间数据，请先导入原账
      </div>
    </div>
  )
}

type Years = ReturnType<typeof periodsOf>
// 在挂载页面之前检查期间，避免空账套发起查询或初始化无效年度。
export function withPeriods(
  View: ComponentType<Props & { years: Years; latest: Years[number] }>,
) {
  return function PeriodView(p: Props) {
    const years = periodsOf(p.periods)
    const latest = years.at(-1)
    if (!latest) return <NoPeriods />
    return (
      <View
        {...p}
        years={years}
        latest={latest}
        key={years.map((x) => x.year).join(',')}
      />
    )
  }
}

// 多年接口按同一月份区间查询。残年独立查询，再按最新表样并入历史专属项目。
async function read(periods: Years, reclass?: boolean) {
  const groups = new Map<string, typeof periods>()
  for (const p of periods) {
    const key = p.fromMonth + '-' + p.toMonth
    groups.set(key, [...(groups.get(key) ?? []), p])
  }
  const parts = await Promise.all(
    [...groups.values()].map((ps) =>
      call<Data>('reportsMultiYear', {
        ...ps[0],
        years: ps.map((p) => p.year),
        reclass,
      }),
    ),
  )
  if (parts.length === 1) return parts[0]
  const columns = parts
    .flatMap((d) => d.columns)
    .sort((a, b) => a.year - b.year)
  function union(k: 'balance' | 'income') {
    const names: string[] = []
    for (const c of [...columns].reverse()) {
      let j = names.length
      for (const [name] of [...c[k]].reverse()) {
        const at = names.indexOf(name)
        if (at < 0) names.splice(j, 0, name)
        else j = at
      }
    }
    return names.map((n) => [
      n,
      ...columns.map((c) => c[k].find((r) => r[0] === n)?.at(-1) ?? ''),
    ])
  }
  return { columns, balance: union('balance'), income: union('income') }
}
const period = (c: Column, bs: boolean) =>
  c.year +
  '年' +
  (bs ? '' : (c.coverage.from % 100) + '–') +
  (c.coverage.to % 100) +
  '月' +
  (bs ? '末' : '') +
  (c.coverage.ok ? '' : ' · 缺月')
function reason(a: Column, b: Column, bs: boolean) {
  if (a.version !== b.version) return '跨制度不可比'
  if (
    a.year !== b.year + 1 ||
    a.coverage.to % 100 !== b.coverage.to % 100 ||
    (!bs && a.coverage.from % 100 !== b.coverage.from % 100)
  )
    return '期间不可比'
  return a.coverage.ok && b.coverage.ok ? '' : '缺月不可比'
}
function sheet(d: Data, bs: boolean) {
  const title = bs ? '资产负债表' : (d.columns.at(-1)?.title ?? '利润表')
  const headers = ['报表项目'],
    colMeta: object[] = [{ role: 'item' }],
    rows = d[bs ? 'balance' : 'income'].map((r) => [r[0]])
  let baseCol = 0
  d.columns.forEach((c, i) => {
    const currentCol = headers.length
    headers.push(period(c, bs) + ' · ' + c.version)
    const { year, settings, accounts, inputs, catalog } = c
    colMeta.push({
      role: 'amount',
      year,
      period: c.coverage.label,
      settings,
      accounts,
      inputs,
      catalog,
      presentationParts: c.presentationParts,
      coverage: c.coverage,
      missingBalance: c.missingBalance,
      missingIncome: c.missingIncome,
      inactiveItems: c.inactiveItems,
      warnings: c.warnings,
    })
    rows.forEach((r, j) => r.push(d[bs ? 'balance' : 'income'][j][i + 1] ?? ''))
    if (i) {
      const why = reason(c, d.columns[i - 1], bs)
      for (const formulaRole of ['delta', 'rate']) {
        headers.push(
          why || (formulaRole === 'delta' ? '同比变动额' : '同比变动率'),
        )
        colMeta.push({
          formulaRole,
          year,
          baseCol,
          currentCol,
          comparable: !why,
        })
        rows.forEach((r) => r.push(''))
      }
    }
    baseCol = currentCol
  })
  return {
    headers,
    rows,
    colMeta,
    title,
    note:
      '单位元 · ' +
      d.columns
        .map((c) => c.coverage.label + ' ' + c.warnings.join('、'))
        .join(' / '),
  }
}
function components(c: Column, n: string) {
  const formula = c.settings.forms[n]
  const rows = [...c.balance, ...c.income]
  const i = c.balance.findIndex((r) => r[0] === n)
  return rows.flatMap(([k, ...v], j) => {
    const r = c.catalog[k]
    const val = v.at(-1)
    if (!val || k === n) return []
    let sign = 0
    if (formula) sign = formula.includes('[' + k + ']') ? 1 : 0
    else if (n === '平衡差额')
      sign =
        k === '资产合计' ? 1 : ['负债合计', '权益合计'].includes(k) ? -1 : 0
    else if (n.endsWith('合计') && r && n.endsWith(r.kind + '合计')) {
      if (
        n === r.kind + '合计' ||
        (j < i && !c.balance.slice(j + 1, i).some((a) => a[0].endsWith('合计')))
      )
        sign = 1
    } else if (
      ['净利润', '营业利润', '利润总额', '本年净收益', '收支净额'].includes(
        n,
      ) &&
      r?.add
    ) {
      if (
        (n !== '净利润' && k === '所得税费用') ||
        (n === '营业利润' && k.startsWith('营业外'))
      )
        return []
      sign = r.add
    }
    return sign ? [{ k, val, sign }] : []
  })
}
export const Statements = withPeriods((p) => {
  const display = useDisplay(),
    bs = p.initialTab === '资产负债表',
    all = p.years,
    key = '报表年度:' + p.bookPath
  const [years, select] = useState(() => {
    const saved = all.filter((a) =>
      sessionStorage.getItem(key)?.split(',').includes(String(a.year)),
    )
    return (saved.length ? saved : all.slice(-3)).map((a) => a.year)
  })
  const [d, set] = useState<Data>(),
    [error, warn] = useState(''),
    [message, msg] = useState(''),
    [standard, toggle] = useState(false),
    [delta, diff] = useState(false),
    [rate, growth] = useState(false)
  const [selection, pick] = useState(''),
    [drawer, show] = useState<{ year: number; item: string }>(),
    [code, edit] = useState(''),
    [pending, list] = useState(false)
  const actions = useMapping(),
    root = useRef<HTMLDivElement>(null)
  useEffect(() => {
    let live = true
    warn('')
    set(undefined)
    sessionStorage.setItem(key, years.join(','))
    read(
      all.filter((x) => years.includes(x.year)),
      p.override,
    )
      .then((x) => live && set(x))
      .catch((e) => live && warn(String(e)))
    return () => {
      live = false
    }
  }, [years, p.override, p.revision])
  useEffect(() => {
    if (p.visible)
      root.current
        ?.querySelector('[aria-selected=true]')
        ?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }, [standard, d, p.visible])
  if (!d)
    return (
      <div className="stage">
        <div className={error ? 'fault' : 'band'}>{error || '正在取数…'}</div>
      </div>
    )
  const cols = d.columns,
    last = cols.at(-1),
    rows = bs ? d.balance : d.income
  if (!last) return <NoPeriods />
  const assetEnd = rows.findIndex((r) => r[0] === '资产合计') + 1
  const split =
    assetEnd > 0 &&
    standard &&
    bs &&
    cols.every((c) => !/银行|证券|保险|民非|农村/.test(c.version))
  const div = split ? assetEnd : rows.length
  const balances = cols.map((c) =>
    c.balance.find((r) => r[0] === '平衡差额')?.at(-1),
  )
  const status = balances.some((v) => v && +v !== 0)
    ? '存在差额'
    : balances.some((v) => !v) ||
        cols.some(
          (c) =>
            !c.coverage.ok || c.warnings.some((w) => w.includes('资料不完整')),
        )
      ? '资料不完整'
      : '已平衡'
  const c = cols.find((x) => x.year === drawer?.year) ?? last,
    n = drawer?.item ?? ''
  const formula = c.settings.forms[n],
    trace = c.trace.filter(
      (t) => t[0] === n || formula?.includes('[科目:' + t[1] + ']'),
    ),
    refs = components(c, n),
    check = c.checks.find((r) => r[0] === n)
  const moves = c.detail.filter(
    (m) =>
      m.point === c.coverage.to &&
      m.include &&
      (m.item === n ||
        m.source === n ||
        (n === '其他流动负债' && Number(m.tax))),
  )
  const total = [...c.balance, ...c.income].find((r) => r[0] === n)?.at(-1)
  const adjustment = c.settings.enabled
    ? moves.reduce(
        (a, m) =>
          a +
          (n === m.source
            ? -(+m.amount + Number(m.tax)) * m.dir * c.catalog[n].side
            : 0) +
          (n === m.item ? +m.amount : 0) +
          (n === '其他流动负债' ? Number(m.tax) : 0),
        0,
      )
    : 0
  const sum =
    adjustment +
    trace.reduce((a, r) => a + Number(r[3]), 0) +
    refs.reduce((a, r) => a + r.sign * Number(r.val), 0)
  function close() {
    show(undefined)
    edit('')
    list(false)
  }
  const output = (both: boolean) => {
    exportSheet(p.tabId, {
      tables: (both ? [true, false] : [bs]).map((k) => sheet(d, k)),
    })
      .then(msg)
      .catch((e) => warn(String(e)))
  }
  function cells(row?: string[], head?: string) {
    const item = row?.[0] ?? '',
      style = /^(资产合计|权益合计|净利润|本年净收益|净资产变动额)$/.test(item)
        ? 'total'
        : /合计$|利润$|利润总额|平衡差额/.test(item)
          ? 'sub'
          : ''
    return (
      <>
        {head ? (
          <th>{head}</th>
        ) : (
          <td className={style}>
            {!style && '　'}
            {item}
          </td>
        )}
        {cols.map((x, i) => {
          const y = x.year,
            a = row?.[i + 1],
            b = row?.[i],
            id = item + '-' + y
          const missing =
            !a &&
            (bs
              ? x.missingBalance?.[x.coverage.to]
              : x.missingIncome
            )?.includes(item)
          const why = !i ? '' : reason(x, cols[i - 1], bs)
          const open = () => {
            if (item) {
              pick(id)
              show({ year: y, item })
            }
          }
          return (
            <Fragment key={y}>
              {head ? (
                <th
                  className="num"
                  title={[
                    x.version,
                    x.coverage.label,
                    x.settings.enabled ? '重分类' : '原账',
                    ...x.warnings,
                  ].join('\n')}
                >
                  {period(x, bs)}
                </th>
              ) : (
                <td
                  className={'num ' + style}
                  tabIndex={0}
                  data-year={y}
                  data-version={x.version}
                  data-from={x.coverage.from}
                  data-to={x.coverage.to}
                  data-value={a}
                  title={
                    missing
                      ? [
                          bs
                            ? '余额、映射或重分类依据不完整'
                            : '发生额或结转依据不完整',
                          ...x.warnings,
                        ].join('\n')
                      : bs
                        ? '期初 ' +
                          (x.balance.find((v) => v[0] === item)?.[1] ||
                            '未提供') +
                          ' 元'
                        : undefined
                  }
                  data-item={item}
                  aria-selected={selection === id}
                  onClick={() => pick(id)}
                  onDoubleClick={open}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') open()
                  }}
                >
                  {item &&
                    (missing ? (
                      <span className="bad">缺依据</span>
                    ) : (
                      <Money v={a} />
                    ))}
                </td>
              )}
              {i > 0 &&
                [delta, rate].map(
                  (on, j) =>
                    on &&
                    (head ? (
                      <th key={j} className="num">
                        {j ? '同比变动率' : '变动额'}
                      </th>
                    ) : (
                      <td key={j} className="num" onDoubleClick={open}>
                        {item &&
                          (why ||
                            (!a || !b ? (
                              '无法计算'
                            ) : !j ? (
                              <Money v={+a - +b} />
                            ) : !+b ? (
                              '上期为零'
                            ) : +a > 0 && +b < 0 ? (
                              '扭亏为盈'
                            ) : +a < 0 && +b > 0 ? (
                              '由盈转亏'
                            ) : (
                              percent((+a - +b) / Math.abs(+b))
                            )))}
                      </td>
                    )),
                )}
            </Fragment>
          )
        })}
      </>
    )
  }
  return (
    <div ref={root} className="stage statements">
      <div className="bar">
        {bs && (
          <>
            {['多期比较', '标准报表'].map((s, i) => (
              <button
                key={s}
                aria-pressed={standard === !!i}
                onClick={() => toggle(!!i)}
              >
                {s}
              </button>
            ))}
          </>
        )}
        {all.map(({ year: y }) => (
          <label key={y}>
            <input
              type="checkbox"
              checked={years.includes(y)}
              disabled={years.length === 1 && years[0] === y}
              onChange={() =>
                select(
                  years.includes(y)
                    ? years.filter((k) => k !== y)
                    : [...years, y].sort(),
                )
              }
            />
            {y}
          </label>
        ))}
        {all.length > 3 && (
          <button
            onClick={() =>
              select(
                (years.length === all.length ? all.slice(-3) : all).map(
                  (x) => x.year,
                ),
              )
            }
          >
            {years.length === all.length ? '最近三年' : '全部年度'}
          </button>
        )}
        <label>
          <input
            type="checkbox"
            checked={delta}
            onChange={() => diff(!delta)}
          />
          变动额
        </label>
        <label>
          <input
            type="checkbox"
            checked={rate}
            onChange={() => growth(!rate)}
          />
          变动率
        </label>
        <div className="spacer" />
        <button onClick={() => output(false)}>导出单表</button>
        <button onClick={() => output(true)}>两表合并导出</button>
      </div>
      <div className="band">
        <b>{last.version}</b> · {period(last, bs)} · {display.金额单位} ·{' '}
        <label title="临时对照，不修改保存的规则">
          <input
            type="checkbox"
            checked={cols.every((x) => x.settings.enabled)}
            onChange={(e) => p.adjust(e.target.checked)}
          />
          重分类
          {cols.some((x) => x.settings.enabled !== last.settings.enabled) &&
            '（分年）'}
        </label>
        <b
          className={status === '已平衡' ? 'ok' : 'bad'}
          title="资产 = 负债 + 权益"
        >
          ● {status}
        </b>
        <button
          onClick={() => {
            list(true)
            show({ year: last.year, item: '' })
          }}
        >
          待映射 {cols.reduce((a, x) => a + x.pending.length, 0)} 项
        </button>
        <button onClick={() => p.openPage('科目映射')}>映射与规则</button>
        {actions.button}
        {cols.some((c) =>
          c.warnings.some((w) => w.includes('无余额表按期初为0推算')),
        ) && (
          <span title={cols.flatMap((x) => x.warnings).join('\n')}>
            含推算余额 · {last.settings.enabled ? '已' : '未'}重分类
          </span>
        )}
        <span title={cols.flatMap((x) => x.warnings).join('\n')}>
          {cols.some((x) => x.coverage.label.includes('调整期'))
            ? '含调整期 · '
            : ''}
          取数提示 {cols.flatMap((x) => x.warnings).length} 条
        </span>
        {message}
      </div>
      {error && <div className="fault">{error}</div>}
      <div className="sheet">
        <table>
          <thead>
            <tr>
              {cells(undefined, split ? '资产项目' : '报表项目')}
              {split && cells(undefined, '负债及所有者权益')}
            </tr>
          </thead>
          <tbody>
            {Array.from(
              { length: Math.max(div, rows.length - div) },
              (_, i) => (
                <tr key={i}>
                  {cells(i < div ? rows[i] : undefined)}
                  {split && cells(rows[i + div])}
                </tr>
              ),
            )}
          </tbody>
        </table>
      </div>
      {drawer && (
        <Drawer
          title={pending ? '待映射科目' : n + ' · ' + period(c, bs)}
          close={close}
        >
          {code ? (
            <>
              <button onClick={() => edit('')}>返回取数构成</button>
              <Mapping r={c} codes={[code]} actions={actions} done={close} />
            </>
          ) : pending ? (
            <>
              {cols.map((x) => (
                <Fragment key={x.year}>
                  <h3>
                    {x.year} 年 · {x.pending.length} 项
                  </h3>
                  {x.pending.map((a) => (
                    <div className="pair" key={a.code}>
                      <span>
                        {a.code} {a.name}　期末 <Money v={a.closing} />
                        　借 <Money v={a.dr} />
                        　贷 <Money v={a.cr} />
                      </span>
                      <button
                        onClick={() => {
                          show({ year: x.year, item: '' })
                          edit(a.code)
                        }}
                      >
                        改归属
                      </button>
                    </div>
                  ))}
                </Fragment>
              ))}
            </>
          ) : (
            <>
              <div className="band">
                {c.settings.enabled ? '已重分类' : '原账'} · {display.金额单位}{' '}
                · {c.settings.forms[n] || '取数构成'}
              </div>
              <div className="pair">
                报表金额
                <Money v={total} />
              </div>
              {refs.map((r) => (
                <div className="pair" key={r.k}>
                  <button onClick={() => show({ ...drawer, item: r.k })}>
                    {formula ? '引用 ' : r.sign === -1 ? '减 ' : '加 '}
                    {r.k}
                  </button>
                  <Money v={r.val} />
                </div>
              ))}
              {trace.map((r, i) => (
                <details key={i}>
                  <summary>
                    {r[1]} {r[2]} ·{' '}
                    {c.accounts[r[1]]?.side === -1 ? '贷' : '借'}
                    <Money v={r[3]} />
                  </summary>
                  {[
                    '原账借减贷',
                    '已排除结转',
                    '待核结转',
                    '期末借减贷',
                    '最终取数',
                  ].map((k, j) => (
                    <div key={k} className="pair">
                      {k}
                      <Money v={r[[4, 5, 6, 7, 3][j]]} />
                    </div>
                  ))}
                  <div className="bar">
                    <button
                      className="primary"
                      onClick={() => {
                        close()
                        p.drill({
                          code: r[1],
                          from: c.coverage.from,
                          to: c.coverage.to,
                        })
                      }}
                    >
                      查明细
                    </button>
                    <button onClick={() => edit(r[1])}>改归属</button>
                    <button
                      onClick={() => {
                        close()
                        p.openPage('损益结转核对', {
                          from: c.coverage.from,
                          to: c.coverage.to,
                          code: r[1],
                        })
                      }}
                    >
                      核对结转
                    </button>
                  </div>
                </details>
              ))}
              {moves.map((m, i) => (
                <div className="pair" key={i}>
                  {m.object} · {m.source} → {m.item}
                  <Money v={m.amount} />
                  增值税 <Money v={m.tax} />
                </div>
              ))}
              {adjustment !== 0 && (
                <div className="pair">
                  已计入重分类净额
                  <Money v={adjustment} />
                </div>
              )}
              {formula ? (
                <div className="pair">
                  按公式计算
                  <Money v={total} />
                </div>
              ) : check ? (
                [
                  '期初',
                  '当期成果',
                  '直接变动',
                  '推算期末',
                  '账面期末',
                  '差额',
                ].map((k, i) => (
                  <div key={k} className="pair">
                    {k}
                    <Money v={check[i + 1]} />
                  </div>
                ))
              ) : (
                <div className="pair">
                  构成合计 <Money v={sum} />
                  {total && Math.abs(sum - +total) < 0.00005
                    ? '核对相符'
                    : '请核对取数与调整'}
                </div>
              )}
            </>
          )}
        </Drawer>
      )}
    </div>
  )
})
