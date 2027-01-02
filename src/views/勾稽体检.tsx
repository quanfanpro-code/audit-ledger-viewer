import { 搜索下拉框 } from '../components/搜索下拉框'
import { useEffect, useMemo, useRef, useState } from 'react'
import type { Props } from '../Stage'
import {
  useAccounts,
  auditAmount,
  checkText,
  countText,
  periodText,
  voucherText,
} from '../format'
import { call } from '../Import'
import { exportSheet } from '../components/报表归属'
import './勾稽体检.css'
type Source = {
  label?: string
  file?: string
  sheet?: string
  line?: number
  src?: number
}
type Evidence = string[] & Issue
type Issue = {
  groupKey: string
  fingerprint: string
  acked: boolean
  ackNote: string
  ackAt: string
  ackStatus: string
  history?: { at: string; action: string; note?: string }[]
  original?: Original
  object?: string | number
  checked?: string[]
  change?: string
  bookOpening?: string
  refOpening?: string
  bookAmount?: string
  refAmount?: string
  bookDr?: string
  bookCr?: string
  refDr?: string
  refCr?: string
  from?: number
  to?: number
  rawPeriod?: string
  status?: string
  issueId?: string | number
  rowCount?: number
  proof?: boolean[]
  parent?: string
  memberCount?: number
  prior?: string
  current?: string
  priorRaw?: string
  currentRaw?: string
  possibleRecode?: string
  delta?: string
  cover?: number
  included?: string[]
  adjustments?: string[]
  bookSource?: Source
  refSource?: Source
  bookSources?: Source[]
  refSources?: Source[]
}
function sources(first?: Source, all?: Source[]) {
  return (
    (all?.length ? all : first?.file ? [first] : [])
      .map((x) =>
        [
          x.file,
          x.sheet,
          x.src === first?.src && first?.line
            ? '第 ' + countText(first.line) + ' 行'
            : '',
        ]
          .filter(Boolean)
          .join(' '),
      )
      .filter(Boolean)
      .join('、') || '未提供'
  )
}
const states = ['有差异', '待核实', '未执行', '不适用', '已相符', '说明']
type Group = {
  item: string
  status: string
  pending: number
  acked: number
  count: number
  rowCount: number
}
type Original = {
  id: number
  file: string
  sheet: string
  period: string
  dates: number[]
  states: number[]
  skipped: number[]
  warning: string
}
type Overview = {
  sources?: Original[]
  retryMessage?: string
  revision: number
  groups: Group[]
  coverage: string[][]
  pending: number
  acked: number
}
const guidance: Record<string, string> = {
  疑似重复: '同一凭证有相同分录。查原凭证，确认是多笔同额业务还是重复记账。',
  跨年衔接: '对比上年期末和本年期初，先查年末调整和年初重分类。',
  辅助跨年衔接: '逐户核对上年期末与本年期初，关注客商更名、换码或调账。',
  账表发生核对: '按同一科目分别核对借方和贷方，核对两侧期间和调整期范围。',
  辅助余额同维度多行:
    '同一张表内相同维度的辅助余额保留原行，可对照各行金额及科目合计。',
  辅助余额核对: '按科目汇总分户的期初、借方、贷方和期末，逐项与总账核对。',
  科目余额变动: '用期初加借方、减贷方，与原表期末逐项核对。',
  凭证借贷: '打开凭证检查借贷金额，核实是否漏了分录。',
  序时账全表: '全表借贷合计不一致，请查借贷不平的凭证和缺失金额。',
  调整期覆盖: '核实余额表是否已包含年末调整，避免重复计算。',
  辅助待核: '辅助信息未能拆开，请对照原表确认对象和类别。',
  辅助关联: '辅助明细未能唯一对应主账，请核对凭证、科目和金额。',
  辅助冲突: '主账和辅助明细的对象不同，请对照原凭证核实。',
  辅助分配: '分配给各对象的金额与主账不一致，请逐笔核对。',
  挂起: '原有勾选无法自动对应，可在已勾选清单中重新关联。',
}
const pageSize = 100
type IssuePage = {
  revision: number
  rows: (Issue & { cells: string[] })[]
  hasMore: boolean
}
type MemberPage = {
  revision: number
  issueId: number
  members: [
    number,
    number | null,
    number | null,
    string,
    string | null,
    string | null,
    string | null,
    string | null,
    (string | null)?,
    (string | null)?,
  ][]
  nextAfterId: number
  hasMore: boolean
}
const expired = '账套已更新，请刷新体检后重新展开'
function Members({
  grouped,
  issueId,
  revision,
  source,
  refresh,
}: {
  grouped: boolean
  issueId: number
  revision: number
  source: Props['source']
  refresh: () => void
}) {
  const [pages, move] = useState([0])
  const [data, set] = useState<MemberPage>()
  const [error, warn] = useState('')
  useEffect(() => {
    let live = true
    set(undefined)
    warn('')
    call<MemberPage>('auditMembers', {
      issueId,
      revision,
      afterId: pages.at(-1),
      limit: pageSize,
    })
      .then((v) => {
        if (!live) return
        if (v.revision !== revision || v.issueId !== issueId) refresh()
        else set(v)
      })
      .catch((e) => {
        if (!live) return
        if (String(e).includes('账套已更新')) refresh()
        else warn(String(e))
      })
    return () => {
      live = false
    }
  }, [issueId, revision, pages])
  if (!data) return <div>{error || '正在读取原行…'}</div>
  return (
    <>
      <div className="audit-flex">
        <button
          disabled={pages.length === 1}
          onClick={() => move(pages.slice(0, -1))}
        >
          {grouped ? '上页原行' : '上页分录'}
        </button>
        第 {countText(pages.length)} 页
        <button
          disabled={!data.hasMore}
          onClick={() => move([...pages, data.nextAfterId])}
        >
          {grouped ? '下页原行' : '下页分录'}
        </button>
      </div>
      <div style={{ overflow: 'auto', maxHeight: '32vh' }}>
        {data.members.map(
          ([id, src, line, raw, voucher, memo, dr, cr, opening, closing]) => (
            <div key={id}>
              {voucher ? voucherText(voucher) : periodText(raw)}　
              {grouped
                ? '期初 ' + auditAmount(opening)
                : '分录 ' + countText(id)}
              　{memo}　{dr != null && '借 ' + auditAmount(dr) + '　'}
              {cr != null && '贷 ' + auditAmount(cr) + '　'}
              {grouped && '期末 ' + auditAmount(closing) + '　'}
              {src != null && line != null && (
                <button onClick={() => source(String(src), String(line))}>
                  来源 {src} 第 {countText(line)} 行
                </button>
              )}
            </div>
          ),
        )}
      </div>
    </>
  )
}
const tabs = ['待复核', '资料说明', '已处理', '已相符', '全部'] as const
type Tab = (typeof tabs)[number]
type Result = { key: string; tab: Tab; rows: Evidence[] }
type Selection = { items: Evidence[]; undo: boolean; scope: string }

