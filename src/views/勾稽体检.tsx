import { useEffect, useRef, useState } from 'react'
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
type Overview = {
  revision: number
  groups: Group[]
  coverage: string[][]
  pending: number
  acked: number
}
const amounts =
  '余额表借方 余额表贷方 序时账借方 序时账贷方 借方差额 贷方差额'.split(' ')
const guidance: Record<string, string> = {
  疑似重复: '同一凭证有相同分录。查原凭证，确认是多笔同额业务还是重复记账。',
  跨年衔接: '对比上年期末和本年期初，先查年末调整和年初重分类。',
  辅助跨年衔接: '逐户核对上年期末与本年期初，关注客商更名、换码或调账。',
  账表发生核对: '按同一科目分别核对借方和贷方，检查漏导月份或调整期。',
  辅助余额同维度多行:
    '同一张表内相同维度的辅助余额保留原行，按分户汇总。请核对各行金额及科目合计。',
  辅助余额核对: '将各辅助对象的余额相加，与同一科目的总账余额核对。',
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
function OverviewTable({
  data,
  open,
  estimate,
}: {
  data: Overview
  open: (item: string, filter: string) => void
  estimate: boolean
}) {
  const years = [...new Set(data.coverage.map((r) => r[0]))]
  const supplement = (g: Group) =>
    ['未执行', '不适用', '说明'].includes(g.status)
  const groups = [...new Set(data.groups.map((g) => g.item))].map((item) => {
    const rows = data.groups.filter((g) => g.item === item && !supplement(g))
    const sum = (key: 'count' | 'rowCount' | 'pending' | 'acked') =>
      rows.reduce((n, r) => n + r[key], 0)
    const diff = rows.find((g) => g.status === '有差异')?.pending ?? 0
    const pending = sum('pending'),
      acked = sum('acked')
    const passed =
      rows.length > 0 &&
      rows.every((g) => g.status === '已相符' || g.count === g.acked)
    return {
      item,
      pending,
      diff,
      acked,
      passed,
      count: sum('count'),
      lines: sum('rowCount'),
    }
  })
  const need = groups.filter((g) => g.pending)
  const done = groups.filter((g) => !g.pending && g.passed)
  const other = data.groups.filter(supplement)
  const core = [
    '序时账全表',
    '逐凭证平衡',
    '余额表期初平衡',
    '余额表发生平衡',
    '余额表期末平衡',
    '账表发生核对',
  ]
  const balanced =
    core.every((item) => done.some((g) => g.item === item && !g.acked)) &&
    !groups.some((g) => g.item === '凭证借贷') &&
    !other.some((g) => core.includes(g.item) && g.status === '未执行')
  const link = (item: string, filter = '') => (
    <button className="audit-link" onClick={() => open(item, filter)}>
      {item}
    </button>
  )
  return (
    <section className="stage audit-home">
      <div className="audit-result">
        <strong>体检总览</strong>
        {balanced && <b className="ok">核心借贷与账表全部平衡</b>}
        <b className={data.pending ? 'bad' : 'ok'}>
          {data.pending
            ? '还有 ' + countText(data.pending) + ' 项待核实'
            : data.acked
              ? '全部待处理事项已核实清零'
              : '当前没有待核实事项'}
        </b>
        <span>已核实 {countText(data.acked)} 项</span>
      </div>
      <div className="coverage" aria-label="资料覆盖">
        {years.map((y) => {
          const rows = data.coverage.filter((r) => r[0] === y)
          const only =
            rows.some((r) => r[1] === '序时账') &&
            !rows.some((r) => ['月表', '累计表'].includes(r[1]))
          return (
            <div key={y}>
              <b>{y} 年</b>
              {'　'}
              {[...new Set(rows.map((r) => r[1]))]
                .map((type) => {
                  const labels = rows
                    .filter((r) => r[1] === type)
                    .map((r) =>
                      type === '累计表'
                        ? r[3] === y + '01' && r[2] === y + '12'
                          ? '年度累计'
                          : r[3] + '–' + r[2]
                        : r[2].replace(y, '').replace(/^-/, ''),
                    )
                  return (
                    type +
                    ' ' +
                    [...new Set(labels)].join('、') +
                    (['调整期', '累计表'].includes(type) ? '' : ' 月')
                  )
                })
                .join('　·　')}
              {only &&
                '　纯序时账，账表核对未执行，' +
                  (estimate
                    ? '按期初为零推算余额，未与原余额表核对'
                    : '未启用余额推算')}
            </div>
          )
        })}
      </div>
      <h3 className="audit-warn">需要你核实</h3>
      {need.length ? (
        <table aria-label="检查结论">
          <thead>
            <tr>
              <th>检查项目</th>
              <th className="num">有差额</th>
              <th className="num">待确认</th>
              <th>怎么核实</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {need.map(({ item, diff, pending }) => (
              <tr key={item}>
                <td>{link(item, '待处理')}</td>
                <td className="num bad">{diff ? countText(diff) : '—'}</td>
                <td className="num audit-warn">
                  {pending > diff ? countText(pending - diff) : '—'}
                </td>
                <td>
                  {guidance[item] ??
                    (item.startsWith('余额表')
                      ? '核对末级科目的借贷合计，检查科目是否完整。'
                      : '对照核对依据与原表，检查期间、科目和金额。')}
                </td>
                <td>
                  <button
                    className="primary"
                    onClick={() => open(item, '待处理')}
                  >
                    去核实
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <div className="audit-clear ok">当前待核实事项已清零。</div>
      )}
      <h3 className="ok">已全部通过</h3>
      <div className="audit-passed">
        {done.map(({ item, count, lines, acked }) => (
          <div key={item}>
            {link(item, acked ? '已核实' : '已相符')}
            <span className="num">
              {countText(count)} 项 · {countText(lines)} 行
            </span>
            <b className="ok">{acked ? '已全部核实' : '全部通过'}</b>
          </div>
        ))}
        {!done.length && <span>暂无全部通过的检查项目</span>}
      </div>
      <details className="audit-extra">
        <summary>核对口径与补充说明</summary>
        <div>
          累计表按实际覆盖区间核对，缺少月表的月份不作月表核对。标为已核实只消除提醒，原核对结果保留。
        </div>
        {other.map((g) => (
          <div key={g.item + g.status}>
            {link(g.item, g.status)}　{g.status} {countText(g.count)} 项　涉及{' '}
            {countText(g.rowCount)} 行
          </div>
        ))}
      </details>
    </section>
  )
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
      <div className="bar">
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
              {voucher ? voucherText(voucher) : periodText(raw)} ·{' '}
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
export function Checks(p: Props) {
  const account = useAccounts()
  const [overview, summary] = useState<Overview>()
  const [item, open] = useState('')
  const [rows, set] = useState<Evidence[]>([]),
    [selected, show] = useState<Evidence>(),
    [filter, choose] = useState(''),
    [batch, mark] = useState<Evidence[]>([]),
    [allPages, selectAll] = useState(false),
    [loadingAll, loadAll] = useState(false),
    [confirming, confirm] = useState<Evidence[]>([]),
    [note, edit] = useState(''),
    [saving, save] = useState(false),
    [msg, say] = useState(''),
    [query, find] = useState(''),
    [offset, skip] = useState(0)
  const [more, next] = useState(false)
  const [again, retry] = useState(0)
  const [busy, wait] = useState(false)
  const dialog = useRef<HTMLDialogElement>(null)
  const version = useRef(p.revision)
  const scope = useRef(0)
  function refresh() {
    show(undefined)
    summary(undefined)
    skip(0)
    say(expired)
    retry((v) => v + 1)
  }
  useEffect(() => {
    let live = true
    if (version.current !== p.revision)
      say('账套已更新，体检已刷新，请重新展开事项。')
    version.current = p.revision
    summary(undefined)
    show(undefined)
    confirm([])
    skip(0)
    if (p.visible)
      call<Overview>('auditOverview')
        .then((v) => {
          if (!live) return
          if (v.revision !== p.revision) {
            window.dispatchEvent(new Event('ledger-revision'))
            say(expired)
          } else summary(v)
        })
        .catch((e) => live && say(String(e)))
    return () => {
      live = false
    }
  }, [p.visible, p.revision, again])
  useEffect(() => {
    if (selected || confirming.length) dialog.current?.showModal()
  }, [selected, confirming])
  const flow = item === '账表发生核对'
  const aux = item === '辅助跨年衔接'
  const cross = aux || item === '跨年衔接'
  const grouped = item === '辅助余额同维度多行'
  const duplicate = item === '疑似重复'
  const undo = filter === '已核实'
  const pair =
    item === '科目余额变动'
      ? ['推算期末', '原表期末']
      : grouped || item === '辅助余额核对'
        ? ['科目余额', '辅助余额']
        : item === '辅助分配'
          ? ['主账借方', '辅助借方', '主账贷方', '辅助贷方']
          : /平衡|序时账全表|凭证借贷/.test(item) && item !== '逐凭证平衡'
            ? ['借方', '贷方']
            : []
  const headers = flow
    ? ['期间', '科目', ...amounts, '状态']
    : cross
      ? [
          '科目',
          ...(aux ? ['上年对象', '本年对象'] : []),
          '上年年末',
          '本年年初',
          '差额',
          '说明',
        ]
      : duplicate
        ? ['期间', '凭证号', '科目', '重复行数', '说明']
        : [
            '期间',
            ...(item === '凭证借贷' ? ['凭证号'] : []),
            '科目',
            ...pair,
            '涉及行数',
            '状态',
            '说明',
          ]
  const numeric = (h: string) =>
    [
      ...amounts,
      ...pair,
      '上年年末',
      '本年年初',
      '差额',
      '重复行数',
      '涉及行数',
    ].includes(h)
  const displayCell = (r: Evidence, s: string, h: string) => {
    if (h === '科目') return subject(r)
    return numeric(h) && s
      ? h.endsWith('行数')
        ? countText(+s)
        : auditAmount(s)
      : s
  }
  const cols = (r: Evidence) => {
    const period =
      r.from && r.to && r.from !== r.to ? r.from + '–' + r.to : r[0]
    if (flow) return [period, r[3], ...r.slice(9, 15), r.status ?? '']
    if (cross)
      return [
        aux ? r[3] : [r[3], r.current || r.prior].filter(Boolean).join(' '),
        ...(aux ? [r.prior ?? '', r.current ?? ''] : []),
        r.bookAmount ?? '',
        r.refAmount ?? '',
        r.delta ?? '',
        period + ' · ' + (r.change || checkText(r[2])),
      ]
    if (duplicate)
      return [
        r[0],
        voucherText(r[4]),
        r[3],
        String(r.memberCount ?? r.rowCount),
        '已保留全部原分录',
      ]
    return [
      period,
      ...(item === '凭证借贷' ? [voucherText(r[4])] : []),
      r[3],
      ...[r.bookAmount, r.refAmount, r.bookCr, r.refCr]
        .slice(0, pair.length)
        .map((v) => v ?? ''),
      String(r.rowCount ?? 0),
      r.status ?? '',
      checkText(r[2]),
    ]
  }
  const subject = (r: Evidence) =>
    account.label(
      r[3],
      cross && !aux ? r.current || r.prior || undefined : undefined,
    )
  function drill(r: Evidence, prior = false) {
    show(undefined)
    const code = r[3]
    if (cross) {
      const month = prior ? r.from : r.to
      const object = aux
        ? prior
          ? (r.priorRaw ?? r.prior)
          : (r.currentRaw ?? r.current)
        : undefined
      p.drill({
        code,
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
        voucher: r[4],
        code,
        ...(interval
          ? { from: r.from, to: r.to, adjustments: r.adjustments }
          : { from: 0, to: 0, rawPeriod: r.rawPeriod }),
      })
    }
  }
  function startReview(items: Evidence[]) {
    edit('')
    confirm(items)
  }
  async function submit(items: Evidence[], revoke = false) {
    if (saving || !items.length) return
    save(true)
    try {
      const args = revoke
        ? { groupKeys: items.map((r) => r.groupKey) }
        : {
            items: items.map(({ groupKey, fingerprint }) => ({
              groupKey,
              fingerprint,
            })),
            note,
          }
      const detail = await call<{ revision: number; pending: number }>(
        revoke ? 'auditUnack' : 'auditAck',
        { revision: p.revision, ...args },
      )
      version.current = detail.revision
      mark([])
      selectAll(false)
      confirm([])
      say(revoke ? '已撤销核实' : '核实记录已保存')
      window.dispatchEvent(new CustomEvent('ledger-revision', { detail }))
    } catch (e) {
      confirm([])
      if (String(e).includes('账套已更新')) refresh()
      else say(String(e))
    } finally {
      save(false)
    }
  }
  const tags = duplicate
    ? ['正常多笔同额业务', '经核对非重复', '已核对原账无误']
    : cross
      ? [
          '年初重分类已确认',
          '跨年调账已确认',
          aux ? '客商更名实为同一户' : '已核对原账无误',
        ]
      : ['已核对原账无误', '已核对原始单据']
  async function read(start: number, all: boolean, live: () => boolean) {
    const revision = overview!.revision
    const result: Evidence[] = []
    let at = start
    while (live()) {
      const page = await call<IssuePage>('auditPage', {
        revision,
        auditItem: item,
        auditStatus: filter,
        offset: at,
        limit: all ? 500 : pageSize,
      })
      if (!live() || page.revision !== revision) throw Error(expired)
      for (const { cells, ...meta } of page.rows) {
        const r = Object.assign(cells, meta)
        if (
          !query ||
          [...cols(r), subject(r), r[2], r.ackNote, r.ackAt, r[7], r[8]]
            .join(' ')
            .includes(query)
        )
          result.push(r)
      }
      if (!all || !page.hasMore || !page.rows.length)
        return { result, hasMore: page.hasMore }
      at += page.rows.length
    }
    throw Error(expired)
  }
  // 搜索结果在本地翻页，也要清掉选区并作废上次的跨页请求。
  useEffect(() => {
    mark([])
    selectAll(false)
    loadAll(false)
    confirm([])
    return () => {
      scope.current++
    }
  }, [overview, item, filter, query, offset, p.visible, p.revision, account])
  useEffect(() => {
    let live = true
    set([])
    next(false)
    show(undefined)
    if (!item || !p.visible || !overview || overview.revision !== p.revision)
      return
    wait(true)
    const timer = setTimeout(
      () => {
        read(query ? 0 : offset, !!query, () => live)
          .then(({ result, hasMore }) => {
            if (!live) return
            set(result)
            next(hasMore)
          })
          .catch((e) => {
            if (!live) return
            if (String(e).includes('账套已更新')) refresh()
            else say(String(e))
          })
          .finally(() => live && wait(false))
      },
      query ? 300 : 0,
    )
    return () => {
      live = false
      clearTimeout(timer)
    }
  }, [
    p.visible,
    p.revision,
    overview,
    item,
    filter,
    account,
    query,
    query ? 0 : offset,
  ])
  if (!overview)
    return (
      <div className="band">
        {msg || '正在读取体检总览…'}
        {msg && <button onClick={() => retry(again + 1)}>刷新体检</button>}
      </div>
    )
  if (!item)
    return (
      <OverviewTable
        data={overview}
        estimate={!!p.estimate}
        open={(name, state) => {
          open(name)
          choose(state)
        }}
      />
    )
  const list = query ? rows.slice(offset, offset + pageSize) : rows
  const hasMore = query ? offset + pageSize < rows.length : more
  const selectable = (r: Evidence) =>
    r.ackStatus === (undo ? '已核实' : '待核实')
  const unique = (items: Evidence[]) => [
    ...new Map(items.filter(selectable).map((r) => [r.groupKey, r])).values(),
  ]
  const available = unique(list)
  const checked = new Set(batch.map((r) => r.groupKey))
  const pageSelected =
    !!available.length && available.every((r) => checked.has(r.groupKey))
  async function readAllPages(review: boolean) {
    const current = scope.current
    loadAll(true)
    say('')
    try {
      const { result } = await read(
        0,
        true,
        () =>
          current === scope.current && version.current === overview!.revision,
      )
      if (current !== scope.current) return
      const items = unique(result)
      if (!items.length)
        say(undo ? '当前筛选下没有可撤销事项' : '当前筛选下没有待核实事项')
      else if (review) startReview(items)
      else {
        mark(items)
        selectAll(true)
      }
    } catch (e) {
      if (current !== scope.current) return
      if (String(e).includes('账套已更新')) refresh()
      else say(String(e))
    } finally {
      if (current === scope.current) loadAll(false)
    }
  }
  const exportHeaders = [
    '核对项目',
    ...headers,
    ...(cross || duplicate ? ['核对结果'] : []),
    '来源',
    '核实状态',
    '核实备注',
    '核实时间',
  ]
  function changeFilter(value: string) {
    choose(value)
    skip(0)
    say('')
  }
  return (
    <section className="stage audit-detail">
      <div className="bar">
        <button
          onClick={() => {
            open('')
            set([])
            changeFilter('')
            find('')
          }}
        >
          返回总览
        </button>
        <strong>{item}</strong>
        {['待处理', '已核实', ''].map((s) => (
          <button
            key={s}
            aria-pressed={filter === s}
            onClick={() => changeFilter(s)}
          >
            {s === '待处理' ? '待核实' : s || '全部'}
          </button>
        ))}
        <select
          aria-label="按原核对结果筛选"
          value={states.includes(filter) ? filter : ''}
          onChange={(e) => changeFilter(e.target.value)}
        >
          <option value="">按原核对结果筛选</option>
          {states.map((s) => (
            <option key={s}>{s}</option>
          ))}
        </select>
        <input
          placeholder="搜索检查结果"
          value={query}
          onChange={(e) => {
            find(e.target.value)
            skip(0)
          }}
        />
        <div className="spacer" />
        <button
          disabled={!batch.length || saving || loadingAll}
          onClick={() => startReview(batch)}
        >
          {undo ? '批量撤销' : '批量标为已核实'}
        </button>
        <button
          disabled={busy || saving || loadingAll || (!list.length && !offset)}
          onClick={() => readAllPages(true)}
        >
          {undo ? '全部撤销' : '全部标为已核实'}
        </button>
        <button
          disabled={busy}
          onClick={() =>
            read(0, true, () => version.current === overview.revision)
              .then(({ result }) =>
                exportSheet(p.tabId, {
                  title: '勾稽体检',
                  headers: exportHeaders,
                  rows: result.map((r) => [
                    r[1],
                    ...cols(r),
                    ...(cross || duplicate ? [r.status ?? ''] : []),
                    r.bookSource
                      ? sources(r.bookSource, r.bookSources) +
                        ' / ' +
                        sources(r.refSource, r.refSources)
                      : r.slice(7, 9).join(' '),
                    r.ackStatus,
                    r.ackNote,
                    r.ackAt,
                  ]),
                  colMeta: exportHeaders.map((h) => ({
                    role: numeric(h) ? 'amount' : 'text',
                  })),
                }),
              )
              .then(say)
              .catch((e) => say(String(e)))
          }
        >
          导出 XLSX
        </button>
      </div>
      <div className="band">
        {busy ? '读取中…' : '本页 ' + countText(list.length) + ' 项'}
        {!!batch.length &&
          (allPages ? ' · 已选全部页共 ' : ' · 已选 ') +
            countText(batch.length) +
            ' 项'}
        {loadingAll
          ? '正在读取全部页…'
          : (hasMore || offset > 0) &&
            pageSelected &&
            !allPages && (
              <button disabled={saving} onClick={() => readAllPages(false)}>
                全选当前筛选全部页
              </button>
            )}
        <span>
          {cross
            ? '跨年差额＝本年年初－上年年末，借方为正、贷方为负。'
            : flow
              ? '借贷两侧分别用余额表减序时账。'
              : guidance[item]}
        </span>
        <span className="spacer" />
        {msg}
        <button
          onClick={() => {
            say('')
            retry(again + 1)
          }}
        >
          刷新体检
        </button>
      </div>
      <div className="sheet">
        <table>
          <thead>
            <tr>
              <th>
                <input
                  type="checkbox"
                  aria-label="全选本页"
                  disabled={!available.length || loadingAll}
                  checked={pageSelected}
                  onChange={(e) => {
                    selectAll(false)
                    mark(e.target.checked ? available : [])
                  }}
                />
              </th>
              {headers.map((h) => (
                <th key={h} className={numeric(h) ? 'num' : ''}>
                  {h}
                </th>
              ))}
              {undo && (
                <>
                  <th>核实备注</th>
                  <th>核实时间</th>
                </>
              )}
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {list.map((r) => (
              <tr
                key={r.issueId}
                tabIndex={0}
                onKeyDown={(e) => {
                  if (e.target === e.currentTarget && e.key === 'Enter') show(r)
                }}
                onDoubleClick={() => (duplicate ? drill(r) : show(r))}
              >
                <td onDoubleClick={(e) => e.stopPropagation()}>
                  {selectable(r) && (
                    <input
                      type="checkbox"
                      aria-label={'选择 ' + subject(r)}
                      checked={checked.has(r.groupKey)}
                      disabled={loadingAll}
                      onChange={(e) => {
                        selectAll(false)
                        mark(
                          e.target.checked
                            ? [...batch, r]
                            : batch.filter((x) => x.groupKey !== r.groupKey),
                        )
                      }}
                    />
                  )}
                </td>
                {cols(r).map((s, j) => {
                  const h = headers[j],
                    num = numeric(h)
                  const diff = h.includes('差额') && !!Number(s)
                  const text = displayCell(r, s, h)
                  return (
                    <td
                      key={h}
                      data-diff={diff ? '' : undefined}
                      title={text}
                      className={
                        (num ? 'num ' : '') +
                        (diff || (h === '状态' && s === '有差异') ? 'bad' : '')
                      }
                    >
                      {text || '—'}
                    </td>
                  )
                })}
                {undo && (
                  <>
                    <td title={r.ackNote}>{r.ackNote || '已核实'}</td>
                    <td>{r.ackAt}</td>
                  </>
                )}
                <td
                  className="audit-actions"
                  onDoubleClick={(e) => e.stopPropagation()}
                >
                  {cross ? (
                    <>
                      <button onClick={() => drill(r, true)}>查上年</button>
                      <button onClick={() => drill(r)}>查本年</button>
                    </>
                  ) : (
                    <button onClick={() => drill(r)}>
                      {duplicate ? '查凭证' : '查原账'}
                    </button>
                  )}
                  <button onClick={() => show(r)}>核对依据</button>
                  {r.acked ? (
                    <button
                      disabled={saving || loadingAll}
                      onClick={() => submit([r], true)}
                    >
                      撤销
                    </button>
                  ) : (
                    selectable(r) && (
                      <button
                        className="primary"
                        disabled={saving || loadingAll}
                        onClick={() => startReview([r])}
                      >
                        标为已核实
                      </button>
                    )
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        {!list.length && !busy && (
          <p>
            {filter === '待处理' && !query
              ? '本项目没有待核实事项。'
              : '当前筛选下没有事项。'}
          </p>
        )}
      </div>
      {(offset > 0 || hasMore) && (
        <div className="bar">
          <button
            disabled={!offset}
            onClick={() => skip(Math.max(0, offset - pageSize))}
          >
            上一页
          </button>
          {countText(offset + 1)}
          <button
            disabled={!hasMore || busy}
            onClick={() => skip(offset + list.length)}
          >
            下一页
          </button>
        </div>
      )}
      {!!confirming.length && (
        <dialog
          className="review-dialog audit-ack"
          ref={dialog}
          onClose={() => confirm([])}
        >
          <form
            onSubmit={(e) => {
              e.preventDefault()
              void submit(confirming, undo)
            }}
          >
            <h3>{undo ? '撤销核实' : '标为已核实'}</h3>
            <div>
              {item} · 共 {countText(confirming.length)} 项
              {confirming.length === 1 &&
                ' · ' +
                  cols(confirming[0])
                    .map((s, i) => displayCell(confirming[0], s, headers[i]))
                    .filter(Boolean)
                    .join(' · ')}
            </div>
            {!undo && (
              <label>
                核实备注（选填）
                <input
                  autoFocus
                  placeholder="可以留空，直接确定"
                  value={note}
                  onChange={(e) => edit(e.target.value)}
                />
              </label>
            )}
            {!undo &&
              tags.map((tag) => (
                <button key={tag} type="button" onClick={() => edit(tag)}>
                  {tag}
                </button>
              ))}
            <footer>
              <button type="button" onClick={() => confirm([])}>
                取消
              </button>
              <button className="primary" disabled={saving}>
                确定
              </button>
            </footer>
          </form>
        </dialog>
      )}
      {selected && (
        <dialog
          className="review-dialog"
          ref={dialog}
          onClose={() => show(undefined)}
        >
          <h3>
            {selected[1]} · {subject(selected)} {voucherText(selected[4])}
          </h3>
          <p>
            {selected.from !== selected.to
              ? '核对期间 ' + selected.from + ' 至 ' + selected.to
              : '原始期间 ' + (selected.rawPeriod || selected[0] || '未提供')}
            。
            {selected.cover != null &&
              (selected.cover > 0
                ? '原表覆盖至' +
                  (selected.cover <= 12
                    ? selected.cover + '月'
                    : periodText(String(selected.cover))) +
                  '。'
                : '调整期覆盖尚未确认。')}
            {!!selected.included?.length &&
              '原表已包含调整期 ' + selected.included.join('、') + '。'}
            {!!selected.adjustments?.length &&
              '另计调整期 ' + selected.adjustments.join('、') + '。'}
          </p>
          {duplicate ? (
            <p>同一凭证的以下分录内容相同，均已保留。请与原始单据核对。</p>
          ) : (
            <div className="compare-check">
              {(['book', 'ref'] as const).map((k) => {
                const source =
                  selected[k === 'book' ? 'bookSource' : 'refSource']
                const dr = selected[k === 'book' ? 'bookDr' : 'refDr'],
                  cr = selected[k === 'book' ? 'bookCr' : 'refCr']
                const value =
                  selected[k === 'book' ? 'bookAmount' : 'refAmount']
                return (
                  <article key={k}>
                    <h4>
                      {source?.label ?? (k === 'book' ? '原账' : '核对口径')}
                    </h4>
                    {(grouped ||
                      selected.bookOpening != null ||
                      selected.refOpening != null) && (
                      <div>
                        期初{' '}
                        {auditAmount(
                          selected[k === 'book' ? 'bookOpening' : 'refOpening'],
                        )}
                      </div>
                    )}
                    {value != null && !flow && (
                      <b className="num">
                        {(grouped || item === '辅助余额核对') && '期末 '}
                        {auditAmount(value)} 元
                      </b>
                    )}
                    {(dr != null || cr != null) && (
                      <div className="num">
                        借方 {auditAmount(dr)}　贷方 {auditAmount(cr)}
                      </div>
                    )}
                    <div>
                      {sources(
                        source,
                        selected[k === 'book' ? 'bookSources' : 'refSources'],
                      )}
                    </div>
                  </article>
                )
              })}
            </div>
          )}
          <p>{checkText(selected[2])}</p>
          {selected.proof && (
            <p>
              {selected.parent ? '独立上级 ' + selected.parent : '一级分支核对'}　
              {[
                '期间完整',
                '借贷各自归零',
                '无其他未决差异',
                selected.parent ? '上级四项相符' : '原表完整且三项平衡',
                '结转明确',
                selected.parent ? '余额独立证实' : '整棵一级科目未列',
              ]
                .map(
                  (k, i) => k + ' ' + (selected.proof![i] ? '通过' : '未通过'),
                )
                .join(' · ')}
            </p>
          )}
          {typeof selected.issueId === 'number' &&
            (selected.memberCount ?? 0) > 0 &&
            (grouped ||
              ['账表发生核对', '红冲归零', '疑似重复'].includes(item)) && (
              <details>
                <summary>
                  {grouped ? '涉及原表' : '涉及分录'}{' '}
                  {countText(selected.memberCount ?? 0)} 行
                </summary>
                <Members
                  grouped={grouped}
                  issueId={selected.issueId}
                  revision={overview.revision}
                  source={p.source}
                  refresh={refresh}
                />
              </details>
            )}
          {cross && selected.possibleRecode && (
            <div>可能换码，待核实 · {selected.possibleRecode}</div>
          )}
          <div className="bar">
            {+selected[5] > 0 && (
              <button
                onClick={() => {
                  show(undefined)
                  p.source(selected[5], selected[6])
                }}
              >
                原表来源
              </button>
            )}
            {cross ? (
              <>
                <button onClick={() => drill(selected, true)}>
                  上年查明细
                </button>
                <button onClick={() => drill(selected)}>本年查明细</button>
              </>
            ) : (
              <button onClick={() => drill(selected)}>查明细</button>
            )}
            <button onClick={() => show(undefined)}>关闭</button>
          </div>
        </dialog>
      )}
    </section>
  )
}