function statusTab(status?: string): Tab {
  if (status === '已相符') return '已相符'
  return status === '有差异' || status === '待核实' ? '待复核' : '资料说明'
}
function originalEvidence(x: Original): Evidence {
  const fact = [
    x.warning,
    x.dates.length && '日期与期间不同 ' + countText(x.dates.length) + ' 行',
    x.states.length && '凭证状态不一致 ' + countText(x.states.length) + ' 行',
    x.skipped.length && '未解析 ' + countText(x.skipped.length) + ' 行',
  ]
    .filter(Boolean)
    .join('，')
  return Object.assign(
    [
      x.period || '期间未注明',
      '导入资料',
      fact || '已保留原表',
      '',
      '',
      String(x.id),
      '',
      x.file,
      x.sheet,
    ],
    {
      groupKey: '原表:' + x.id,
      fingerprint: '',
      acked: false,
      ackNote: '',
      ackAt: '',
      ackStatus: '—',
      status: '说明',
      original: x,
    },
  )
}
function dateLabel(r: Evidence) {
  const raw = r.rawPeriod || r[0] || ''
  if (
    r[1] === '累计覆盖' &&
    r.status === '说明' &&
    r[2].includes('未注明截止月')
  )
    return '截止月未注明'
  if (raw === '0' || raw === '期间未注明') return '期间未注明'
  if (/^\d{4}$/.test(raw)) return raw + ' 年'
  return r.from && r.to && r.from !== r.to
    ? periodText(String(r.from)) + ' 至 ' + periodText(String(r.to))
    : periodText(raw)
}
function comparable(r: Evidence) {
  return r.status === '有差异' || r.status === '已相符'
}
function title(r: Evidence, account: ReturnType<typeof useAccounts>) {
  const name = account.label(
    r[3],
    r[1] === '跨年衔接' ? r.current || r.prior || undefined : undefined,
  )
  return [voucherText(r[4]), name].filter(Boolean).join('　') || r[8] || r[1]
}
function tag(r: Evidence) {
  return r.acked
    ? '已核实'
    : r.status === '有差异'
      ? '有差额'
      : r.status || r.ackStatus
}
function origin(r: Evidence) {
  return (
    [
      ...new Set(
        [
          sources(r.bookSource, r.bookSources),
          sources(r.refSource, r.refSources),
        ].filter((s) => s !== '未提供'),
      ),
    ].join(' / ') || r.slice(7, 9).join(' ')
  )
}

// 核实按组，明细与导出逐条保留。搜索命中组内任一条即可查看整组依据。
function groupRows(rows: Evidence[]) {
  const groups = new Map<string, Result>()
  for (const r of rows) {
    const tab = r.acked
      ? '已处理'
      : r.ackStatus === '待核实'
        ? '待复核'
        : r.status === '已相符'
          ? '已相符'
          : '资料说明'
    const key = tab + r.groupKey
    const group = groups.get(key)
    if (group) group.rows.push(r)
    else groups.set(key, { key, tab, rows: [r] })
  }
  return [...groups.values()]
}

async function readResults(
  data: Overview,
  category: string,
  tab: Tab,
  live: () => boolean,
) {
  const rows: Evidence[] = []
  const requests = new Map<string, Set<string>>()
  for (const g of data.groups) {
    if (category && g.item !== category) continue
    const include =
      tab === '全部' ||
      (tab === '待复核'
        ? g.pending
        : tab === '已处理'
          ? g.acked
          : statusTab(g.status) === tab)
    if (!include) continue
    const values = requests.get(g.item) || new Set<string>()
    values.add(
      tab === '全部'
        ? ''
        : tab === '待复核'
          ? '待处理'
          : tab === '已处理'
            ? '已核实'
            : g.status,
    )
    requests.set(g.item, values)
  }
  for (const [auditItem, statuses] of requests) {
    for (const auditStatus of statuses) {
      let offset = 0
      while (live()) {
        const page = await call<IssuePage>('auditPage', {
          revision: data.revision,
          auditItem,
          auditStatus,
          offset,
          limit: 500,
        })
        if (!live() || page.revision !== data.revision) throw Error(expired)
        for (const { cells, ...meta } of page.rows)
          rows.push(Object.assign(cells, meta))
        if (!page.hasMore) break
        if (!page.rows.length) throw Error('当前页未返回明细，请刷新体检。')
        offset += page.rows.length
      }
    }
  }
  if (
    (tab === '全部' || tab === '资料说明') &&
    (!category || category === '导入资料')
  )
    rows.push(...(data.sources || []).map(originalEvidence))
  return groupRows(rows)
}

const moneyFields = [
  '第一方期初',
  '第一方借方',
  '第一方贷方',
  '第一方金额',
  '第二方期初',
  '第二方借方',
  '第二方贷方',
  '第二方金额',
  '借方差额',
  '贷方差额',
  '差额',
]
function exportResults(
  tabId: string,
  results: Result[],
  account: ReturnType<typeof useAccounts>,
  retryMessage?: string,
) {
  const headers = [
    ...(retryMessage ? ['体检刷新状态'] : []),
    '核对项目',
    '期间',
    '科目或凭证',
    '原核对结果',
    '说明',
    '第一方',
    '第二方',
    ...moneyFields,
    '上年名称',
    '本年名称',
    '涉及行数',
    '来源',
    '核实状态',
    '核实备注',
    '核实时间',
    '处理记录',
    '日期冲突行',
    '状态冲突行',
    '未解析行',
  ]
  return exportSheet(tabId, {
    title: '勾稽体检',
    headers,
    rows: results.flatMap((group) =>
      group.rows.map((r) =>
        [
          ...(retryMessage
            ? ['上次保存的核对结果，本次刷新未完成。' + retryMessage]
            : []),
          r[1],
          dateLabel(r),
          title(r, account),
          r.status,
          r[2],
          r.bookSource?.label,
          r.refSource?.label,
          r.bookOpening,
          r.bookDr,
          r.bookCr,
          r.bookAmount,
          r.refOpening,
          r.refDr,
          r.refCr,
          r.refAmount,
          comparable(r) ? r[13] : '',
          comparable(r) ? r[14] : '',
          r.delta,
          r.prior,
          r.current,
          r.rowCount?.toString(),
          origin(r),
          r.ackStatus,
          r.ackNote,
          r.ackAt,
          r.history?.map((h) => [h.at, h.action, h.note].join(' ')).join('\n'),
          r.original?.dates.join('、'),
          r.original?.states.join('、'),
          r.original?.skipped.join('、'),
        ].map((s) => s ?? ''),
      ),
    ),
    colMeta: headers.map((h) => ({
      role: moneyFields.includes(h) ? 'amount' : 'text',
    })),
  })
}

function Amounts({ r }: { r: Evidence }) {
  const flow = r[1] === '账表发生核对'
  const cross = r[1].endsWith('跨年衔接')
  const aux = r[1].startsWith('辅助余额')
  const rows: [string, string, string | undefined][] = []
  const book = r.bookSource?.label || '原账'
  const ref = r.refSource?.label || '核对口径'
  if (flow || aux || r[1] === '辅助分配') {
    const compare: [string, string | undefined, string | undefined][] = flow
      ? [
          [ref, r.refDr, r.refCr],
          [book, r.bookDr, r.bookCr],
        ]
      : [
          ['借方', r.bookDr, r.refDr],
          ['贷方', r.bookCr, r.refCr],
        ]
    if (flow && comparable(r) && (r[13] || r[14]))
      compare.push(['差额（余额表减序时账）', r[13], r[14]])
    if (aux) {
      compare.unshift(['期初', r.bookOpening, r.refOpening])
      compare.push(['期末', r.bookAmount, r.refAmount])
    }
    return (
      <table aria-label="核对依据">
        <thead>
          <tr>
            <th>{flow ? '来源' : '项目'}</th>
            <th className="num">{flow ? '借方' : book}</th>
            <th className="num">{flow ? '贷方' : ref}</th>
          </tr>
        </thead>
        <tbody>
          {compare.map(([name, a, b], i) => (
            <tr key={i}>
              <td>{name}</td>
              {[a, b].map((v, j) => (
                <td
                  key={j}
                  className="num"
                  title={v || undefined}
                  data-diff={
                    name.startsWith('差额') && v && Number(v) !== 0
                      ? ''
                      : undefined
                  }
                >
                  {auditAmount(v || undefined)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    )
  }
  if (cross) {
    rows.push(
      [book, r.prior || '上年', r.bookAmount],
      [ref, r.current || '本年', r.refAmount],
    )
    if (r.delta != null) rows.push(['差额', '本年期初减上年期末', r.delta])
  } else if (r.bookAmount != null || r.refAmount != null) {
    if (r[1] === '科目余额变动') {
      if (r.bookOpening != null) rows.push(['原表', '期初', r.bookOpening])
      rows.push(['原表', '借方发生', r.bookDr], ['原表', '贷方发生', r.bookCr])
    }
    rows.push([book, r[1], r.bookAmount], [ref, r[1], r.refAmount])
    if (r.delta != null) rows.push(['差额', r[1], r.delta])
  } else if (r.delta != null) rows.push(['差额', r[1], r.delta])
  if (!rows.length) return null
  return (
    <table aria-label="核对依据">
      <thead>
        <tr>
          <th>来源</th>
          <th>项目</th>
          <th className="num">金额（元）</th>
        </tr>
      </thead>
      <tbody>
        {rows.map(([name, field, v], i) => (
          <tr key={i}>
            <td>{name}</td>
            <td>{field}</td>
            <td
              className="num"
              title={v || undefined}
              data-diff={name === '差额' && Number(v) !== 0 ? '' : undefined}
            >
              {auditAmount(v || undefined)}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  )
}

function ConflictLines({
  label,
  lines,
  locate,
}: {
  label: string
  lines: number[]
  locate: (line: number) => void
}) {
  const [visible, show] = useState(false)
  const [offset, move] = useState(0)
  return (
    <details onToggle={(e) => show(e.currentTarget.open)}>
      <summary>
        {label}　{countText(lines.length)} 行
      </summary>
      {visible && (
        <div className="audit-flex">
          {lines.slice(offset, offset + pageSize).map((line) => (
            <button key={line} onClick={() => locate(line)}>
              第 {countText(line)} 行
            </button>
          ))}
          {offset > 0 && (
            <button onClick={() => move(offset - pageSize)}>上页行号</button>
          )}
          {offset + pageSize < lines.length && (
            <button onClick={() => move(offset + pageSize)}>下页行号</button>
          )}
        </div>
      )}
    </details>
  )
}
function OriginalRows({
  x,
  open,
}: {
  x: Original
  open: Props['openOriginal']
}) {
  return (
    <>
      <div>
        {x.file}　{x.sheet}
      </div>
      {(
        [
          ['日期与期间不同', x.dates],
          ['凭证状态不一致', x.states],
          ['未解析', x.skipped],
        ] as const
      ).map(
        ([label, lines]) =>
          lines.length > 0 && (
            <ConflictLines
              key={label}
              label={label}
              lines={lines}
              locate={(line) => open?.(x.id, line)}
            />
          ),
      )}
      {open && (
        <button className="primary" onClick={() => open(x.id)}>
          查原表
        </button>
      )}
    </>
  )
}
function Detail({
  p,
  group,
  review,
  refresh,
  next,
  locked,
  readOnly,
}: {
  p: Props
  group: Result
  review: (v: Selection) => void
  refresh: () => void
  next?: () => void
  locked: boolean
  readOnly: boolean
}) {
  const account = useAccounts()
  const [index, select] = useState(0)
  const r = group.rows[index] ?? group.rows[0]
  const item = r[1]
  const cross = item.endsWith('跨年衔接')
  const grouped = item === '辅助余额同维度多行'
  const aux = item === '辅助跨年衔接'
  const flow = item === '账表发生核对'
  const [expanded, expand] = useState(false)
  function drill(prior = false) {
    if (cross) {
      const month = prior ? r.from : r.to
      const object = aux
        ? prior
          ? (r.priorRaw ?? r.prior)
          : (r.currentRaw ?? r.current)
        : undefined
      p.drill({
        code: r[3],
        aux: object,
        exactAux: !!object,
        from: month,
        to: month,
        adjustments: prior ? r.adjustments : undefined,
      })
    } else {
      const interval =
        r.from !== r.to ||
        (flow && r.to && r.rawPeriod === String(r.to) && r.to % 100 <= 12)
      p.drill({
        ...(r[4] ? { voucher: r[4] } : { code: r[3] }),
        ...(interval
          ? { from: r.from, to: r.to, adjustments: r.adjustments }
          : { from: 0, to: 0, rawPeriod: r.rawPeriod }),
      })
    }
  }
  const linked = [r.bookSource, r.refSource].filter(
    (s): s is Source => !!s?.src && s.src > 0 && !!s.line && s.line > 0,
  )
  if (!linked.length && +r[5] > 0 && +r[6] > 0)
    linked.push({ src: +r[5], line: +r[6] })
  const references = [
    ...new Map(linked.map((s) => [s.src + ':' + s.line, s])).values(),
  ]
  const pending = group.tab === '待复核'
  const done = group.tab === '已处理'
  const suspended = r.groupKey.startsWith('挂起:')
  return (
    <article className="audit-proof">
      <div className="audit-flex">
        <h2>{title(r, account)}</h2>
        <span className="audit-tag" data-state={group.tab}>
          {tag(r)}
        </span>
      </div>
      <div className="audit-muted">
        {item}　{dateLabel(r)}
        {done && '　原核对结果为' + r.status}
      </div>
      {group.rows.length > 1 && (
        <label>
          同组依据
          <搜索下拉框
            value={index}
            onChange={(e) => {
              select(+e.target.value)
              expand(false)
            }}
          >
            {group.rows.map((row, i) => (
              <option key={i} value={i}>
                {i + 1} / {group.rows.length}　{row[2]}　
                {row[6] && '第 ' + row[6] + ' 行'}
              </option>
            ))}
          </搜索下拉框>
        </label>
      )}
      <div className="audit-fact">
        {checkText(r[2])}
        {pending && guidance[item] && <div>{guidance[item]}</div>}
      </div>
      <h3>
        核对依据
        {(flow || item.startsWith('辅助余额') || item === '辅助分配') &&
          '（元）'}
      </h3>
      {r.original ? (
        <fieldset disabled={locked}>
          <OriginalRows x={r.original} open={p.openOriginal} />
        </fieldset>
      ) : (
        <>
          <Amounts r={r} />
          {cross && (
            <div>
              借方为正，贷方为负。
              {r.possibleRecode && '可能换码为 ' + r.possibleRecode}
            </div>
          )}
          {!!r.checked?.length && <div>可比项目　{r.checked.join('、')}</div>}
          {r.cover != null &&
            (r.cover > 0 ? (
              <div>
                原表覆盖至{' '}
                {r.cover <= 12 ? r.cover + '月' : periodText(String(r.cover))}
              </div>
            ) : (
              r.cover < 0 && <div>调整期范围未明确</div>
            ))}
          {!!r.included?.length && (
            <div>原表已包含调整期 {r.included.join('、')}</div>
          )}
          {!!r.adjustments?.length && (
            <div>另计调整期 {r.adjustments.join('、')}</div>
          )}
          {r.proof && (
            <details>
              <summary>
                {r.parent ? '独立上级 ' + r.parent : '原表核对'}
              </summary>
              {[
                '期间完整',
                '借贷各自归零',
                '本科目无余额或来源冲突',
                '原表三项平衡且逐科核平',
                '确有非零发生',
                '无历史余额或上级余额冲突',
              ].map((k, i) => (
                <div key={k}>
                  {k}　{r.proof![i] ? '通过' : '未通过'}
                </div>
              ))}
            </details>
          )}
          <div className="audit-muted">
            {origin(r)}　
            {!!r.rowCount && '涉及 ' + countText(r.rowCount) + ' 行'}
          </div>
          {typeof r.issueId === 'number' &&
            (r.memberCount ?? 0) > 0 &&
            (grouped ||
              ['账表发生核对', '红冲归零', '疑似重复'].includes(item)) && (
              <details
                key={r.issueId}
                onToggle={(e) => expand(e.currentTarget.open)}
              >
                <summary>
                  {grouped ? '涉及原表' : '涉及分录'}{' '}
                  {countText(r.memberCount ?? 0)} 行
                </summary>
                {expanded && !locked && (
                  <Members
                    grouped={grouped}
                    issueId={r.issueId}
                    revision={p.revision}
                    source={p.source}
                    refresh={refresh}
                  />
                )}
              </details>
            )}
          <fieldset className="audit-flex audit-tools" disabled={locked}>
            {suspended ? (
              <button
                onClick={() =>
                  p.openPage(item.startsWith('凭证') ? '凭证清单' : '分录清单')
                }
              >
                查看已勾选清单
              </button>
            ) : (
              <>
                {r[4] && (
                  <button className="primary" onClick={() => drill()}>
                    查看完整凭证
                  </button>
                )}
                {references.map((s, i) => (
                  <button
                    key={i}
                    className={!i && !r[4] ? 'primary' : ''}
                    onClick={() =>
                      p.openOriginal
                        ? p.openOriginal(s.src, s.line)
                        : p.source(String(s.src), String(s.line))
                    }
                  >
                    {references.length > 1 ? s.label || '原表' : '原表'}第{' '}
                    {countText(s.line!)} 行
                  </button>
                ))}
                {cross && r.from && (
                  <button onClick={() => drill(true)}>上年查明细</button>
                )}
                {!r[4] && (r[3] || item === '序时账全表') && (
                  <button onClick={() => drill()}>
                    {cross ? '本年查明细' : '查明细'}
                  </button>
                )}
                {(flow ||
                  item === '导入范围' ||
                  item === '序时账全表' ||
                  item.startsWith('辅助')) && (
                  <button onClick={p.templates}>检查导入范围</button>
                )}
                {p.importPreview && (pending || group.tab === '资料说明') && (
                  <button onClick={p.importPreview}>补充导入</button>
                )}
              </>
            )}
            {(pending || done) && (
              <button
                disabled={readOnly}
                onClick={() =>
                  review({ items: [r], undo: done, scope: '当前事项' })
                }
              >
                {done ? '撤销核实' : '标为已核实'}
              </button>
            )}
          </fieldset>
        </>
      )}
      {r.history?.length || done ? (
        <div className="audit-record">
          <b>处理记录</b>
          {r.history?.length ? (
            r.history.map((h, i) => (
              <div key={i}>
                {h.at}　{h.action}　{h.note}
              </div>
            ))
          ) : (
            <div>
              {r.ackAt}　已核实　{r.ackNote}
            </div>
          )}
        </div>
      ) : null}
      <div className="audit-flex audit-record">
        <span className="audit-muted">
          {pending
            ? '核实后移出待复核，原核对结果保留。'
            : done
              ? '核实记录可撤销，原账金额未改变。'
              : group.tab === '资料说明'
                ? '此项无需处理，不影响查账。'
                : '可随时查看依据。'}
        </span>
        {next && (
          <button className="audit-link" onClick={next}>
            下一项
          </button>
        )}
      </div>
    </article>
  )
}

function Review({
  selection,
  scope,
  close,
  submit,
  saving,
}: {
  selection: Selection
  scope: string
  close: () => void
  submit: (note: string) => void
  saving: boolean
}) {
  const account = useAccounts()
  const { items, undo } = selection
  const [note, edit] = useState('')
  const dialog = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    dialog.current?.showModal()
  }, [])
  const item = items.every((r) => r[1] === items[0][1]) ? items[0][1] : ''
  const tags =
    item === '疑似重复'
      ? ['正常多笔同额业务', '经核对非重复']
      : item.endsWith('跨年衔接')
        ? [
            '年初重分类已确认',
            '跨年调账已确认',
            ...(item === '辅助跨年衔接' ? ['客商更名实为同一户'] : []),
          ]
        : ['已核对原账无误', '已核对原始单据']
  return (
    <dialog
      className="review-dialog audit-ack"
      aria-labelledby="review-title"
      ref={dialog}
      onCancel={(e) => {
        e.preventDefault()
        if (!saving) close()
      }}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault()
          submit(note.trim())
        }}
      >
        <h3 id="review-title">{undo ? '撤销核实' : '标为已核实'}</h3>
        <strong>
          {selection.scope}　共 {countText(items.length)} 项
        </strong>
        <div>{scope}</div>
        {items.length === 1 && (
          <div>
            {title(items[0], account)}　{dateLabel(items[0])}　
            {checkText(items[0][2])}
          </div>
        )}
        <div className="audit-fact">
          {undo ? '恢复为待复核，保留处理记录。' : '记录核实结论并移出待复核。'}
          原表、原差额和原始分录保持不变。
        </div>
        {!undo && (
          <>
            <label>
              {selection.scope === '当前事项'
                ? '核实备注（选填）'
                : '统一备注（选填）'}
              <textarea
                autoFocus
                maxLength={240}
                placeholder="写下查过的依据或原因"
                value={note}
                onChange={(e) => edit(e.target.value)}
              />
            </label>
            {tags.map((tag) => (
              <button type="button" key={tag} onClick={() => edit(tag)}>
                {tag}
              </button>
            ))}
          </>
        )}
        <div className="audit-confirm">
          <button type="button" disabled={saving} onClick={close}>
            取消
          </button>
          <button className="primary" disabled={saving}>
            {saving ? '保存中…' : '确定'}
          </button>
        </div>
      </form>
    </dialog>
  )
}

export function Checks(p: Props) {
  const account = useAccounts()
  const [tab, setTab] = useState<Tab>('待复核')
  const [category, setCategory] = useState('')
  const [query, search] = useState('')
  const [status, setStatus] = useState('')
  const [overview, summary] = useState<Overview>()
  const [results, setResults] = useState<Result[]>([])
  const [selected, select] = useState(0)
  const [batch, mark] = useState(new Set<string>())
  const [confirmation, review] = useState<Selection>()
  const [busy, wait] = useState(true)
  const [saving, save] = useState(false)
  const [exporting, write] = useState(false)
  const [error, warn] = useState('')
  const [message, say] = useState('')
  const [again, retry] = useState(0)
  const manualRefresh = useRef<number | undefined>(undefined)
  const [recent, remember] = useState('')
  const active = useRef<HTMLButtonElement>(null)
  const revision = useRef(p.revision)
  const word = query.trim().toLowerCase()
  // 搜索只读一次各类原始结果。改关键词或切页不再发起全账查询。
  const mode = word || status ? '全部' : tab
  const [requested, setRequested] = useState(p.visible ? p.revision : undefined)
  useEffect(() => {
    if (p.visible) setRequested(p.revision)
  }, [p.visible, p.revision])
  function refresh() {
    say('')
    retry((n) => n + 1)
  }
  function fail(e: unknown) {
    if (String(e).includes('账套已更新'))
      window.dispatchEvent(new Event('ledger-revision'))
    warn(String(e))
    wait(false)
  }
  useEffect(() => {
    if (requested !== p.revision) return
    let live = true
    if (revision.current !== p.revision) {
      say('账套已更新，已重新读取核对结果。')
      remember('')
      select(0)
      revision.current = p.revision
    }
    wait(true)
    warn('')
    const manual = manualRefresh.current === p.revision
    manualRefresh.current = undefined
    call<Overview>('auditOverview', manual ? { retry: true } : {})
      .then((data) => {
        if (!live) return
        if (data.revision !== p.revision) throw Error(expired)
        summary(data)
        if (manual && !data.retryMessage) say('体检已刷新。')
      })
      .catch((e) => {
        if (live) fail(e)
      })
    return () => {
      live = false
    }
  }, [requested, p.revision, again])
  useEffect(() => {
    if (!overview || overview.revision !== p.revision) return
    let live = true
    wait(true)
    warn('')
    readResults(overview, category, mode, () => live)
      .then((value) => {
        if (!live) return
        setResults(value)
        wait(false)
      })
      .catch((e) => {
        if (live) fail(e)
      })
    return () => {
      live = false
    }
  }, [overview, p.revision, category, mode])
  useEffect(() => {
    mark(new Set())
    review(undefined)
  }, [category, query, tab, status, p.revision, again, overview])
  const matched = useMemo(
    () =>
      results.filter((group) =>
        group.rows.some(
          (r) =>
            (!status || r.status === status) &&
            (!word ||
              [
                title(r, account),
                dateLabel(r),
                origin(r),
                r.ackNote,
                r.ackAt,
                r.status,
                r.prior,
                r.current,
                r.object,
                ...r,
                r.history?.map((h) => h.note).join(' '),
              ]
                .join(' ')
                .toLowerCase()
                .includes(word)),
        ),
      ),
    [results, word, account, status],
  )
  const list = useMemo(
    () => (tab === '全部' ? matched : matched.filter((g) => g.tab === tab)),
    [matched, tab],
  )
  const pos = Math.max(0, Math.min(selected, list.length - 1))
  const offset = Math.floor(pos / pageSize) * pageSize
  const page = list.slice(offset, offset + pageSize)
  const current = list[pos]
  const undo = tab === '已处理'
  const actionable = undo ? '已处理' : '待复核'
  const eligible = useMemo(
    () => list.filter((g) => g.tab === actionable).map((g) => g.rows[0]),
    [list, actionable],
  )
  const available = page
    .filter((g) => g.tab === actionable)
    .map((g) => g.rows[0])
  const onPage = available.filter((r) => batch.has(r.groupKey)).length
  const allSelected = !!batch.size && eligible.length === batch.size
  const unavailable =
    busy || saving || !!error || overview?.revision !== p.revision
  const locked = unavailable || !!overview?.retryMessage
  useEffect(() => {
    if (!busy && p.visible) {
      active.current?.scrollIntoView({ block: 'nearest' })
      if (selected !== pos) select(pos)
    }
  }, [busy, current, p.visible])
  function reset(next: Tab) {
    select(0)
    setTab(next)
    say('')
    remember('')
  }
  function count(t: Tab) {
    if (mode === '全部' || t === tab)
      return t === '全部'
        ? matched.length
        : matched.filter((g) => g.tab === t).length
    const originals =
      (!category || category === '导入资料') &&
      (t === '资料说明' || t === '全部')
        ? overview?.sources?.length || 0
        : 0
    return (
      originals +
      (overview?.groups || []).reduce((n, g) => {
        if (category && category !== g.item) return n
        if (t === '待复核') return n + g.pending
        if (t === '已处理') return n + g.acked
        return n + (t === '全部' || statusTab(g.status) === t ? g.count : 0)
      }, 0)
    )
  }
  function toggle(rows: Evidence[], checked: boolean) {
    const next = new Set(batch)
    for (const r of rows)
      checked ? next.add(r.groupKey) : next.delete(r.groupKey)
    mark(next)
  }
  function begin(all: boolean) {
    const items = all ? eligible : eligible.filter((r) => batch.has(r.groupKey))
    if (!locked && items.length)
      review({
        items,
        undo,
        scope: all || allSelected ? '当前筛选全部页' : '已勾选事项（含跨页）',
      })
  }
  async function submit(note: string) {
    if (locked || !confirmation) return
    const { items, undo } = confirmation
    save(true)
    try {
      const args = undo
        ? { groupKeys: items.map((r) => r.groupKey) }
        : {
            items: items.map(({ groupKey, fingerprint }) => ({
              groupKey,
              fingerprint,
            })),
            note,
          }
      const detail = await call<{ revision: number; pending: number }>(
        undo ? 'auditUnack' : 'auditAck',
        { revision: p.revision, ...args },
      )
      revision.current = detail.revision
      mark(new Set())
      review(undefined)
      say(
        (undo ? '已撤销核实 ' : '已核实 ') +
          countText(items.length) +
          ' 项，保留原核对结果。',
      )
      remember(undo ? '' : items[0].groupKey)
      window.dispatchEvent(new CustomEvent('ledger-revision', { detail }))
    } catch (e) {
      review(undefined)
      if (String(e).includes('账套已更新')) fail(e)
      else say(String(e))
    } finally {
      save(false)
    }
  }
  const target = useRef('')
  useEffect(() => {
    if (!busy && target.current && tab === '已处理') {
      const i = list.findIndex((g) => g.rows[0].groupKey === target.current)
      if (i >= 0) {
        select(i)
        target.current = ''
      }
    }
  }, [busy, list, tab])
  const categories = [
    ...new Set([
      ...(overview?.groups || []).map((g) => g.item),
      ...(overview?.sources?.length ? ['导入资料'] : []),
    ]),
  ]
  const batchTools = tab === '待复核' || tab === '全部' || undo
  return (
    <section className="stage audit-view">
      <div className="audit-flex">
        <h1>勾稽体检</h1>
        <button
          className="audit-link"
          disabled={saving || busy}
          onClick={() => {
            manualRefresh.current = p.revision
            refresh()
          }}
        >
          刷新体检
        </button>
        <button
          disabled={unavailable || exporting || !list.length}
          onClick={async () => {
            write(true)
            try {
              say(
                await exportResults(
                  p.tabId,
                  list,
                  account,
                  overview?.retryMessage,
                ),
              )
            } catch (e) {
              say(String(e))
            } finally {
              write(false)
            }
          }}
        >
          {exporting ? '正在导出…' : '导出 XLSX'}
        </button>
      </div>
      <div className="audit-muted">
        选一项查看核对依据。核实只保存复核记录，不更改原账。
      </div>
      <div
        className="audit-flex audit-filter"
        role="group"
        aria-label="处理状态"
      >
        {tabs.map((t) => (
          <button
            key={t}
            aria-label={t}
            aria-pressed={tab === t}
            disabled={saving}
            onClick={() => reset(t)}
          >
            {t} {busy ? '…' : countText(count(t))}
          </button>
        ))}
        <input
          type="search"
          aria-label="搜索"
          placeholder="搜科目、凭证号、事项"
          value={query}
          onChange={(e) => {
            search(e.target.value)
            reset('全部')
          }}
        />
        <搜索下拉框
          aria-label="核对类别"
          value={category}
          onChange={(e) => {
            setCategory(e.target.value)
            reset('全部')
          }}
        >
          <option value="">全部类别</option>
          {categories.map((k) => (
            <option key={k}>{k}</option>
          ))}
        </搜索下拉框>
        <搜索下拉框
          aria-label="按原核对结果筛选"
          value={status}
          onChange={(e) => {
            setStatus(e.target.value)
            reset('全部')
          }}
        >
          <option value="">全部结果</option>
          {states.map((s) => (
            <option key={s}>{s}</option>
          ))}
        </搜索下拉框>
      </div>
      {batchTools && (
        <div className="audit-flex audit-batch">
          <label>
            <input
              type="checkbox"
              aria-label="全选本页"
              ref={(el) => {
                if (el)
                  el.indeterminate = onPage > 0 && onPage < available.length
              }}
              disabled={locked || !available.length}
              checked={!!available.length && onPage === available.length}
              onChange={(e) => toggle(available, e.target.checked)}
            />
            全选本页
          </label>
          <button
            className="audit-link"
            disabled={locked || !eligible.length}
            onClick={() => mark(new Set(eligible.map((r) => r.groupKey)))}
          >
            全选当前筛选全部页
          </button>
          {batch.size > 0 && (
            <>
              <strong>
                {allSelected ? '已选全部页共 ' : '已选 '}
                {countText(batch.size)} 项
              </strong>
              <button className="audit-link" onClick={() => mark(new Set())}>
                取消选择
              </button>
            </>
          )}
          <button
            className={batch.size ? 'primary' : ''}
            disabled={locked || !batch.size}
            onClick={() => begin(false)}
          >
            {undo ? '批量撤销' : '批量标为已核实'}
          </button>
          <button
            disabled={locked || !eligible.length}
            onClick={() => begin(true)}
          >
            {undo ? '全部撤销' : '全部标为已核实'}
          </button>
        </div>
      )}
      {overview?.retryMessage && (
        <div className="audit-message" role="status">
          体检刷新未完成。
          {overview.groups.length
            ? '当前显示上次保存的核对结果，暂不能核实或撤销。'
            : '暂无上次核对结果，可查看资料说明。'}
          点击“刷新体检”重试。{overview.retryMessage}
        </div>
      )}
      {(error || message) && (
        <div className="audit-message" role="status">
          {error
            ? error + (results.length ? '　以下为上次读取结果。' : '')
            : message}
          {!error && recent && (
            <button
              className="audit-link"
              onClick={() => {
                target.current = recent
                reset('已处理')
              }}
            >
              查看记录或撤销
            </button>
          )}
        </div>
      )}
      {busy ? (
        <div role="status">正在读取核对结果…</div>
      ) : (
        <div className="audit-layout">
          <div className="audit-index">
            <div className="audit-flex audit-caption">
              <strong>
                {tab}　{countText(list.length)} 项
              </strong>
              {list.length > pageSize ? (
                <>
                  <button
                    className="audit-link"
                    disabled={!offset}
                    onClick={() => select(offset - pageSize)}
                  >
                    上一页
                  </button>
                  {offset / pageSize + 1} / {Math.ceil(list.length / pageSize)}
                  <button
                    className="audit-link"
                    disabled={offset + pageSize >= list.length}
                    onClick={() => select(offset + pageSize)}
                  >
                    下一页
                  </button>
                </>
              ) : (
                '金额单位　元'
              )}
            </div>
            <div className="audit-list">
              {page.map((g, i) => {
                const r = g.rows[0],
                  label = title(r, account)
                return (
                  <div
                    className="audit-entry"
                    key={g.key}
                    data-active={pos === offset + i}
                  >
                    {g.tab === actionable && (
                      <input
                        type="checkbox"
                        aria-label={'选择 ' + label}
                        checked={batch.has(r.groupKey)}
                        disabled={locked}
                        onChange={(e) => toggle([r], e.target.checked)}
                      />
                    )}
                    <button
                      aria-pressed={pos === offset + i}
                      ref={pos === offset + i ? active : null}
                      onClick={() => select(offset + i)}
                    >
                      <span className="audit-flex">
                        <b>{label}</b>
                        <span className="audit-tag" data-state={g.tab}>
                          {tag(r)}
                        </span>
                      </span>
                      <span className="audit-muted">
                        {r[1]}　{dateLabel(r)}　{checkText(r[2])}
                      </span>
                    </button>
                  </div>
                )
              })}
            </div>
          </div>
          {current ? (
            <Detail
              key={current.key}
              p={p}
              group={current}
              review={review}
              locked={unavailable}
              readOnly={locked}
              refresh={refresh}
              next={
                list.length > 1
                  ? () => select((pos + 1) % list.length)
                  : undefined
              }
            />
          ) : (
            <div className="audit-proof">
              <h2>当前条件下没有事项</h2>
              <button
                className="audit-link"
                onClick={() => {
                  setCategory('')
                  search('')
                  setStatus('')
                  reset('全部')
                }}
              >
                查看全部
              </button>
            </div>
          )}
        </div>
      )}
      {!!overview?.coverage.length && (
        <details className="audit-coverage">
          <summary>查看资料覆盖范围</summary>
          {[
            ...new Set(
              overview.coverage.map(([year, name, end, from]) =>
                [
                  year && year !== '0' && year + ' 年',
                  name,
                  end === '0' || !end
                    ? '期间未注明'
                    : /^\d{4}$/.test(end)
                      ? '仅注明年度'
                      : from && from !== '0' && from !== end
                        ? periodText(from) + ' 至 ' + periodText(end)
                        : periodText(end),
                ]
                  .filter(Boolean)
                  .join('　'),
              ),
            ),
          ].map((s) => (
            <span key={s}>{s}</span>
          ))}
        </details>
      )}
      {confirmation &&
        !busy &&
        !error &&
        !overview?.retryMessage &&
        overview?.revision === p.revision && (
          <Review
            selection={confirmation}
            scope={[
              tab,
              category || '全部类别',
              status,
              query && '搜索“' + query + '”',
            ]
              .filter(Boolean)
              .join('　')}
            close={() => review(undefined)}
            submit={submit}
            saving={saving}
          />
        )}
    </section>
  )
}
